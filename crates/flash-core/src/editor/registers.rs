//! Registers (Stage 11b-1 T2), as Helix 25.07.1 has them
//! (`docs/reference/helix-25.07.1/view-register.rs.txt`):
//!
//! - `"` the default (yank, delete, change, paste), and any other char a
//!   named register;
//! - `_` discards what is written and reads empty;
//! - `.` the selections' text, `#` their indices from 1, `%` the
//!   document's name: read-only;
//! - `/` the search pattern: reading gives it, writing sets it;
//! - `+` and `*` the system clipboard: a write also goes out through
//!   [`Request::Clipboard`] (OSC 52); reading it needs an external command
//!   and comes with 11c.
//!
//! `"x` selects register `x` for the next command, which consumes it
//! whatever it is (Helix's `selected_register`).

use std::collections::HashMap;
use std::fmt;

use super::{Editor, Request, ViewId};
use crate::search::Matcher;

/// The register a command uses when none is selected.
pub const DEFAULT_REGISTER: char = '"';

/// Named registers' values, one per selection.
#[derive(Debug, Clone, Default)]
pub struct Registers {
    named: HashMap<char, Vec<String>>,
}

/// Why a register cannot be read or written.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterError {
    /// `.`, `#`, `%` cannot be written.
    ReadOnly(char),
    /// `+`, `*`: reading the system clipboard comes with 11c's runner.
    ClipboardRead(char),
    /// Nothing is in it.
    Empty(char),
    /// `/` was given text that is not a valid pattern.
    BadPattern(String),
    /// `+`, `*` written while plugin `.0` acts without a `clipboard` grant: plugins may not use the
    /// system clipboard (Stage 12c final review).
    PluginClipboard(String),
}

impl fmt::Display for RegisterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegisterError::ReadOnly(c) => write!(f, "register [{c}] is read-only"),
            RegisterError::ClipboardRead(c) => write!(
                f,
                "register [{c}]: reading the system clipboard comes with 11c (it needs an external command)"
            ),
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
            '+' | '*' => Err(RegisterError::ClipboardRead(name)),
            _ => self
                .registers
                .named
                .get(&name)
                .filter(|v| !v.is_empty())
                .cloned()
                .ok_or(RegisterError::Empty(name)),
        }
    }

    /// Puts `text` on the system clipboard as `"+y` would, for the acting
    /// plugin if it has a `clipboard` grant (Stage 13a-2, the explorer's
    /// `Y`); the refusal's message otherwise.
    pub fn set_clipboard(&mut self, text: &str) -> Result<(), String> {
        self.write_register('+', vec![text.to_owned()])
            .map_err(|e| e.to_string())
    }

    /// Writes `values` (one per selection) to register `name`.
    pub(crate) fn write_register(
        &mut self,
        name: char,
        values: Vec<String>,
    ) -> Result<(), RegisterError> {
        match name {
            '_' => Ok(()),
            '.' | '#' | '%' => Err(RegisterError::ReadOnly(name)),
            '/' => {
                let Some(pattern) = values.last() else {
                    return Err(RegisterError::Empty('/'));
                };
                let matcher =
                    Matcher::new(pattern).map_err(|e| RegisterError::BadPattern(e.to_string()))?;
                self.set_search(matcher);
                Ok(())
            }
            '+' | '*' => {
                // Unless the plugin has a `clipboard` grant (Stage 13a-2).
                if let Some(plugin) = self.plugin_acting()
                    && !self.plugin_may(plugin, super::Capability::Clipboard)
                {
                    let name = self.owner_name(plugin).unwrap_or("?").to_owned();
                    return Err(RegisterError::PluginClipboard(name));
                }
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
