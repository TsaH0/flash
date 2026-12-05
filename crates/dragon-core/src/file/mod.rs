//! Loading and saving files (PLAN Stage 6).
//!
//! The only module in `dragon-core` that touches the file system. The
//! editor never calls it: commands queue requests that the frontend runs
//! (`editor::Request`), so replaying a trace cannot write a file.
//!
//! - [`load`] streams a file into a [`Text`], refusing invalid UTF-8 (no
//!   lossy conversion), stripping and remembering a BOM, detecting the
//!   dominant line ending, and recording size, mtime, and a hash.
//! - [`save`] writes atomically (temp file in the same directory, fsync,
//!   permissions, rename over the resolved target, fsync the directory),
//!   or in place behind a backup copy when the target has several hard
//!   links or its ownership cannot be kept. Before writing it checks that
//!   the file on disk is still the one loaded. A failed save leaves the
//!   original intact.
//!
//! This is atomic saving, not crash recovery.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::time::SystemTime;

use crate::document::{EndingCount, LineEnding};
use crate::text::{Text, TextBuilder};

mod save;

pub use save::{Phase, SaveError, SaveMethod, Saved, same_path_target, save, save_document};

#[cfg(test)]
mod tests;

/// The UTF-8 byte order mark.
pub const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Bytes read per `read` call while loading.
const CHUNK: usize = 64 << 10;

/// What a file on disk looked like when it was loaded or saved, to detect
/// changes made by someone else before overwriting it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskState {
    /// Size in bytes, BOM included.
    pub size: u64,
    /// Modification time, if the platform reports one.
    pub modified: Option<SystemTime>,
    /// FNV-1a 64 of the bytes on disk, BOM included.
    pub hash: u64,
}

/// A loaded file.
#[derive(Debug)]
pub struct Loaded {
    /// The content, without the BOM.
    pub text: Text,
    /// Whether the file started with a UTF-8 BOM (written back on save).
    pub bom: bool,
    /// The dominant line terminator (ties and none: LF).
    pub line_ending: LineEnding,
    /// Lone CRs (`"\r"` not before `"\n"`), counted as it streamed in, so
    /// the document need not scan for them (LSP positions).
    pub lone_crs: usize,
    /// Every CR (`"\r"`), lone or not, counted the same way.
    pub crs: usize,
    pub disk: DiskState,
}

/// Why a file could not be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoadError {
    /// The file does not exist (the caller may open an empty document).
    NotFound,
    /// Not a regular file: a directory, device, FIFO, or socket.
    NotAFile,
    /// The bytes are not UTF-8; `offset` is the first bad byte in the file.
    InvalidUtf8 { offset: u64 },
    /// Another I/O error (kind and message).
    Io(io::ErrorKind, String),
    /// [`read_text`]'s check refused a chunk (the read was stopped).
    Stopped,
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => write!(f, "no such file"),
            Self::NotAFile => write!(f, "not a regular file"),
            Self::InvalidUtf8 { offset } => write!(
                f,
                "not valid UTF-8 (first bad byte at offset {offset}); refusing to open for editing"
            ),
            Self::Io(_, message) => write!(f, "{message}"),
            Self::Stopped => write!(f, "stopped"),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<io::Error> for LoadError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::NotFound => LoadError::NotFound,
            kind => LoadError::Io(kind, e.to_string()),
        }
    }
}

/// FNV-1a 64, fed incrementally.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Fnv(u64);

impl Fnv {
    pub(crate) fn new() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }

    pub(crate) fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    pub(crate) fn finish(self) -> u64 {
        self.0
    }
}

/// Loads `path`. O(n); reads the file once.
pub fn load(path: &Path) -> Result<Loaded, LoadError> {
    load_with(path, &mut || {})
}

/// [`load`], calling `between` after the path is checked and before it is
/// opened (tests replace the file there).
pub(crate) fn load_with(path: &Path, between: &mut dyn FnMut()) -> Result<Loaded, LoadError> {
    // If another program replaced the path between the check and the
    // open, the opened file is the one read, and the one the next save's
    // conflict check must compare against (Stage 10b #9). A writer racing
    // with the read is caught at save time by the hash.
    let (file, meta) = open_regular_with(path, between)?;
    let mut loaded = load_from(file, CHUNK)?;
    loaded.disk.modified = meta.modified().ok();
    Ok(loaded)
}

/// Reads `path`'s text for searching it, not editing it: as [`load`]
/// does (regular files only, UTF-8 or refused, BOM stripped), but without
/// hashing the bytes, and with `check` asked about each chunk of raw bytes
/// as it is read; once it returns `false` the read ends with
/// [`LoadError::Stopped`] (a stop flag set, a NUL found). O(n).
pub fn read_text(path: &Path, check: &mut dyn FnMut(&[u8]) -> bool) -> Result<Text, LoadError> {
    let (file, _) = open_regular(path)?;
    stream(file, CHUNK, false, check).map(|l| l.text)
}

/// Opens `path` for reading if it is a regular file, never waiting on a
/// FIFO: checked by path first (a FIFO, device or socket already there
/// is refused unopened); then opened, on Unix with `O_NONBLOCK |
/// O_NOCTTY`, so a FIFO swapped in after the check does not wait for a
/// writer (nor a terminal become the controlling one); then checked again
/// on the opened file (`fstat`), whose metadata is returned. `O_NONBLOCK`
/// does not change reads of a regular file.
pub fn open_regular(path: &Path) -> Result<(File, fs::Metadata), LoadError> {
    open_regular_with(path, &mut || {})
}

/// [`open_regular`], calling `between` after the path is checked and
/// before it is opened (tests swap the file there).
pub(crate) fn open_regular_with(
    path: &Path,
    between: &mut dyn FnMut(),
) -> Result<(File, fs::Metadata), LoadError> {
    if !fs::metadata(path)?.is_file() {
        return Err(LoadError::NotAFile);
    }
    between();
    let file = open_nonblocking(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(LoadError::NotAFile);
    }
    Ok((file, meta))
}

#[cfg(unix)]
fn open_nonblocking(path: &Path) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    let fd = rustix::fs::open(path, flags, Mode::empty())?;
    Ok(File::from(fd))
}

#[cfg(not(unix))]
fn open_nonblocking(path: &Path) -> io::Result<File> {
    File::open(path)
}

/// Streams `input` in reads of `chunk` bytes. `disk.modified` is `None`.
pub(crate) fn load_from(input: impl Read, chunk: usize) -> Result<Loaded, LoadError> {
    stream(input, chunk, true, &mut |_| true)
}

/// [`load_from`], hashing only if `hash` (else `disk.hash` is 0), and
/// asking `check` about each read's bytes (see [`read_text`]).
fn stream(
    mut input: impl Read,
    chunk: usize,
    hash_bytes: bool,
    check: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<Loaded, LoadError> {
    let chunk = chunk.max(1);
    let mut buf = vec![0u8; chunk + 4];
    // Bytes at the front of `buf` carried from the last read: an
    // incomplete UTF-8 sequence, or a possible BOM prefix (at most 3).
    let mut carry = 0;
    // File offset of `buf[0]`.
    let mut start: u64 = 0;
    let mut hash = Fnv::new();
    let mut builder = TextBuilder::new();
    let mut bom = false;
    let mut at_start = true;
    let mut endings = EndingCount::default();

    loop {
        let n = match input.read(&mut buf[carry..carry + chunk]) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        if !check(&buf[carry..carry + n]) {
            return Err(LoadError::Stopped);
        }
        if hash_bytes {
            hash.update(&buf[carry..carry + n]);
        }
        let end = carry + n;
        let eof = n == 0;
        let mut from = 0;
        if at_start {
            // Decide on the BOM once 3 bytes are in, or at EOF.
            if end < BOM.len() && !eof && BOM.starts_with(&buf[..end]) {
                carry = end;
                continue;
            }
            at_start = false;
            if buf[..end].starts_with(BOM) {
                bom = true;
                from = BOM.len();
            }
        }
        let data = &buf[from..end];
        let (valid, rest) = match std::str::from_utf8(data) {
            Ok(s) => (s, 0),
            Err(e) => {
                let good = e.valid_up_to();
                if e.error_len().is_some() || eof {
                    return Err(LoadError::InvalidUtf8 {
                        offset: start + (from + good) as u64,
                    });
                }
                // An incomplete sequence at the end of the read: keep it.
                let s = std::str::from_utf8(&data[..good]).unwrap_or_default();
                (s, data.len() - good)
            }
        };
        endings.add(valid);
        builder.append(valid);
        if eof {
            break;
        }
        let consumed = end - rest;
        buf.copy_within(consumed..end, 0);
        start += consumed as u64;
        carry = rest;
    }
    let size = start + carry as u64;
    Ok(Loaded {
        text: builder.build(),
        bom,
        line_ending: endings.dominant(),
        lone_crs: endings.lone_crs(),
        crs: endings.crs(),
        disk: DiskState {
            size,
            modified: None,
            hash: hash.finish(),
        },
    })
}

/// FNV-1a 64 of a file's bytes. O(n).
pub(crate) fn hash_file(path: &Path) -> io::Result<u64> {
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; CHUNK];
    let mut hash = Fnv::new();
    loop {
        match file.read(&mut buf) {
            Ok(0) => return Ok(hash.finish()),
            Ok(n) => hash.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}
