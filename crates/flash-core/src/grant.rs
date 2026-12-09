//! Where a plugin's grants reach (ADR-019): the one check of a path
//! against `fs.*`/`open` grant directories and of a program against `run`
//! grants, shared by the core's capability gate and the frontends' file
//! and program workers, so every frontend refuses the same things.
//!
//! A path is checked as the file worker uses it: it must be absolute, its
//! existing ancestors are resolved through symlinks (its last part too
//! with `follow`), a `..` in the part that does not exist yet is refused,
//! and the result must lie under a granted directory, itself resolved
//! through links when it exists. Only file metadata is read here (to
//! resolve links); never contents.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::editor::{Capability, FsOp, GrantDir};
use crate::fsjob::FsOpKind;

/// Where grant directories resolve: the home directory (`~`), the
/// directory Flash started in (`.`), and the data directory that holds
/// each plugin's own directory. The frontend sets them
/// ([`Editor::set_plugin_places`](crate::Editor::set_plugin_places));
/// the core never reads the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginPlaces {
    pub home: PathBuf,
    pub start: PathBuf,
    /// `$XDG_DATA_HOME` (else `~/.local/share`).
    pub data: PathBuf,
}

impl PluginPlaces {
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

    /// Plugin `name`'s own directory: `<data>/flash/plugins/<name>`, which
    /// it may read and write ungranted.
    pub fn plugin_data(&self, name: &str) -> PathBuf {
        self.data.join("flash/plugins").join(name)
    }
}

/// Each path `op` touches, with the grant it needs and whether its last
/// part is resolved (reads and writes of contents follow a link; renames,
/// removal and trashing act on the link itself).
pub fn fs_checks(op: &FsOpKind) -> Vec<(FsOp, &Path, bool)> {
    match op {
        FsOpKind::List { dir: p, .. } | FsOpKind::Read { path: p, .. } => {
            vec![(FsOp::Read, p.as_path(), true)]
        }
        FsOpKind::Stat(p) => vec![(FsOp::Read, p.as_path(), false)],
        FsOpKind::Write { path: p, .. } => vec![(FsOp::Write, p.as_path(), true)],
        FsOpKind::Mkdir(p) | FsOpKind::Create(p) | FsOpKind::Remove { path: p, .. } => {
            vec![(FsOp::Write, p.as_path(), false)]
        }
        FsOpKind::Rename { from, to, .. } => vec![
            (FsOp::Write, from.as_path(), false),
            (FsOp::Write, to.as_path(), false),
        ],
        FsOpKind::Copy { from, to, .. } => vec![
            (FsOp::Read, from.as_path(), false),
            (FsOp::Write, to.as_path(), false),
        ],
        FsOpKind::Trash(p) => vec![(FsOp::Trash, p.as_path(), false)],
    }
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
pub fn resolve(path: &Path, follow: bool) -> Option<PathBuf> {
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

/// `plugin explorer may not write /etc/x: add "fs.write:/etc" to
/// [plugins.explorer] allow`.
pub fn fs_refusal(plugin: &str, op: FsOp, path: &Path) -> String {
    let dir = path.parent().unwrap_or(path);
    format!(
        "plugin {plugin} may not {} {}: add \"fs.{}:{}\" to [plugins.{plugin}] allow",
        op.name(),
        path.display(),
        op.name(),
        dir.display()
    )
}

/// `plugin build may not run make: add "run:make" to [plugins.build]
/// allow`.
pub fn run_refusal(plugin: &str, program: &str) -> String {
    format!(
        "plugin {plugin} may not run {program}: add \"run:{program}\" to [plugins.{plugin}] allow"
    )
}

/// The directories `grants` give for `op`, resolved under `places`, and
/// plugin `name`'s own directory (read and write). Without `places`, only
/// absolute grants resolve.
pub fn fs_dirs(
    grants: &[Capability],
    op: FsOp,
    name: Option<&str>,
    places: Option<&PluginPlaces>,
) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = grants
        .iter()
        .filter_map(|c| match c {
            Capability::Fs { op: o, dir } if *o == op => match (dir, places) {
                (_, Some(places)) => Some(places.resolve(dir)),
                (GrantDir::Absolute(p), None) => Some(fs::canonicalize(p).unwrap_or(p.clone())),
                _ => None,
            },
            _ => None,
        })
        .collect();
    if let (Some(name), Some(places), FsOp::Read | FsOp::Write) = (name, places, op) {
        let own = places.plugin_data(name);
        dirs.push(fs::canonicalize(&own).unwrap_or(own));
    }
    dirs
}

/// Whether `grants` may let a plugin run `program` (a name, or an
/// absolute path). A name must be granted as itself. An absolute path
/// passes if granted as itself, if it lies under a `run:<dir>/` grant, or
/// if its file name is granted by name: whether that name finds this file
/// on `PATH` is the frontend's to decide, where the program is looked up.
pub fn run_may(grants: &[Capability], program: &str, places: Option<&PluginPlaces>) -> bool {
    let by_name = |name: &str| {
        grants
            .iter()
            .any(|c| matches!(c, Capability::Run { program: p } if p == name))
    };
    if by_name(program) {
        return true;
    }
    let path = Path::new(program);
    if !path.is_absolute() {
        return false;
    }
    let file_name = path.file_name().and_then(|n| n.to_str());
    if file_name.is_some_and(by_name) {
        return true;
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    for d in grants.iter().filter_map(Capability::run_dir) {
        match (&d, places) {
            (_, Some(places)) => dirs.push(places.resolve(&d)),
            (GrantDir::Absolute(p), None) => dirs.push(fs::canonicalize(p).unwrap_or(p.clone())),
            // A `~` or `.` grant with no places to resolve it: the
            // frontend, which has them, decides.
            _ => return true,
        }
    }
    let dirs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
    check_in(path, &dirs, true, |_| String::new()).is_ok()
}
