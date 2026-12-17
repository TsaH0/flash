//! Carrying out the editor's requests: the only place the binary touches
//! files on the editor's behalf.

use std::env;
use std::fs;
use std::io::{self, Write};
use std::num::NonZeroU8;
use std::path::{Path, PathBuf};

use crate::clipboard;
use flash_core::{Editor, Effects, OptionId, OptionValue, Request, Text, file, trace};
use flash_term::{osc52, terminal as term};

/// The user's config file and the command line's overrides of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    pub config: Option<PathBuf>,
    /// `--tab-width`: wins over the config, also after a reload.
    pub tab_width: Option<NonZeroU8>,
    /// The Luau init script ([`crate::plugins::init_path`]).
    pub init: Option<PathBuf>,
}

impl Settings {
    /// The config file: `cli` (`--config`), else
    /// `$XDG_CONFIG_HOME/flash/config.toml`, else
    /// `$HOME/.config/flash/config.toml`.
    pub fn config_path(cli: Option<PathBuf>) -> Option<PathBuf> {
        let nonempty =
            |v: Option<std::ffi::OsString>| v.filter(|v| !v.is_empty()).map(PathBuf::from);
        cli.or_else(|| {
            nonempty(env::var_os("XDG_CONFIG_HOME")).map(|d| d.join("flash/config.toml"))
        })
        .or_else(|| nonempty(env::var_os("HOME")).map(|h| h.join(".config/flash/config.toml")))
    }
}

/// Reads the config file and applies it as the user layer (a missing file
/// clears it; an unreadable one is reported and changes nothing), then the
/// command line's overrides, then the terminal options (the keyboard
/// protocol flag, pushed or popped at once if the terminal is entered).
/// Returns the effects and the [`trace::content_hash`] of the text
/// applied, if any.
pub fn load_config(editor: &mut Editor, settings: &Settings) -> (Effects, Option<u64>) {
    let (fx, hash) = match &settings.config {
        Some(path) => match fs::read(path) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => {
                    let hash = trace::content_hash(&Text::from(text.as_str()));
                    let source = path.display().to_string();
                    (editor.load_config(&source, Some(&text)), Some(hash))
                }
                Err(_) => (
                    editor.notify(format!("{}: not UTF-8; config not loaded", path.display())),
                    None,
                ),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => (editor.load_config("", None), None),
            Err(e) => (editor.notify(format!("{}: {e}", path.display())), None),
        },
        None => (editor.load_config("", None), None),
    };
    if let Some(n) = settings.tab_width {
        editor.set_tab_width(n);
    }
    let kitty = !matches!(
        editor.option(OptionId::KITTY_KEYBOARD, None),
        Some(OptionValue::Bool(false))
    );
    let fx = match term::set_kitty_keyboard(kitty) {
        Ok(()) => fx,
        Err(e) => fx.or(editor.notify(format_args!("keyboard protocol: {e}"))),
    };
    (fx, hash)
}

/// What a request needs from the caller beyond what [`execute`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Done; these are the effects on the editor.
    Done(Effects),
    /// Suspend the process (the caller owns the terminal).
    Suspend,
}

/// Performs `request` for `editor`: saves and opens files (reporting back
/// through `Editor::saved` / `Editor::opened`), and writes the clipboard
/// escape to `out`. Errors only if writing to `out` fails.
pub fn execute(
    editor: &mut Editor,
    request: Request,
    out: &mut impl Write,
    settings: &Settings,
) -> io::Result<Outcome> {
    Ok(match request {
        Request::Save { doc, path, force } => {
            // What a plugin that claimed the document's saves gives, in
            // place of its text (a notebook's JSON for its cells).
            let claimed = match editor.save_text(doc) {
                None => return Ok(Outcome::Done(Effects::default())),
                Some(Ok(claimed)) => claimed,
                Some(Err(message)) => {
                    let error = file::SaveError::Io {
                        phase: file::Phase::Write,
                        kind: io::ErrorKind::Other,
                        message,
                    };
                    return Ok(Outcome::Done(editor.saved(doc, path, Err(error))));
                }
            };
            let result = match editor.document(doc) {
                Some(d) => {
                    // The conflict check compares against what was loaded
                    // from (or saved to) the document's file, if `path`
                    // names it under any spelling; a new path must not
                    // exist yet.
                    let own = d.path().zip(d.disk());
                    match &claimed {
                        Some(text) => file::save_document(&path, text, false, own, force),
                        None => file::save_document(&path, d.text(), d.bom(), own, force),
                    }
                }
                None => return Ok(Outcome::Done(Effects::default())),
            };
            Outcome::Done(editor.saved(doc, path, result))
        }
        Request::Open { path, target } => {
            let result = file::load(&path);
            Outcome::Done(editor.opened_at(path, target, result))
        }
        Request::Reload { doc, path, force } => {
            let result = file::load(&path);
            Outcome::Done(editor.reloaded(doc, path, force, result))
        }
        // Without the I/O worker (it runs it in order with saves).
        Request::ChangeDir { path } => Outcome::Done(editor.dir_changed(change_dir(&path))),
        // Here, before the next key: a Tab typed straight after `cd sr`
        // finds its suggestions (one directory, a bounded read).
        Request::ListDir { dir } => {
            let names = list_dirs(&dir);
            Outcome::Done(editor.dir_listed(dir, names))
        }
        Request::Clipboard { text } if clipboard::write(&text) => Outcome::Done(Effects::default()),
        Request::Clipboard { text } => match osc52::sequence(&text, osc52::MAX_TEXT) {
            Some(seq) => {
                out.write_all(&seq)?;
                Outcome::Done(Effects::default())
            }
            None => Outcome::Done(editor.notify(format!(
                "{} bytes is too large for the system clipboard; kept in the register",
                text.len()
            ))),
        },
        Request::Suspend => Outcome::Suspend,
        Request::LoadConfig => Outcome::Done(load_config(editor, settings).0),
        _ => Outcome::Done(Effects::default()),
    })
}

/// `:cd`: makes `path` the process's working directory (so a relative path
/// opened next is found from it); the directory, `..` and links resolved.
pub fn change_dir(path: &Path) -> Result<PathBuf, String> {
    let dir = fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !dir.is_dir() {
        return Err(format!("{}: not a directory", path.display()));
    }
    env::set_current_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir)
}

/// The names of `dir`'s subdirectories (links to directories included),
/// sorted; at most [`DIR_LIST_MAX`](flash_core::DIR_LIST_MAX), from at most
/// eight times as many entries. None if it cannot be read.
pub fn list_dirs(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .take(flash_core::DIR_LIST_MAX * 8)
        .filter_map(Result::ok)
        .filter(|e| match e.file_type() {
            Ok(t) if t.is_symlink() => e.path().is_dir(),
            Ok(t) => t.is_dir(),
            Err(_) => false,
        })
        .filter_map(|e| e.file_name().into_string().ok())
        .take(flash_core::DIR_LIST_MAX)
        .collect();
    names.sort();
    names
}

#[cfg(test)]
#[path = "requests_tests.rs"]
mod tests;
