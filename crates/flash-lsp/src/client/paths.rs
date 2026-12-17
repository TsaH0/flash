//! Workspace roots, and paths as `file:` URIs and back.

use std::path::{Path, PathBuf};

use flash_core::lsp::ServerConfig;

/// `path` made absolute against the working directory (no file system
/// access; `..` kept).
fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The outermost ancestor directory of `path` holding one of `roots`,
/// below `$HOME`; else `path`'s directory. A relative `path` is taken
/// from the working directory.
pub fn workspace_root(path: &Path, roots: &[String]) -> PathBuf {
    let path = absolute(path);
    let dir = path
        .parent()
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut found = None;
    for ancestor in dir.ancestors() {
        if home
            .as_deref()
            .is_some_and(|h| ancestor == h || h.starts_with(ancestor))
        {
            break;
        }
        if roots.iter().any(|m| ancestor.join(m).exists()) {
            found = Some(ancestor.to_path_buf());
        }
    }
    found.unwrap_or(dir)
}

/// The name part of a server's key: its name and a fingerprint of its whole
/// configuration, so a document attached with a changed command, args or
/// roots starts a server of its own instead of joining the one running the
/// old configuration (which stops when its last document leaves).
pub(super) fn server_key(config: &ServerConfig) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    config.hash(&mut h);
    format!("{}#{:016x}", config.name, h.finish())
}

/// `file://` URI of an absolute (or made absolute) path, percent-encoded.
pub fn file_uri(path: &Path) -> String {
    let absolute = absolute(path);
    let mut out = String::from("file://");
    for b in absolute.to_string_lossy().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The path of a `file://` URI. Its authority must be empty or `localhost`
/// (any case); another host's file is not a local path
/// (`file://localhost/a` read as the relative `localhost/a`).
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let slash = rest.find('/')?;
    let (host, rest) = rest.split_at(slash);
    if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(String::from_utf8(out).ok()?))
}
