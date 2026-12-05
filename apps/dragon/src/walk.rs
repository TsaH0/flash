//! The file pickers' walk (Stage 11c-2, DECISIONS 103 decision 5): the
//! `ignore` walker with Helix 25.07.1's defaults (`FilePickerConfig`):
//! hidden files skipped; `.ignore`, `.gitignore` (inside a repository),
//! the global git excludes and `.git/info/exclude` honoured, as are those
//! of parent directories; links followed, but a link to a place inside
//! the root skipped (it is listed under its own name already); sorted by
//! file name; compressed archives and the VCS directories `.git .pijul
//! .jj .hg .svn` skipped; files only.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use ignore::types::TypesBuilder;
use ignore::{DirEntry, Walk, WalkBuilder};

/// Directories that mark a workspace root, and are never listed.
const VCS_DIRS: [&str; 5] = [".git", ".pijul", ".jj", ".hg", ".svn"];

/// Archives the editor does not open (Helix's `compressed` type).
const COMPRESSED: &str = "*.{zip,gz,bz2,zst,lzo,sz,tgz,tbz2,lz,lz4,lzma,lzo,z,Z,xz,7z,rar,cab}";

/// The workspace root for `cwd`: the nearest of it and its ancestors that
/// holds a VCS directory, else `cwd` itself (Helix's `find_workspace`).
pub fn workspace_root(cwd: &Path) -> PathBuf {
    cwd.ancestors()
        .find(|dir| VCS_DIRS.iter().any(|v| dir.join(v).exists()))
        .unwrap_or(cwd)
        .to_owned()
}

/// The walker over `root`, as an iterator of entries (files and the rest;
/// see [`file_of`]).
pub fn walker(root: &Path) -> Walk {
    let absolute = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let mut types = TypesBuilder::new();
    types
        .add("compressed", COMPRESSED)
        .expect("the compressed type is valid");
    types.negate("all");
    let types = types.build().expect("the excluded types build");
    WalkBuilder::new(root)
        .hidden(true)
        .parents(true)
        .ignore(true)
        .follow_links(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(move |entry| keep(entry, &absolute))
        .types(types)
        .build()
}

/// Helix's `filter_picker_entry`: no VCS directory, and no link to a
/// place inside the root.
fn keep(entry: &DirEntry, root: &Path) -> bool {
    if entry.depth() == 0 {
        return true;
    }
    if entry
        .file_name()
        .to_str()
        .is_some_and(|name| VCS_DIRS.contains(&name))
    {
        return false;
    }
    if entry.path_is_symlink() {
        return entry
            .path()
            .canonicalize()
            .is_ok_and(|path| !path.starts_with(root));
    }
    true
}

/// The file an entry of [`walker`] names, if it is one (errors, such as
/// an unreadable directory or a link loop, are skipped).
pub fn file_of(entry: Result<DirEntry, ignore::Error>) -> Option<PathBuf> {
    let entry = entry.ok()?;
    entry
        .file_type()
        .is_some_and(|t| t.is_file())
        .then(|| entry.into_path())
}

/// Every file under `root` in order, to `sink` until it returns `false`
/// or `cancel` is set.
pub fn walk(root: &Path, cancel: &AtomicBool, mut sink: impl FnMut(PathBuf) -> bool) {
    for entry in walker(root) {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        if let Some(path) = file_of(entry)
            && !sink(path)
        {
            return;
        }
    }
}

/// Sorts `paths` (as a walker lists them: no `.` or doubled `/`) into
/// [`walk`]'s order, each directory by name, depth first. That is `Path`'s
/// component order, but compared as bytes with `/` below every other byte
/// (no file name holds a NUL), which sorts some three times faster.
pub fn sort_as_walked(paths: &mut [PathBuf]) {
    use std::os::unix::ffi::OsStrExt;
    paths.sort_by_cached_key(|p| {
        let mut key = p.as_os_str().as_bytes().to_vec();
        for b in &mut key {
            if *b == b'/' {
                *b = 0;
            }
        }
        key
    });
}

/// A streaming multi-threaded file walker backed by `ignore::WalkBuilder::build_parallel`.
///
/// Worker threads push matching file paths into a bounded channel and stop
/// soon after the caller's `cancel` is set or this handle is dropped (which
/// does not set `cancel`). Files come in no fixed order: see
/// [`sort_as_walked`].
pub struct ParallelWalk {
    rx: std::sync::mpsc::Receiver<PathBuf>,
    /// The caller's flag: read, never set.
    cancel: std::sync::Arc<AtomicBool>,
    /// Its own, set when it is dropped.
    stop: std::sync::Arc<AtomicBool>,
}

impl Iterator for ParallelWalk {
    type Item = PathBuf;

    fn next(&mut self) -> Option<PathBuf> {
        if self.cancel.load(Ordering::Relaxed) {
            self.stop.store(true, Ordering::Relaxed);
            return None;
        }
        self.rx.recv().ok()
    }
}

/// What [`ParallelWalk::next_until`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    File(PathBuf),
    /// The walk is over (or cancelled).
    Over,
    /// The deadline came first.
    Later,
}

impl ParallelWalk {
    /// The next file, waiting no later than `deadline`.
    pub fn next_until(&mut self, deadline: std::time::Instant) -> Next {
        if self.cancel.load(Ordering::Relaxed) {
            self.stop.store(true, Ordering::Relaxed);
            return Next::Over;
        }
        let wait = deadline.saturating_duration_since(std::time::Instant::now());
        match self.rx.recv_timeout(wait) {
            Ok(path) => Next::File(path),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Next::Later,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Next::Over,
        }
    }
}

impl Drop for ParallelWalk {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Starts a parallel walk over `root` using `ignore`'s multi-threaded walker,
/// honouring the same `.gitignore`, hidden, VCS, and symlink rules as [`walker`].
pub fn parallel_walker(root: &Path, cancel: std::sync::Arc<AtomicBool>) -> ParallelWalk {
    let root_owned = root.to_owned();
    let absolute = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let (tx, rx) = std::sync::mpsc::sync_channel::<PathBuf>(1_024);
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let (walk_stop, walk_cancel) = (std::sync::Arc::clone(&stop), std::sync::Arc::clone(&cancel));
    let _ = std::thread::Builder::new()
        .name("dragon-walk".into())
        .spawn(move || {
            let mut types = TypesBuilder::new();
            types
                .add("compressed", COMPRESSED)
                .expect("the compressed type is valid");
            types.negate("all");
            let types = types.build().expect("the excluded types build");
            let walker = WalkBuilder::new(&root_owned)
                .hidden(true)
                .parents(true)
                .ignore(true)
                .follow_links(true)
                .git_ignore(true)
                .git_global(true)
                .git_exclude(true)
                .filter_entry(move |entry| keep(entry, &absolute))
                .types(types)
                .build_parallel();
            walker.run(|| {
                let tx = tx.clone();
                let stop = std::sync::Arc::clone(&walk_stop);
                let cancel = std::sync::Arc::clone(&walk_cancel);
                Box::new(move |entry| {
                    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
                        return ignore::WalkState::Quit;
                    }
                    if let Some(path) = file_of(entry)
                        && tx.send(path).is_err()
                    {
                        return ignore::WalkState::Quit;
                    }
                    ignore::WalkState::Continue
                })
            });
        });
    ParallelWalk { rx, cancel, stop }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn files(root: &Path) -> Vec<String> {
        let mut out = Vec::new();
        walk(root, &AtomicBool::new(false), |p| {
            let rel = p.strip_prefix(root).unwrap();
            out.push(rel.to_string_lossy().into_owned());
            true
        });
        out
    }

    #[test]
    fn walk_honours_gitignore_hidden_and_vcs_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git/x"), "").unwrap();
        fs::write(root.join(".gitignore"), "ignored.txt\nbuild/\n").unwrap();
        fs::write(root.join(".ignore"), "also.txt\n").unwrap();
        fs::write(root.join("ignored.txt"), "").unwrap();
        fs::write(root.join("also.txt"), "").unwrap();
        fs::create_dir_all(root.join("build")).unwrap();
        fs::write(root.join("build/out.o"), "").unwrap();
        fs::write(root.join(".hidden"), "").unwrap();
        fs::write(root.join("a.zip"), "").unwrap();
        fs::write(root.join("kept.rs"), "").unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub/inner.rs"), "").unwrap();
        // A link into the root is listed once, under its own name.
        std::os::unix::fs::symlink(root.join("sub"), root.join("again")).unwrap();
        // A link out of it is followed.
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("far.rs"), "").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("out")).unwrap();
        assert_eq!(files(root), ["kept.rs", "out/far.rs", "sub/inner.rs"]);
    }

    #[test]
    fn walk_is_sorted_by_name() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["b", "a", "c/z", "c/a", "B"] {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        assert_eq!(files(dir.path()), ["B", "a", "b", "c/a", "c/z"]);
    }

    #[test]
    fn sort_as_walked_is_paths_component_order() {
        let mut paths: Vec<PathBuf> = [
            "r/a.txt", "r/a/b", "r/a-b", "r/a", "r/B", "r/b/c", "r/b.c/d", "r/é", "r/z",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let mut want = paths.clone();
        want.sort();
        sort_as_walked(&mut paths);
        assert_eq!(paths, want);
    }

    /// A parallel walk stops its threads when dropped, and only reads the
    /// caller's flag: a search sharing it went on being cancelled by its
    /// finished walk (review of the performance patch).
    #[test]
    fn a_parallel_walk_reads_the_callers_flag_and_never_sets_it() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a", "b", "c"] {
            fs::write(dir.path().join(name), "").unwrap();
        }
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let mut all: Vec<PathBuf> =
            parallel_walker(dir.path(), std::sync::Arc::clone(&cancel)).collect();
        all.sort();
        assert_eq!(all.len(), 3);
        let mut walk = parallel_walker(dir.path(), std::sync::Arc::clone(&cancel));
        assert!(walk.next().is_some());
        drop(walk);
        assert!(!cancel.load(Ordering::Relaxed), "the caller's flag was set");
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(parallel_walker(dir.path(), cancel).count(), 0);
    }

    #[test]
    fn workspace_root_is_the_nearest_vcs_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let deep = root.join("repo/src/deep");
        fs::create_dir_all(&deep).unwrap();
        assert_eq!(workspace_root(&deep), deep, "no repository: cwd");
        fs::create_dir_all(root.join("repo/.jj")).unwrap();
        assert_eq!(workspace_root(&deep), root.join("repo"));
        fs::create_dir_all(root.join("repo/src/.git")).unwrap();
        assert_eq!(workspace_root(&deep), root.join("repo/src"));
    }

    #[test]
    fn a_cancelled_walk_and_a_refusing_sink_stop() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a", "b", "c"] {
            fs::write(dir.path().join(name), "").unwrap();
        }
        let mut seen = 0;
        walk(dir.path(), &AtomicBool::new(false), |_| {
            seen += 1;
            seen < 2
        });
        assert_eq!(seen, 2);
        walk(dir.path(), &AtomicBool::new(true), |_| panic!("cancelled"));
    }
}
