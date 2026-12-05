//! Saving: atomic replace, or in place behind a backup.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{BOM, DiskState, Fnv, hash_file};
use crate::text::Text;

/// The steps of a save, for error reports (and the test-only failure hook,
/// which is consulted before each one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Phase {
    /// Resolving symlinks and reading the target's metadata.
    Resolve,
    /// Comparing the target with what was loaded.
    Check,
    /// Creating the temp file next to the target.
    CreateTemp,
    /// Keeping the target's owner and group on the temp file.
    Ownership,
    /// Writing the content.
    Write,
    /// Flushing the content to disk.
    Sync,
    /// Copying the target's permissions.
    Permissions,
    /// Renaming the temp file over the target.
    Rename,
    /// Flushing the directory entry.
    SyncDir,
    /// Opening the target for writing in place, before anything is
    /// copied or changed.
    OpenInPlace,
    /// Copying the target to a backup before writing in place.
    Backup,
    /// Flushing the directory entry of that backup, before the target is
    /// truncated.
    BackupDir,
    /// Writing the target in place.
    WriteInPlace,
}

/// How a save wrote the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveMethod {
    /// Temp file renamed over the target.
    Atomic,
    /// Written in place (behind a backup) because the target has this many
    /// hard links; replacing it would split them.
    InPlaceHardLinks(u64),
    /// Written in place (behind a backup) because a new file could not get
    /// the target's owner and group.
    InPlaceOwnership,
    /// Written in place (behind a backup) because the directory refused a
    /// new file next to the target (it is not writable) or refused the
    /// rename (a bind-mounted single file: EBUSY, or EXDEV).
    InPlaceDirectory,
}

/// A successful save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    /// The file written: the path with symlinks resolved.
    pub target: PathBuf,
    pub method: SaveMethod,
    /// The file as written, for the next conflict check.
    pub disk: DiskState,
    /// Whether the directory was flushed too (some file systems refuse;
    /// the content itself is flushed either way).
    pub dir_synced: bool,
}

/// Why a save did not happen. In every case the original file is intact.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SaveError {
    /// The file on disk is not the one loaded (changed, created, or
    /// deleted since, or replaced during the save): the path does not hold
    /// what was saved. Save again with `force`.
    Conflict,
    /// The target exists and is not a regular file.
    NotAFile,
    /// A step failed; nothing was replaced and no temp file is left.
    Io {
        phase: Phase,
        kind: io::ErrorKind,
        message: String,
    },
    /// Writing in place failed after the backup was made. The original
    /// content is in `backup`; the target may be partly written.
    InPlace {
        backup: PathBuf,
        kind: io::ErrorKind,
        message: String,
    },
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict => write!(f, "the file changed on disk since it was opened"),
            Self::NotAFile => write!(f, "not a regular file"),
            Self::Io { phase, message, .. } => write!(f, "save failed ({phase:?}): {message}"),
            Self::InPlace {
                backup, message, ..
            } => write!(
                f,
                "in-place save failed: {message}; the original is in {}",
                backup.display()
            ),
        }
    }
}

impl std::error::Error for SaveError {}

fn io_error(phase: Phase) -> impl Fn(io::Error) -> SaveError {
    move |e| SaveError::Io {
        phase,
        kind: e.kind(),
        message: e.to_string(),
    }
}

/// Saves `text` (with a BOM first if `bom`) to `path`.
///
/// Unless `force`, first checks that the file on disk is the one described
/// by `expected` (size, mtime, then content hash), or, with no `expected`,
/// that it does not exist; otherwise [`SaveError::Conflict`] and nothing is
/// written. Symlinks are followed: the resolved target is written and the
/// link kept. O(n) (plus O(n) to hash the target when its size and mtime
/// match).
pub fn save(
    path: &Path,
    text: &Text,
    bom: bool,
    expected: Option<&DiskState>,
    force: bool,
) -> Result<Saved, SaveError> {
    save_with(path, text, bom, expected, force, &mut |_| Ok(()))
}

/// [`save`] for a document whose own file is `own`: the path it was
/// loaded from or last saved to, and the disk state then. The conflict
/// check compares against that state if `path` names the same file under
/// any spelling (`./a`, `d/../a`, absolute or relative, a symlink to it:
/// [`same_path_target`]); otherwise `path` must not exist yet.
pub fn save_document(
    path: &Path,
    text: &Text,
    bom: bool,
    own: Option<(&Path, &DiskState)>,
    force: bool,
) -> Result<Saved, SaveError> {
    let expected = own
        .filter(|&(p, _)| same_path_target(p, path))
        .map(|(_, d)| d);
    save(path, text, bom, expected, force)
}

/// Whether `a` and `b` name the same file: equal, equal once resolved as
/// a save resolves its target (symlinks followed, `.` and `..` gone), or
/// (Unix) two existing names of one inode, as hard links are (review of
/// `8fb3eda`). A path that cannot be resolved is only itself.
pub fn same_path_target(a: &Path, b: &Path) -> bool {
    a == b || matches!((resolve(a), resolve(b)), (Ok(x), Ok(y)) if x == y) || same_inode(a, b)
}

#[cfg(unix)]
fn same_inode(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(x), Ok(y)) => (x.dev(), x.ino()) == (y.dev(), y.ino()),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_inode(_: &Path, _: &Path) -> bool {
    false
}

/// [`save`] with `hook` called before each [`Phase`]; an error from it
/// fails that phase (tests inject failures this way). An error at
/// [`Phase::Ownership`] means "ownership cannot be kept".
pub(crate) fn save_with(
    path: &Path,
    text: &Text,
    bom: bool,
    expected: Option<&DiskState>,
    force: bool,
    hook: &mut dyn FnMut(Phase) -> io::Result<()>,
) -> Result<Saved, SaveError> {
    hook(Phase::Resolve).map_err(io_error(Phase::Resolve))?;
    let target = resolve(path).map_err(io_error(Phase::Resolve))?;
    let existing = match fs::metadata(&target) {
        Ok(m) if !m.is_file() => return Err(SaveError::NotAFile),
        Ok(m) => Some(m),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(io_error(Phase::Resolve)(e)),
    };
    if !force {
        hook(Phase::Check).map_err(io_error(Phase::Check))?;
        check(&target, expected, existing.as_ref())?;
    }
    // What an in-place save checks its open file against again (nothing
    // when forced).
    let expected = if force { None } else { expected };
    let job = Job {
        path,
        target: &target,
        text,
        bom,
    };
    if let Some(m) = existing.as_ref().filter(|m| link_count(m) > 1) {
        let method = SaveMethod::InPlaceHardLinks(link_count(m));
        return in_place(&job, m, expected, method, hook);
    }
    atomic(&job, existing.as_ref(), expected, !force, hook)
}

/// `path` with symlinks resolved; for a missing file, its canonical
/// directory plus its name, following a dangling symlink chain (bounded).
pub(crate) fn resolve(path: &Path) -> io::Result<PathBuf> {
    let mut path = path.to_path_buf();
    for _ in 0..40 {
        match fs::canonicalize(&path) {
            Ok(p) => return Ok(p),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            Err(_) => {}
        }
        match fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_symlink() => {
                let link = fs::read_link(&path)?;
                path = match path.parent() {
                    Some(dir) if link.is_relative() => dir.join(link),
                    _ => link,
                };
            }
            _ => {
                let name = path.file_name().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "path has no file name")
                })?;
                let dir = match path.parent() {
                    Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
                    _ => PathBuf::from("."),
                };
                return Ok(fs::canonicalize(dir)?.join(name));
            }
        }
    }
    Err(io::Error::other("too many levels of symbolic links"))
}

/// The conflict check: the target is what `expected` says it was.
fn check(
    target: &Path,
    expected: Option<&DiskState>,
    existing: Option<&fs::Metadata>,
) -> Result<(), SaveError> {
    match (expected, existing) {
        (None, None) => Ok(()),
        (None, Some(_)) | (Some(_), None) => Err(SaveError::Conflict),
        (Some(e), Some(m)) => {
            if m.len() != e.size || m.modified().ok() != e.modified {
                return Err(SaveError::Conflict);
            }
            // Same size and mtime (whose granularity can hide an edit):
            // compare the content.
            match hash_file(target) {
                Ok(h) if h == e.hash => Ok(()),
                Ok(_) => Err(SaveError::Conflict),
                Err(err) => Err(io_error(Phase::Check)(err)),
            }
        }
    }
}

#[cfg(unix)]
fn link_count(m: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.nlink()
}

#[cfg(not(unix))]
fn link_count(_: &fs::Metadata) -> u64 {
    1
}

/// The longest file name most file systems take, in bytes (`NAME_MAX`).
const NAME_MAX: usize = 255;

/// A fresh name for a file about `target`, in `dir` (`None`: next to
/// `target`): `.<name>.dragon-<pid>-<nanos>-<i>.<ext>`, with `<name>` cut so
/// the whole stays within [`NAME_MAX`] bytes (Stage 10b #4).
fn sibling(target: &Path, dir: Option<&Path>, ext: &str, i: u32) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let suffix = format!(".dragon-{}-{nanos}-{i}.{ext}", std::process::id());
    let room = NAME_MAX.saturating_sub(1 + suffix.len());
    let mut name = OsString::from(".");
    name.push(cut_name(target.file_name().unwrap_or_default(), room));
    name.push(suffix);
    match dir {
        Some(dir) => dir.join(name),
        None => target.with_file_name(name),
    }
}

/// `name`'s first `max` bytes at most: on a character boundary when it is
/// UTF-8, else (Unix) by bytes.
fn cut_name(name: &OsStr, max: usize) -> OsString {
    if name.len() <= max {
        return name.to_owned();
    }
    if let Some(s) = name.to_str() {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        return OsString::from(&s[..end]);
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        OsStr::from_bytes(&name.as_bytes()[..max]).to_owned()
    }
    #[cfg(not(unix))]
    {
        let lossy = name.to_string_lossy();
        let mut end = max.min(lossy.len());
        while !lossy.is_char_boundary(end) {
            end -= 1;
        }
        OsString::from(&lossy[..end])
    }
}

/// Creates a new file about `target` (in `dir`, else next to it) that did
/// not exist before.
fn create_sibling(
    target: &Path,
    dir: Option<&Path>,
    ext: &str,
    mode: u32,
) -> io::Result<(PathBuf, File)> {
    let mut last = None;
    for i in 0..100 {
        let path = sibling(target, dir, ext, i);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(mode);
        }
        #[cfg(not(unix))]
        let _ = mode;
        match options.open(&path) {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("no free temp name")))
}

/// Writes the BOM and the text's chunks, returning the size and hash.
fn write_content(file: &File, text: &Text, bom: bool) -> io::Result<(u64, u64)> {
    let mut out = BufWriter::with_capacity(64 << 10, file);
    let mut hash = Fnv::new();
    let mut size = 0u64;
    let mut put = |bytes: &[u8], out: &mut BufWriter<&File>| -> io::Result<()> {
        hash.update(bytes);
        size += bytes.len() as u64;
        out.write_all(bytes)
    };
    if bom {
        put(BOM, &mut out)?;
    }
    for chunk in text.chunks() {
        put(chunk.as_bytes(), &mut out)?;
    }
    out.flush()?;
    drop(out);
    Ok((size, hash.finish()))
}

/// Gives `file` the owner and group in `of`; `false` if that is
/// impossible.
#[cfg(unix)]
fn keep_owner(file: &File, of: &fs::Metadata) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let mine = file.metadata()?;
    if mine.uid() == of.uid() && mine.gid() == of.gid() {
        return Ok(true);
    }
    Ok(std::os::unix::fs::fchown(file, Some(of.uid()), Some(of.gid())).is_ok())
}

#[cfg(not(unix))]
fn keep_owner(_: &File, _: &fs::Metadata) -> io::Result<bool> {
    Ok(true)
}

/// What one save writes, and where: `path` is the path the user named,
/// `target` what it resolved to.
#[derive(Clone, Copy)]
struct Job<'a> {
    path: &'a Path,
    target: &'a Path,
    text: &'a Text,
    bom: bool,
}

fn atomic(
    job: &Job<'_>,
    existing: Option<&fs::Metadata>,
    expected: Option<&DiskState>,
    recheck: bool,
    hook: &mut dyn FnMut(Phase) -> io::Result<()>,
) -> Result<Saved, SaveError> {
    let Job {
        path,
        target,
        text,
        bom,
    } = *job;
    // A new file gets the default permissions (0o666 less the umask); a
    // replacement starts private and gets the target's below.
    let mode = if existing.is_some() { 0o600 } else { 0o666 };
    let created = hook(Phase::CreateTemp).and_then(|()| create_sibling(target, None, "tmp", mode));
    let (temp, file) = match created {
        Ok(created) => created,
        // A directory that takes no new file (not writable) cannot replace
        // the target either; an existing target can still be written in
        // place (Stage 10b #3).
        Err(e) if existing.is_some() && e.kind() == io::ErrorKind::PermissionDenied => {
            let m = existing.expect("checked");
            return in_place(job, m, expected, SaveMethod::InPlaceDirectory, hook);
        }
        Err(e) => return Err(io_error(Phase::CreateTemp)(e)),
    };
    // From here on, any failure removes the temp file.
    let fail = |phase: Phase, e: io::Error| {
        let _ = fs::remove_file(&temp);
        io_error(phase)(e)
    };
    if let Some(m) = existing {
        let kept = match hook(Phase::Ownership) {
            Ok(()) => keep_owner(&file, m).map_err(|e| fail(Phase::Ownership, e))?,
            Err(_) => false,
        };
        if !kept {
            drop(file);
            let _ = fs::remove_file(&temp);
            return in_place(job, m, expected, SaveMethod::InPlaceOwnership, hook);
        }
    }
    let (size, hash) = hook(Phase::Write)
        .and_then(|()| write_content(&file, text, bom))
        .map_err(|e| fail(Phase::Write, e))?;
    // Permissions before the flush, so what the rename publishes is
    // durable, metadata included (Stage 7c review R9).
    if let Some(m) = existing {
        hook(Phase::Permissions)
            .and_then(|()| file.set_permissions(m.permissions()))
            .map_err(|e| fail(Phase::Permissions, e))?;
    }
    hook(Phase::Sync)
        .and_then(|()| file.sync_all())
        .map_err(|e| fail(Phase::Sync, e))?;
    // The temp file's handle is kept through the rename, to check below
    // that the path names it (Stage 10b owner review, third round).
    let renamed = hook(Phase::Rename).and_then(|()| {
        // The destination is checked again just before it is replaced: a
        // file another program put there since the conflict check is not
        // overwritten. This narrows the race; the check and the rename are
        // still two steps.
        if recheck && !still_as_checked(target, existing) || !resolves_to(path, target) {
            return Err(io::Error::other(Replaced));
        }
        fs::rename(&temp, target)
    });
    match renamed {
        Err(e) if e.get_ref().is_some_and(|e| e.is::<Replaced>()) => {
            let _ = fs::remove_file(&temp);
            return Err(SaveError::Conflict);
        }
        Ok(()) => {}
        // The file system will not replace the target (a bind-mounted
        // single file: EBUSY, or EXDEV): written in place instead (Stage
        // 10b #3).
        Err(e)
            if existing.is_some()
                && matches!(
                    e.kind(),
                    io::ErrorKind::ResourceBusy | io::ErrorKind::CrossesDevices
                ) =>
        {
            let _ = fs::remove_file(&temp);
            let m = existing.expect("checked");
            return in_place(job, m, expected, SaveMethod::InPlaceDirectory, hook);
        }
        Err(e) => return Err(fail(Phase::Rename, e)),
    }
    // The new content is in place; flushing the directory entry is best
    // effort (some file systems refuse it).
    let dir_synced = hook(Phase::SyncDir).and_then(|()| sync_dir(target)).is_ok();
    // Saved only if the path still names the file written: another
    // program may have replaced it since the rename, or pointed the
    // user's symlink elsewhere.
    if !names(target, &file) || !resolves_to(path, target) {
        return Err(SaveError::Conflict);
    }
    Ok(Saved {
        target: target.to_path_buf(),
        method: SaveMethod::Atomic,
        disk: DiskState {
            size,
            modified: file.metadata().and_then(|m| m.modified()).ok(),
            hash,
        },
        dir_synced,
    })
}

/// A file another program put at the destination after the conflict
/// check ([`still_as_checked`] said no).
#[derive(Debug)]
struct Replaced;

impl fmt::Display for Replaced {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the file was replaced since the conflict check")
    }
}

impl std::error::Error for Replaced {}

/// Whether `target` is still what the conflict check saw: the same file
/// with the same size and mtime, or still absent if `existing` is `None`.
/// O(1) (the content is not hashed again).
fn still_as_checked(target: &Path, existing: Option<&fs::Metadata>) -> bool {
    match (fs::metadata(target), existing) {
        (Err(e), None) => e.kind() == io::ErrorKind::NotFound,
        (Ok(now), Some(m)) => {
            same_file(&now, m) && now.len() == m.len() && now.modified().ok() == m.modified().ok()
        }
        _ => false,
    }
}

/// Whether `a` and `b` describe the same file (device and inode).
#[cfg(unix)]
fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

#[cfg(not(unix))]
fn same_file(_: &fs::Metadata, _: &fs::Metadata) -> bool {
    true
}

/// Writes `target` in place behind a backup. `existing` is the target's
/// metadata from before, and `expected` the state the conflict check
/// passed (`None` when forced). Everything goes through one read-write
/// handle, so the backup is a copy of the file written (Stage 10b owner
/// review P1). Before anything is truncated, the open file must still be
/// the one checked (same file, and with `expected`, same size, mtime and
/// content) and the path must still name it; else [`SaveError::Conflict`]
/// and nothing has changed. After the write, a path that no longer names
/// the file is an error that keeps the backup. This narrows the races
/// with other programs; it does not make an in-place write atomic.
fn in_place(
    job: &Job<'_>,
    existing: &fs::Metadata,
    expected: Option<&DiskState>,
    method: SaveMethod,
    hook: &mut dyn FnMut(Phase) -> io::Result<()>,
) -> Result<Saved, SaveError> {
    let Job {
        path,
        target,
        text,
        bom,
    } = *job;
    // 0. The target opened for reading and writing (not truncated) first:
    //    if it cannot be written, nothing is copied or changed.
    let mut file = hook(Phase::OpenInPlace)
        .and_then(|()| OpenOptions::new().read(true).write(true).open(target))
        .map_err(io_error(Phase::OpenInPlace))?;
    let opened = file.metadata().map_err(io_error(Phase::OpenInPlace))?;
    if !same_file(&opened, existing) {
        return Err(SaveError::Conflict);
    }
    // 1. A flushed copy of it next to it, or, when the directory takes no
    //    new file, in the system temp directory (Stage 10b #3), hashed as
    //    it is copied.
    hook(Phase::Backup).map_err(io_error(Phase::Backup))?;
    let (backup, mut copy) = match create_sibling(target, None, "bak", 0o600) {
        Ok(made) => made,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            create_sibling(target, Some(&std::env::temp_dir()), "bak", 0o600)
                .map_err(io_error(Phase::Backup))?
        }
        Err(e) => return Err(io_error(Phase::Backup)(e)),
    };
    let made = copy_hashing(&mut file, &mut copy).and_then(|copied| {
        copy.sync_all()?;
        Ok(copied)
    });
    drop(copy);
    let copied = match made {
        Ok(copied) => copied,
        Err(e) => {
            let _ = fs::remove_file(&backup);
            return Err(io_error(Phase::Backup)(e));
        }
    };
    // The backup's name must be durable before the target is truncated:
    // a flushed file without a flushed directory entry may be lost in a
    // crash. If it cannot be flushed, nothing destructive starts (Stage
    // 7c review R9).
    if let Err(e) = hook(Phase::BackupDir).and_then(|()| sync_dir(&backup)) {
        let _ = fs::remove_file(&backup);
        return Err(io_error(Phase::BackupDir)(e));
    }
    // 2. Still the file the conflict check passed, and still at the path:
    //    else nothing is changed.
    let unchanged = file.metadata().is_ok_and(|now| {
        expected.is_none_or(|e| {
            now.len() == e.size && now.modified().ok() == e.modified && copied == (e.size, e.hash)
        })
    });
    if !unchanged || !names(target, &file) || !resolves_to(path, target) {
        let _ = fs::remove_file(&backup);
        return Err(SaveError::Conflict);
    }
    // 3. Truncate and write the target itself (same inode: every hard link
    //    sees it; owner and permissions unchanged).
    let written = hook(Phase::WriteInPlace)
        .and_then(|()| file.set_len(0))
        .and_then(|()| file.seek(io::SeekFrom::Start(0)))
        .and_then(|_| {
            let sizes = write_content(&file, text, bom)?;
            file.sync_all()?;
            Ok(sizes)
        });
    let (size, hash) = match written {
        Ok(s) => s,
        Err(e) => {
            return Err(SaveError::InPlace {
                backup,
                kind: e.kind(),
                message: e.to_string(),
            });
        }
    };
    // 4. The directory flushed (best effort, reported), then the path
    //    checked again: if another program replaced it meanwhile, the
    //    named file was not saved, and the backup of what the written
    //    file held is kept.
    let dir_synced = hook(Phase::SyncDir).and_then(|()| sync_dir(target)).is_ok();
    if !names(target, &file) || !resolves_to(path, target) {
        return Err(SaveError::InPlace {
            backup,
            kind: io::ErrorKind::Other,
            message: format!(
                "{} was replaced by another program during the save; it was not written",
                target.display()
            ),
        });
    }
    // 5. The backup is no longer needed. The state comes from the handle,
    //    not from the path.
    let _ = fs::remove_file(&backup);
    Ok(Saved {
        target: target.to_path_buf(),
        method,
        disk: DiskState {
            size,
            modified: file.metadata().and_then(|m| m.modified()).ok(),
            hash,
        },
        dir_synced,
    })
}

/// Whether the user's `path` still resolves to `target`: a symlink on the
/// way may have been pointed elsewhere since the save resolved it (Stage
/// 10b owner review, fourth round).
fn resolves_to(path: &Path, target: &Path) -> bool {
    resolve(path).is_ok_and(|p| p == target)
}

/// Whether `path` still names `file`.
fn names(path: &Path, file: &File) -> bool {
    match (fs::metadata(path), file.metadata()) {
        (Ok(named), Ok(open)) => same_file(&named, &open),
        _ => false,
    }
}

/// Copies `from` (from its start) to `to`, returning the size and hash of
/// what was copied.
fn copy_hashing(from: &mut File, to: &mut File) -> io::Result<(u64, u64)> {
    use std::io::Read;
    from.seek(io::SeekFrom::Start(0))?;
    let mut buf = vec![0u8; 64 << 10];
    let mut hash = Fnv::new();
    let mut size = 0u64;
    loop {
        match from.read(&mut buf) {
            Ok(0) => return Ok((size, hash.finish())),
            Ok(n) => {
                hash.update(&buf[..n]);
                size += n as u64;
                to.write_all(&buf[..n])?;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

#[cfg(unix)]
fn sync_dir(target: &Path) -> io::Result<()> {
    match target.parent() {
        Some(dir) => File::open(dir)?.sync_all(),
        None => Ok(()),
    }
}

#[cfg(not(unix))]
fn sync_dir(_: &Path) -> io::Result<()> {
    Ok(())
}
