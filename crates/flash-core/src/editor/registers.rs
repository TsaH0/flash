//! Registers, as Helix 25.07.1 has them (`helix-view/src/register.rs`):
//!
//! - `"` the default (yank, delete, change, paste), and any other char a
//!   named register;
//! - `_` discards what is written and reads empty;
//! - `.` the selections' text, `#` their indices from 1, `%` the
//!   document's name: read-only;
//! - `/` the search pattern: reading gives it, writing sets it;
//! - `+` and `*` the system clipboard: a write also goes out through
//!   [`Request::Clipboard`] (OSC 52, or the GUI's clipboard); a read asks
//!   the frontend's [`ClipboardReader`], when it gave one (the GUI does),
//!   and gives back the yanked pieces while the clipboard still holds
//!   them (Helix's `read_from_clipboard`).
//!
//! `"x` selects register `x` for the next command, which consumes it
//! whatever it is (Helix's `selected_register`).

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use super::{Editor, Request, ViewId};

/// The register a command uses when none is selected.
pub const DEFAULT_REGISTER: char = '"';

/// Reads the system clipboard's text for `+` and `*`, given by the
/// frontend that can ([`Editor::set_clipboard_reader`]); the error is
/// shown as `register [+]: <error>`. It runs on the editor's thread, so it
/// must not block for long (the GUI's waits a bounded time).
pub type ClipboardReader = Arc<dyn Fn() -> Result<String, String> + Send + Sync>;

/// Named registers' values, one per selection.
#[derive(Clone, Default)]
pub struct Registers {
    named: HashMap<char, Vec<String>>,
    reader: Option<ClipboardReader>,
}

impl fmt::Debug for Registers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Registers")
            .field("named", &self.named)
            .field("reader", &self.reader.as_ref().map(|_| ".."))
            .finish()
    }
}

/// Why a register cannot be read or written.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterError {
    /// `.`, `#`, `%` cannot be written.
    ReadOnly(char),
    /// `+`, `*`: this frontend gave no [`ClipboardReader`] (the terminal).
    ClipboardRead(char),
    /// `+`, `*`: the frontend's reader failed, and why.
    ClipboardFailed(char, String),
    /// Nothing is in it.
    Empty(char),
    /// `/` was given text that is not a valid pattern.
    BadPattern(String),
    /// `+`, `*` read or written while plugin `.0` acts without a `clipboard` grant: plugins may not
    /// use the system clipboard.
    PluginClipboard(String),
}

impl fmt::Display for RegisterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegisterError::ReadOnly(c) => write!(f, "register [{c}] is read-only"),
            RegisterError::ClipboardRead(c) => write!(
                f,
                "register [{c}]: this frontend cannot read the system clipboard"
            ),
            RegisterError::ClipboardFailed(c, e) => write!(f, "register [{c}]: {e}"),
            RegisterError::Empty(c) => write!(f, "register [{c}] is empty"),
            RegisterError::BadPattern(e) => write!(f, "register [/]: {e}"),
            RegisterError::PluginClipboard(p) => {
                write!(f, "plugin {p} may not use the system clipboard")
            }
        }
    }
}

impl std::error::Error for RegisterError {}

/// The line ending the clipboard's text is joined with (Helix's
/// `NATIVE_LINE_ENDING`).
const NATIVE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

impl Editor {
    /// The register the running command uses: the one `"` selected for
    /// it, else `"`. It is consumed: a second call gives `"`.
    pub(crate) fn take_register(&mut self) -> char {
        self.command_register.take().unwrap_or(DEFAULT_REGISTER)
    }

    /// The default register's values (`"`).
    pub fn register(&self) -> &[String] {
        self.registers
            .named
            .get(&DEFAULT_REGISTER)
            .map_or(&[], Vec::as_slice)
    }

    /// Register `name`'s values, as seen from `view` (`.`, `#`, `%` read
    /// its selection and document).
    pub fn read_register(&self, name: char, view: ViewId) -> Result<Vec<String>, RegisterError> {
        let doc = || self.view_document(view).map(|(_, d)| d);
        match name {
            '_' => Ok(Vec::new()),
            '#' => {
                let n = doc()
                    .and_then(|d| d.selection(view))
                    .map_or(0, |s| s.ranges().len());
                Ok((1..=n).map(|i| i.to_string()).collect())
            }
            '.' => {
                let Some(d) = doc() else {
                    return Ok(Vec::new());
                };
                let text = d.text();
                Ok(d.selection(view).map_or_else(Vec::new, |s| {
                    s.ranges()
                        .iter()
                        .map(|r| {
                            text.slice(r.start()..r.end())
                                .map(|s| s.to_string())
                                .unwrap_or_default()
                        })
                        .collect()
                }))
            }
            '%' => Ok(vec![doc().and_then(|d| d.path()).map_or_else(
                || "[scratch]".to_owned(),
                |p| p.display().to_string(),
            )]),
            '/' => match self.search_pattern() {
                "" => Err(RegisterError::Empty('/')),
                p => Ok(vec![p.to_owned()]),
            },
            '+' | '*' => self.read_clipboard(name),
            _ => self
                .registers
                .named
                .get(&name)
                .filter(|v| !v.is_empty())
                .cloned()
                .ok_or(RegisterError::Empty(name)),
        }
    }

    /// Sets (or, with `None`, removes) how `+` and `*` read the system
    /// clipboard: without one, reading them is an error.
    pub fn set_clipboard_reader(&mut self, reader: Option<ClipboardReader>) {
        self.registers.reader = reader;
    }

    /// `+` or `*` read through the frontend's reader: the pieces last
    /// written to `name` while the clipboard still holds them joined,
    /// else the clipboard's text as one piece (Helix's
    /// `read_from_clipboard`). A plugin needs the `clipboard` grant, as
    /// for writing.
    fn read_clipboard(&self, name: char) -> Result<Vec<String>, RegisterError> {
        self.check_plugin_clipboard()?;
        // What was just written may not have reached the system yet (a key
        // in a macro): it is what the clipboard will hold.
        if self
            .requests
            .iter()
            .any(|r| matches!(r, Request::Clipboard { .. }))
            && let Some(saved) = self.registers.named.get(&name)
        {
            return Ok(saved.clone());
        }
        let reader = self
            .registers
            .reader
            .as_ref()
            .ok_or(RegisterError::ClipboardRead(name))?;
        let contents = reader().map_err(|e| RegisterError::ClipboardFailed(name, e))?;
        if contents.is_empty() {
            return Err(RegisterError::Empty(name));
        }
        match self.registers.named.get(&name) {
            Some(saved) if contents_are_saved(saved, &contents) => Ok(saved.clone()),
            _ => Ok(vec![contents]),
        }
    }

    /// Refuses the acting plugin the system clipboard unless it has the
    /// `clipboard` grant.
    fn check_plugin_clipboard(&self) -> Result<(), RegisterError> {
        if let Some(plugin) = self.plugin_acting()
            && !self.plugin_may(plugin, super::Capability::Clipboard)
        {
            let name = self.owner_name(plugin).unwrap_or("?").to_owned();
            return Err(RegisterError::PluginClipboard(name));
        }
        Ok(())
    }

    /// Puts `text` on the system clipboard as `"+y` would, for the acting
    /// plugin if it has a `clipboard` grant (the explorer's `Y`); the
    /// refusal's message otherwise.
    pub fn set_clipboard(&mut self, text: &str) -> Result<(), String> {
        self.write_register('+', vec![text.to_owned()])
            .map_err(|e| e.to_string())
    }

    /// Writes `values` (one per selection) to register `name`.
    pub fn write_register(&mut self, name: char, values: Vec<String>) -> Result<(), RegisterError> {
        match name {
            '_' => Ok(()),
            '.' | '#' | '%' => Err(RegisterError::ReadOnly(name)),
            '/' => {
                let Some(pattern) = values.last() else {
                    return Err(RegisterError::Empty('/'));
                };
                let matcher = self
                    .search_matcher(pattern)
                    .map_err(|e| RegisterError::BadPattern(e.to_string()))?;
                self.set_search(matcher);
                Ok(())
            }
            '+' | '*' => {
                self.check_plugin_clipboard()?;
                self.request(Request::Clipboard {
                    text: values.join(NATIVE),
                });
                self.registers.named.insert(name, values);
                Ok(())
            }
            _ => {
                self.registers.named.insert(name, values);
                Ok(())
            }
        }
    }
}

/// Whether `contents` is exactly `saved`'s pieces joined with [`NATIVE`]
/// (Helix's `contents_are_saved`, with pieces in selection order; Helix
/// also accepts trailing text after them, which would drop it on paste).
fn contents_are_saved(saved: &[String], contents: &str) -> bool {
    let mut rest = contents;
    for (i, piece) in saved.iter().enumerate() {
        if i > 0 {
            let Some(after) = rest.strip_prefix(NATIVE) else {
                return false;
            };
            rest = after;
        }
        let Some(after) = rest.strip_prefix(piece.as_str()) else {
            return false;
        };
        rest = after;
    }
    rest.is_empty() && !saved.is_empty()
}
