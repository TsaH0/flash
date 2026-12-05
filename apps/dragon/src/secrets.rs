//! Plugin secrets (Stage 13d D1): `[secrets]` says where a value is (an
//! environment variable, or the first line of a file); a `secret:<name>`
//! grant lets a plugin read it, when it asks, here. The value goes only to
//! the asking task: no message, error or log line here holds it.

use std::fs;
use std::io::Read;
use std::path::Path;

use dragon_core::{Capability, Editor, Owner, SecretSource, SecretValue};

/// The most of a secret file read: a token, not a document.
const MAX_FILE: u64 = 64 << 10;

/// `owner`'s secret `name`: refused without its grant, `"not configured"`
/// without a `[secrets]` entry, else read from the environment (`env`) or
/// the file (`~` is `home`).
pub fn read(
    editor: &Editor,
    owner: Owner,
    name: &str,
    env: impl Fn(&str) -> Option<String>,
    home: &Path,
) -> Result<SecretValue, String> {
    let cap = Capability::Secret {
        name: name.to_owned(),
    };
    if !editor.plugin_may(owner, cap.clone()) {
        return Err(editor.refusal(owner, cap));
    }
    let Some(source) = editor.secret_source(name) else {
        return Err(format!(
            "secret {name}: not configured ([secrets] in config.toml)"
        ));
    };
    let value = match source {
        SecretSource::Env(var) => env(var)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("secret {name}: the environment variable {var} is unset"))?,
        SecretSource::File(path) => {
            let path = match path.strip_prefix("~/") {
                Some(rest) => home.join(rest),
                None => path.into(),
            };
            let mut text = String::new();
            fs::File::open(&path)
                .and_then(|f| f.take(MAX_FILE).read_to_string(&mut text))
                .map_err(|e| format!("secret {name}: {}: {}", path.display(), e.kind()))?;
            text.lines().next().unwrap_or("").trim().to_owned()
        }
    };
    if value.is_empty() {
        return Err(format!("secret {name}: empty"));
    }
    Ok(SecretValue(value))
}
