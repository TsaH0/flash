//! Where a session listens, and who may attach to it.
//!
//! A session named `<name>` listens on `<dir>/<name>.sock` and keeps its
//! token in `<dir>/<name>.token`, where `<dir>` is
//! `$XDG_RUNTIME_DIR/flash/sessions`, or `$TMPDIR/flash-<uid>/sessions`
//! without a runtime directory. The directory is made `0700`, the socket
//! and the token `0600`: only the user can connect, and a client proves
//! it can read the token file by sending the token in its handshake.

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The longest session name.
pub const MAX_NAME: usize = 64;

/// A session's socket and token files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPaths {
    pub name: String,
    pub dir: PathBuf,
    pub socket: PathBuf,
    pub token: PathBuf,
}

impl SessionPaths {
    /// The files of session `name` in the user's session directory.
    pub fn for_name(name: &str) -> io::Result<SessionPaths> {
        SessionPaths::in_dir(&session_dir(), name)
    }

    /// The files of session `name` in `dir`.
    pub fn in_dir(dir: &Path, name: &str) -> io::Result<SessionPaths> {
        check_name(name)?;
        Ok(SessionPaths {
            name: name.to_owned(),
            dir: dir.to_owned(),
            socket: dir.join(format!("{name}.sock")),
            token: dir.join(format!("{name}.token")),
        })
    }

    /// Makes the directory (`0700`) if it is missing.
    pub fn create_dir(&self) -> io::Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700))
    }

    /// Removes the socket and the token (a session that ended).
    pub fn remove(&self) {
        let _ = fs::remove_file(&self.socket);
        let _ = fs::remove_file(&self.token);
    }
}

/// The user's session directory.
pub fn session_dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        Some(dir) => PathBuf::from(dir).join("flash").join("sessions"),
        None => std::env::temp_dir()
            .join(format!("flash-{}", rustix::process::getuid().as_raw()))
            .join("sessions"),
    }
}

/// A name is 1 to 64 of `A-Z a-z 0-9 . _ -`, not starting with a dot:
/// it is a file name in the session directory.
fn check_name(name: &str) -> io::Result<()> {
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("not a session name: {name:?} (1-{MAX_NAME} of A-Z a-z 0-9 . _ -)"),
        ))
    }
}

/// A session's secret: 256 random bits.
#[derive(Clone, PartialEq, Eq)]
pub struct Token([u8; 32]);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

impl Token {
    /// A new token from the system's random source.
    pub fn generate() -> io::Result<Token> {
        let mut bytes = [0; 32];
        fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(Token(bytes))
    }

    /// A token from its 64 hex digits.
    pub fn from_hex(hex: &str) -> Option<Token> {
        let hex = hex.trim().as_bytes();
        if hex.len() != 64 {
            return None;
        }
        let digit = |b: u8| (b as char).to_digit(16);
        let mut bytes = [0; 32];
        for (i, pair) in hex.chunks(2).enumerate() {
            bytes[i] = u8::try_from(digit(pair[0])? * 16 + digit(pair[1])?).ok()?;
        }
        Some(Token(bytes))
    }

    /// The token as 64 lowercase hex digits.
    pub fn to_hex(&self) -> String {
        use std::fmt::Write as _;
        let mut s = String::with_capacity(64);
        for b in self.0 {
            let _ = write!(s, "{b:02x}");
        }
        s
    }

    /// Whether `hex` is this token, in time independent of where they
    /// differ.
    pub fn matches_hex(&self, hex: &str) -> bool {
        let Some(other) = Token::from_hex(hex) else {
            return false;
        };
        self.0
            .iter()
            .zip(other.0.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
    }

    /// Writes the token to `path`, readable and writable only by the
    /// user (`0600`), replacing a file there.
    pub fn write_to(&self, path: &Path) -> io::Result<()> {
        let _ = fs::remove_file(path);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(self.to_hex().as_bytes())?;
        file.write_all(b"\n")
    }

    /// The token stored at `path`.
    pub fn read_from(path: &Path) -> io::Result<Token> {
        let text = fs::read_to_string(path)?;
        Token::from_hex(&text).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: not a session token", path.display()),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn tokens_round_trip_through_hex_and_compare_whole() {
        let t = Token::generate().unwrap();
        let hex = t.to_hex();
        assert_eq!(hex.len(), 64);
        assert_eq!(Token::from_hex(&hex), Some(t.clone()));
        assert!(t.matches_hex(&hex));
        let mut other = hex.clone().into_bytes();
        other[63] = if other[63] == b'0' { b'1' } else { b'0' };
        assert!(!t.matches_hex(std::str::from_utf8(&other).unwrap()));
        assert!(!t.matches_hex(""));
        assert!(!t.matches_hex(&hex[..62]));
        assert!(!t.matches_hex(&"zz".repeat(32)));
        assert_ne!(Token::generate().unwrap(), t);
    }

    #[test]
    fn the_token_file_and_directory_are_the_users_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = SessionPaths::in_dir(&tmp.path().join("s"), "work").unwrap();
        paths.create_dir().unwrap();
        assert_eq!(fs::metadata(&paths.dir).unwrap().mode() & 0o777, 0o700);
        let t = Token::generate().unwrap();
        t.write_to(&paths.token).unwrap();
        assert_eq!(fs::metadata(&paths.token).unwrap().mode() & 0o777, 0o600);
        assert_eq!(Token::read_from(&paths.token).unwrap(), t);
        assert!(paths.socket.ends_with("work.sock"));
    }

    #[test]
    fn session_names_are_plain_file_names() {
        for bad in ["", ".hidden", "a/b", "../x", "with space", &"x".repeat(65)] {
            assert!(
                SessionPaths::in_dir(Path::new("/d"), bad).is_err(),
                "{bad:?}"
            );
        }
        for good in ["main", "a.b_c-1", &"x".repeat(64)] {
            assert!(
                SessionPaths::in_dir(Path::new("/d"), good).is_ok(),
                "{good:?}"
            );
        }
    }
}
