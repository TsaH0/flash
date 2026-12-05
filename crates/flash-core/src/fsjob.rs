//! Plugin file operations as data (Stage 13a-2 T6, design §10): what a
//! plugin asks, the job the frontend's file worker runs (with the grants
//! resolved), and what comes back. No I/O here.
//!
//! **Exact paths.** A name that is not UTF-8 is shown lossily (U+FFFD)
//! but acted on exactly: an entry's `path` for such a name is
//! `"\0raw:" + hex(bytes)` ([`encode_path`]), which every file call
//! accepts ([`decode_path`]). A plugin passes it back as it got it; it
//! never re-encodes a lossy name (Review Focus 1).

use std::ffi::OsString;
use std::path::PathBuf;

use crate::editor::FsOp;

/// A listing's entries, at most.
pub const MAX_LIST: usize = 100_000;
/// A read's bytes, at most.
pub const MAX_READ: usize = 10 << 20;
/// A copy's entries and bytes, at most.
pub const MAX_COPY_ENTRIES: usize = 100_000;
pub const MAX_COPY_BYTES: u64 = 1 << 30;

/// The prefix of an exact path's form.
pub const RAW: &str = "\0raw:";

/// What a plugin asks of the file worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsOpKind {
    List {
        dir: PathBuf,
        hidden: bool,
    },
    Stat(PathBuf),
    Read {
        path: PathBuf,
        max: usize,
    },
    Write {
        path: PathBuf,
        /// The bytes to write: text, or any bytes (Stage 13e: an image a
        /// plugin received).
        text: Vec<u8>,
    },
    Mkdir(PathBuf),
    Create(PathBuf),
    Rename {
        from: PathBuf,
        to: PathBuf,
        overwrite: bool,
    },
    Copy {
        from: PathBuf,
        to: PathBuf,
        overwrite: bool,
    },
    Trash(PathBuf),
    Remove {
        path: PathBuf,
        recursive: bool,
    },
}

impl FsOpKind {
    /// Each path the operation touches, with the grant it needs.
    pub fn paths(&self) -> Vec<(FsOp, &PathBuf)> {
        match self {
            FsOpKind::List { dir: p, .. } | FsOpKind::Stat(p) | FsOpKind::Read { path: p, .. } => {
                vec![(FsOp::Read, p)]
            }
            FsOpKind::Write { path: p, .. }
            | FsOpKind::Mkdir(p)
            | FsOpKind::Create(p)
            | FsOpKind::Remove { path: p, .. } => vec![(FsOp::Write, p)],
            FsOpKind::Rename { from, to, .. } => vec![(FsOp::Write, from), (FsOp::Write, to)],
            FsOpKind::Copy { from, to, .. } => vec![(FsOp::Read, from), (FsOp::Write, to)],
            FsOpKind::Trash(p) => vec![(FsOp::Trash, p)],
        }
    }
}

/// A job for the file worker: the operation, the plugin's grants as
/// absolute directories (resolved by the frontend), and where the trash
/// is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsJob {
    pub op: FsOpKind,
    pub grants: Vec<(FsOp, PathBuf)>,
    /// The plugin's name, for a refusal's message.
    pub plugin: String,
    /// The freedesktop trash directory (`$XDG_DATA_HOME/Trash`).
    pub trash: PathBuf,
}

/// What an entry is (a link's target's kind; `Link` if it is broken).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Link,
    Other,
}

impl EntryKind {
    pub fn name(self) -> &'static str {
        match self {
            EntryKind::File => "file",
            EntryKind::Dir => "dir",
            EntryKind::Link => "link",
            EntryKind::Other => "other",
        }
    }
}

/// One directory entry, or a stat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The name, lossily (U+FFFD for bytes that are not UTF-8).
    pub name: String,
    /// The name's exact bytes.
    pub raw: Vec<u8>,
    /// The whole path's exact bytes.
    pub path: Vec<u8>,
    pub kind: EntryKind,
    pub size: u64,
    /// Seconds since the Unix epoch (0 if unknown).
    pub mtime: i64,
    /// Where a link points, lossily.
    pub link_target: Option<String>,
}

/// What the worker did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsResult {
    Entries {
        entries: Vec<Entry>,
        truncated: bool,
    },
    Stat(Option<Entry>),
    Text(String),
    Binary,
    TooLarge,
    Done,
    Err(String),
}

/// `bytes` as a path string a plugin can hand back: itself if UTF-8, else
/// the exact form.
pub fn encode_path(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) if !s.starts_with(RAW) => s.to_owned(),
        _ => {
            let mut out = String::with_capacity(RAW.len() + 2 * bytes.len());
            out.push_str(RAW);
            for b in bytes {
                out.push_str(&format!("{b:02x}"));
            }
            out
        }
    }
}

/// The path a plugin's string names: the exact form decoded, else the
/// string itself. `None` for a malformed exact form.
pub fn decode_path(s: &str) -> Option<PathBuf> {
    let Some(hex) = s.strip_prefix(RAW) else {
        return Some(PathBuf::from(s));
    };
    if hex.len() % 2 != 0 {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    Some(PathBuf::from(os_string(bytes)))
}

#[cfg(unix)]
fn os_string(bytes: Vec<u8>) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(bytes)
}

#[cfg(not(unix))]
fn os_string(bytes: Vec<u8>) -> OsString {
    OsString::from(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_paths_round_trip() {
        assert_eq!(encode_path(b"/a/b"), "/a/b");
        let raw = encode_path(b"/a/\xff");
        assert_eq!(raw, "\0raw:2f612fff");
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            assert_eq!(
                decode_path(&raw).unwrap().as_os_str().as_bytes(),
                b"/a/\xff"
            );
        }
        assert_eq!(decode_path("/x").unwrap(), PathBuf::from("/x"));
        assert_eq!(decode_path("\0raw:2"), None);
        assert_eq!(decode_path("\0raw:zz"), None);
        // A UTF-8 path that looks like the exact form is encoded too.
        let tricky = encode_path(b"\0raw:41");
        assert_eq!(decode_path(&tricky).unwrap(), PathBuf::from("\0raw:41"));
    }
}

/// What happened to a watched path (Stage 13d D3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchKind {
    Change,
    Create,
    Remove,
    /// Events were lost (the kernel's queue overflowed): look again.
    Overflow,
    /// The watch could not start, or stopped (its directory went): why.
    /// The watch is over.
    Error(String),
}

/// One event of a watch: the path (an exact form, as `fs_list` gives)
/// and what happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchEvent {
    pub path: String,
    pub kind: WatchKind,
}

/// Watches per plugin, at most.
pub const MAX_WATCHES: usize = 64;
