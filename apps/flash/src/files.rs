//! The plugin file worker: one thread, a bounded queue of [`QUEUE`] jobs,
//! results handed to a `deliver` callback (the main loop's channel, as the
//! picker's are).
//!
//! Every path is checked against the plugin's grants on the worker, before
//! it is used ([`check`]): made absolute, its existing ancestors resolved
//! through symlinks, then prefix-checked against the grants of the
//! operation's kind. A path's last part is resolved too for reads and
//! writes of contents (so a link cannot read or write outside), but not for
//! renames, trashing and removal, which act on the link itself. The race
//! between the check and the use (a link swapped in between) is a recorded
//! limit.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::UNIX_EPOCH;

use flash_core::fsjob::{
    Entry, EntryKind, FsJob, FsOpKind, FsResult, MAX_COPY_BYTES, MAX_COPY_ENTRIES, MAX_LIST,
    MAX_READ,
};
use flash_core::{Editor, FsOp, GrantDir, Owner};

/// Jobs queued on the worker, at most.
pub const QUEUE: usize = 256;

/// A finished job, for the plugin host.
#[derive(Debug)]
pub struct Done {
    pub owner: Owner,
    pub ticket: u64,
    pub result: FsResult,
}

/// The worker.
pub struct Files {
    jobs: Option<SyncSender<(Owner, u64, FsJob)>>,
    worker: Option<JoinHandle<()>>,
}

impl Files {
    /// Starts the worker; `deliver` gets each result (returning `false`
    /// stops it).
    pub fn spawn(mut deliver: impl FnMut(Done) -> bool + Send + 'static) -> io::Result<Files> {
        let (jobs, rx): (_, Receiver<(Owner, u64, FsJob)>) = mpsc::sync_channel(QUEUE);
        let worker = thread::Builder::new()
            .name("flash-files".to_owned())
            .spawn(move || {
                for (owner, ticket, job) in rx {
                    let result = run(&job);
                    if !deliver(Done {
                        owner,
                        ticket,
                        result,
                    }) {
                        break;
                    }
                }
            })?;
        Ok(Files {
            jobs: Some(jobs),
            worker: Some(worker),
        })
    }

    /// Queues `job`; `Err` with the result to deliver now if the queue is
    /// full or the worker is gone.
    pub fn submit(&self, owner: Owner, ticket: u64, job: FsJob) -> Result<(), FsResult> {
        let Some(jobs) = &self.jobs else {
            return Err(FsResult::Err("the file worker stopped".into()));
        };
        match jobs.try_send((owner, ticket, job)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(FsResult::Err(format!(
                "the file worker is busy ({QUEUE} jobs queued)"
            ))),
            Err(TrySendError::Disconnected(_)) => {
                Err(FsResult::Err("the file worker stopped".into()))
            }
        }
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Where the home directory, the starting directory and the trash are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    pub home: PathBuf,
    pub start: PathBuf,
    pub trash: PathBuf,
}

impl Places {
    /// From the environment: `$HOME`, the current directory, and
    /// `$XDG_DATA_HOME/Trash` (else `~/.local/share/Trash`).
    pub fn from_env() -> Places {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        let start = std::env::current_dir().unwrap_or_else(|_| home.clone());
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        Places {
            trash: data.join("Trash"),
            home,
            start,
        }
    }

    /// The data directory: `$XDG_DATA_HOME` (else `~/.local/share`), the
    /// trash's parent.
    pub fn data(&self) -> PathBuf {
        self.trash
            .parent()
            .map_or_else(|| self.home.join(".local/share"), Path::to_path_buf)
    }

    /// Plugin `name`'s own directory: `<data>/flash/plugins/ <name>`. Every
    /// plugin may read and write its own, ungranted.
    pub fn plugin_data(&self, name: &str) -> PathBuf {
        self.data().join("flash/plugins").join(name)
    }

    /// A grant's directory, absolute (resolved through links when it
    /// exists, as checked paths are).
    pub fn resolve(&self, dir: &GrantDir) -> PathBuf {
        let p = match dir {
            GrantDir::Home(rel) => self.home.join(rel),
            GrantDir::Start(rel) => self.start.join(rel),
            GrantDir::Absolute(p) => p.clone(),
        };
        fs::canonicalize(&p).unwrap_or(p)
    }
}

/// The job for plugin `owner`'s `op`: its `fs` grants resolved.
pub fn job_for(editor: &Editor, owner: Owner, op: FsOpKind, places: &Places) -> FsJob {
    let mut grants: Vec<(flash_core::FsOp, PathBuf)> = editor
        .plugin_grants(owner)
        .caps
        .iter()
        .filter_map(|c| match c {
            flash_core::Capability::Fs { op, dir } => Some((*op, places.resolve(dir))),
            _ => None,
        })
        .collect();
    // Its own data directory, always; made when an operation reaches into
    // it, never otherwise (a plugin that does not use it leaves no
    // directory behind).
    if let Some(name) = editor.owner_name(owner) {
        let own = places.plugin_data(name);
        if op.paths().iter().any(|(_, p)| p.starts_with(&own)) {
            let _ = fs::create_dir_all(&own);
        }
        let own = fs::canonicalize(&own).unwrap_or(own);
        grants.push((flash_core::FsOp::Read, own.clone()));
        grants.push((flash_core::FsOp::Write, own));
    }
    FsJob {
        op,
        grants,
        plugin: editor.owner_name(owner).unwrap_or("?").to_owned(),
        trash: places.trash.clone(),
    }
}

/// Plugin `owner`'s `open:` grants, resolved.
pub fn open_grants(editor: &Editor, owner: Owner, places: &Places) -> Vec<PathBuf> {
    editor
        .plugin_grants(owner)
        .caps
        .iter()
        .filter_map(|c| match c {
            flash_core::Capability::Open { dir } => Some(places.resolve(dir)),
            _ => None,
        })
        .collect()
}

/// `path` checked against `dirs`: the path it names (see the module
/// docs), or the refusal. `follow` resolves its last part too.
pub fn check_in(
    path: &Path,
    dirs: &[&Path],
    follow: bool,
    refuse: impl Fn(&Path) -> String,
) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!("{}: not an absolute path", path.display()));
    }
    let resolved = resolve(path, follow).ok_or_else(|| refuse(path))?;
    if dirs.iter().any(|d| resolved.starts_with(d)) {
        Ok(resolved)
    } else {
        Err(refuse(path))
    }
}

/// `path` with its existing ancestors resolved through links (its last
/// part too with `follow`), and `..` refused in the part that does not
/// exist yet.
fn resolve(path: &Path, follow: bool) -> Option<PathBuf> {
    let (parent, last) = match (path.parent(), path.file_name()) {
        (Some(parent), Some(last)) => (parent, Some(last)),
        // `/`, or a path ending in `..`: resolved whole.
        _ => (path, None),
    };
    let mut base = parent.to_path_buf();
    let mut rest = Vec::new();
    while fs::symlink_metadata(&base).is_err() {
        rest.push(base.file_name()?.to_owned());
        base = base.parent()?.to_path_buf();
    }
    let mut out = fs::canonicalize(&base).ok()?;
    for part in rest.into_iter().rev() {
        if matches!(
            Path::new(&part).components().next(),
            Some(Component::Normal(_))
        ) {
            out.push(part);
        } else {
            return None;
        }
    }
    if let Some(last) = last {
        out.push(last);
        if follow && fs::symlink_metadata(&out).is_ok() {
            out = fs::canonicalize(&out).ok()?;
        }
    } else if path.components().next_back() == Some(Component::ParentDir) {
        return None;
    }
    Some(out)
}

/// `path` checked for `op` against `job`'s grants.
pub fn check(job: &FsJob, op: FsOp, path: &Path, follow: bool) -> Result<PathBuf, String> {
    let dirs: Vec<&Path> = job
        .grants
        .iter()
        .filter(|(o, _)| *o == op)
        .map(|(_, d)| d.as_path())
        .collect();
    check_in(path, &dirs, follow, |p| refusal(&job.plugin, op, p))
}

/// `plugin explorer may not write /etc/x: add "fs.write:/etc" to
/// [plugins.explorer] allow`.
pub fn refusal(plugin: &str, op: FsOp, path: &Path) -> String {
    let dir = path.parent().unwrap_or(path);
    format!(
        "plugin {plugin} may not {} {}: add \"fs.{}:{}\" to [plugins.{plugin}] allow",
        op.name(),
        path.display(),
        op.name(),
        dir.display()
    )
}

/// An I/O error at `p`, as a message.
fn at(p: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |e| format!("{}: {e}", p.display())
}

/// Runs `job`: checks its paths, then does it.
pub fn run(job: &FsJob) -> FsResult {
    match run_checked(job) {
        Ok(result) => result,
        Err(e) => FsResult::Err(e),
    }
}

fn run_checked(job: &FsJob) -> Result<FsResult, String> {
    let io = at;
    Ok(match &job.op {
        FsOpKind::List { dir, hidden } => {
            let dir = check(job, FsOp::Read, dir, true)?;
            list(&dir, *hidden).map_err(io(&dir))?
        }
        FsOpKind::Stat(path) => {
            let p = check(job, FsOp::Read, path, false)?;
            FsResult::Stat(entry(&p).ok())
        }
        FsOpKind::Read { path, max } => {
            let p = check(job, FsOp::Read, path, true)?;
            read(&p, (*max).min(MAX_READ)).map_err(io(&p))?
        }
        FsOpKind::Write { path, text } => {
            let p = check(job, FsOp::Write, path, true)?;
            write_atomic(&p, text).map_err(io(&p))?;
            FsResult::Done
        }
        FsOpKind::Mkdir(path) => {
            let p = check(job, FsOp::Write, path, false)?;
            fs::create_dir_all(&p).map_err(io(&p))?;
            FsResult::Done
        }
        FsOpKind::Create(path) => {
            let p = check(job, FsOp::Write, path, false)?;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&p)
                .map_err(|e| match e.kind() {
                    io::ErrorKind::AlreadyExists => format!("{}: exists", p.display()),
                    _ => format!("{}: {e}", p.display()),
                })?;
            FsResult::Done
        }
        FsOpKind::Rename {
            from,
            to,
            overwrite,
        } => {
            let from = check(job, FsOp::Write, from, false)?;
            let to = check(job, FsOp::Write, to, false)?;
            if !overwrite && fs::symlink_metadata(&to).is_ok() {
                return Err(format!("{}: exists", to.display()));
            }
            fs::rename(&from, &to).map_err(io(&from))?;
            FsResult::Done
        }
        FsOpKind::Copy {
            from,
            to,
            overwrite,
        } => {
            let from = check(job, FsOp::Read, from, false)?;
            let to = check(job, FsOp::Write, to, false)?;
            copy(&from, &to, *overwrite)?;
            FsResult::Done
        }
        FsOpKind::Trash(path) => {
            let p = check(job, FsOp::Trash, path, false)?;
            trash(&p, &job.trash)?;
            FsResult::Done
        }
        FsOpKind::Remove { path, recursive } => {
            let p = check(job, FsOp::Write, path, false)?;
            let meta = fs::symlink_metadata(&p).map_err(io(&p))?;
            if meta.is_dir() {
                if *recursive {
                    fs::remove_dir_all(&p).map_err(io(&p))?;
                } else {
                    fs::remove_dir(&p).map_err(io(&p))?;
                }
            } else {
                fs::remove_file(&p).map_err(io(&p))?;
            }
            FsResult::Done
        }
    })
}

#[cfg(unix)]
fn bytes(p: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    p.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn bytes(p: &Path) -> Vec<u8> {
    p.to_string_lossy().into_owned().into_bytes()
}

/// `path` as an entry (a link described, its kind its target's).
fn entry(path: &Path) -> io::Result<Entry> {
    let meta = fs::symlink_metadata(path)?;
    let name = path.file_name().map(|n| n.to_owned()).unwrap_or_default();
    let (kind, size, link_target) = if meta.file_type().is_symlink() {
        let target = fs::read_link(path)
            .ok()
            .map(|t| t.to_string_lossy().into_owned());
        match fs::metadata(path) {
            Ok(m) if m.is_dir() => (EntryKind::Dir, m.len(), target),
            Ok(m) if m.is_file() => (EntryKind::File, m.len(), target),
            Ok(m) => (EntryKind::Other, m.len(), target),
            Err(_) => (EntryKind::Link, 0, target),
        }
    } else if meta.is_dir() {
        (EntryKind::Dir, meta.len(), None)
    } else if meta.is_file() {
        (EntryKind::File, meta.len(), None)
    } else {
        (EntryKind::Other, meta.len(), None)
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    Ok(Entry {
        name: name.to_string_lossy().into_owned(),
        raw: bytes(Path::new(&name)),
        path: bytes(path),
        kind,
        size,
        mtime,
        link_target,
    })
}

/// `dir`'s entries, directories first, then by name ignoring case; at
/// most [`MAX_LIST`].
fn list(dir: &Path, hidden: bool) -> io::Result<FsResult> {
    let mut entries = Vec::new();
    let mut truncated = false;
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        if !hidden && name.to_string_lossy().starts_with('.') {
            continue;
        }
        if entries.len() >= MAX_LIST {
            truncated = true;
            break;
        }
        // An entry that vanished while listed is left out.
        if let Ok(e) = entry(&item.path()) {
            entries.push(e);
        }
    }
    entries.sort_by(|a, b| {
        (b.kind == EntryKind::Dir)
            .cmp(&(a.kind == EntryKind::Dir))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.raw.cmp(&b.raw))
    });
    Ok(FsResult::Entries { entries, truncated })
}

/// The file's text; `Binary` for NUL bytes or invalid UTF-8.
fn read(path: &Path, max: usize) -> io::Result<FsResult> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    if meta.len() > max as u64 {
        return Ok(FsResult::TooLarge);
    }
    let file = fs::File::open(path)?;
    let mut data = Vec::with_capacity((meta.len() as usize).min(max));
    file.take((max as u64).saturating_add(1))
        .read_to_end(&mut data)?;
    if data.len() > max {
        return Ok(FsResult::TooLarge);
    }
    if data.contains(&0) {
        return Ok(FsResult::Binary);
    }
    Ok(match String::from_utf8(data) {
        Ok(text) => FsResult::Text(text),
        Err(_) => FsResult::Binary,
    })
}

/// Writes `data` to a temporary file beside `path`, flushes it, then
/// renames it over `path`.
fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("no directory"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("no name"))?;
    let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(format!(".flash-tmp-{}-{seq}", std::process::id()));
    let tmp = dir.join(tmp_name);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    let written = (|| {
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// Whether `a` and `b` name the same existing file: equal canonical paths
/// (symlinks resolved) or, on Unix, the same device and inode (hard links).
pub fn same_file(a: &Path, b: &Path) -> bool {
    if let (Ok(x), Ok(y)) = (fs::canonicalize(a), fs::canonicalize(b))
        && x == y
    {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(x), Ok(y)) = (fs::metadata(a), fs::metadata(b)) {
            return x.dev() == y.dev() && x.ino() == y.ino();
        }
    }
    false
}

fn onto_itself(from: &Path, to: &Path) -> String {
    format!(
        "cannot copy {} onto itself ({})",
        from.display(),
        to.display()
    )
}

/// Copies `from` to `to` (a directory recursively, links as links),
/// after counting it: refused over [`MAX_COPY_ENTRIES`] or
/// [`MAX_COPY_BYTES`], into or onto itself, or onto something without
/// `overwrite`. Nothing is created when it is refused.
fn copy(from: &Path, to: &Path, overwrite: bool) -> Result<(), String> {
    let meta = fs::symlink_metadata(from).map_err(|e| format!("{}: {e}", from.display()))?;
    if from == to || same_file(from, to) {
        return Err(onto_itself(from, to));
    }
    // The worker resolves the parents, but leaves the final component a
    // link. A destination link to a source subdirectory is inside it too.
    if meta.is_dir()
        && (to.starts_with(from) || fs::canonicalize(to).is_ok_and(|path| path.starts_with(from)))
    {
        return Err(format!(
            "cannot copy {} into itself ({})",
            from.display(),
            to.display()
        ));
    }
    if fs::symlink_metadata(to).is_ok() && !overwrite {
        return Err(format!("{}: exists", to.display()));
    }
    let (mut entries, mut size) = (0usize, 0u64);
    let mut todo = vec![from.to_path_buf()];
    while let Some(p) = todo.pop() {
        entries += 1;
        if entries > MAX_COPY_ENTRIES {
            return Err(format!("too large: over {MAX_COPY_ENTRIES} entries"));
        }
        let m = fs::symlink_metadata(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        if m.is_dir() {
            for item in fs::read_dir(&p).map_err(|e| format!("{}: {e}", p.display()))? {
                todo.push(item.map_err(|e| e.to_string())?.path());
            }
        } else {
            size += m.len();
            if size > MAX_COPY_BYTES {
                return Err(format!("too large: over {MAX_COPY_BYTES} bytes"));
            }
        }
    }
    copy_tree(from, to).map_err(|e| format!("copy {}: {e}", from.display()))
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(from)?;
    let refused = || io::Error::new(io::ErrorKind::InvalidInput, onto_itself(from, to));
    if meta.file_type().is_symlink() {
        let target = fs::read_link(from)?;
        if let Ok(old) = fs::symlink_metadata(to) {
            // `to` is the file the link leads to.
            if !old.file_type().is_symlink() && same_file(from, to) {
                return Err(refused());
            }
            fs::remove_file(to)?;
        }
        symlink(&target, to)
    } else if meta.is_dir() {
        fs::create_dir_all(to)?;
        for item in fs::read_dir(from)? {
            let item = item?;
            copy_tree(&item.path(), &to.join(item.file_name()))?;
        }
        Ok(())
    } else if same_file(from, to) {
        // Opening `to` would empty `from`.
        Err(refused())
    } else {
        fs::copy(from, to).map(drop)
    }
}

#[cfg(unix)]
fn symlink(target: &Path, at: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}

#[cfg(not(unix))]
fn symlink(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::other("links are not copied on this system"))
}

/// Moves `path` to the freedesktop trash at `trash` (`files/` and
/// `info/<name>.trashinfo`); refused, with nothing moved, across
/// filesystems.
fn trash(path: &Path, trash: &Path) -> Result<(), String> {
    let e = at;
    fs::symlink_metadata(path).map_err(e(path))?;
    let files = trash.join("files");
    let info = trash.join("info");
    fs::create_dir_all(&files).map_err(e(&files))?;
    fs::create_dir_all(&info).map_err(e(&info))?;
    let base = path
        .file_name()
        .ok_or_else(|| format!("{}: cannot trash this", path.display()))?
        .to_string_lossy()
        .into_owned();
    // A name free in both directories, claimed by creating its info file.
    let mut n = 0u32;
    let (name, info_file) = loop {
        let name = if n == 0 {
            base.clone()
        } else {
            format!("{base}.{n}")
        };
        let info_file = info.join(format!("{name}.trashinfo"));
        if fs::symlink_metadata(files.join(&name)).is_err() {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&info_file)
            {
                Ok(mut f) => {
                    let text = format!(
                        "[Trash Info]\nPath={}\nDeletionDate={}\n",
                        percent_encode(&bytes(path)),
                        deletion_date()
                    );
                    f.write_all(text.as_bytes()).map_err(e(&info_file))?;
                    break (name, info_file);
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(e(&info_file)(err)),
            }
        }
        n += 1;
        if n > 10_000 {
            return Err("the trash has too many entries of this name".into());
        }
    };
    if let Err(err) = fs::rename(path, files.join(&name)) {
        let _ = fs::remove_file(&info_file);
        return Err(if err.raw_os_error() == Some(18) {
            // EXDEV: copying across filesystems is not trashing.
            format!(
                "{}: on another filesystem than the trash ({}); not moved",
                path.display(),
                trash.display()
            )
        } else {
            format!("{}: {err}", path.display())
        });
    }
    Ok(())
}

/// The bytes of a path, percent-encoded as the trash spec's `Path=`.
fn percent_encode(bytes: &[u8]) -> String {
    let keep: BTreeSet<u8> = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.~/"
        .iter()
        .copied()
        .collect();
    bytes
        .iter()
        .map(|b| {
            if keep.contains(b) {
                (*b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Now as `YYYY-MM-DDThh:mm:ss` (UTC: the core reads no time zone).
fn deletion_date() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;
