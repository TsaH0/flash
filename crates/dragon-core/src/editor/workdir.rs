//! `:cd` and `:pwd` (owner 2026-12-02; Helix's `change-current-directory`
//! and `show-directory`): Dragon's working directory, changed from the
//! command line, with the directories of what is typed after `cd`
//! suggested as Emacs' `C-x C-f` does for files.
//!
//! The core reads no file system: the frontend changes directory
//! ([`Request::ChangeDir`], answered by [`Editor::dir_changed`]) and lists
//! one ([`Request::ListDir`], answered by [`Editor::dir_listed`]). Open
//! documents keep their files: their paths are made absolute against the
//! old directory before the change, and again when it is done (an open
//! asked before the change ran in the old directory).

use std::path::{Path, PathBuf};

use super::prompt::{CommandSuggestion, PromptKind, SuggestionKind};
use super::{Editor, Effects, Request};

/// The most directory names one listing keeps (the frontend reads no
/// more).
pub const DIR_LIST_MAX: usize = 4096;

/// The listing behind `cd`'s suggestions: the directory last asked for
/// and, once answered, its subdirectories' names.
#[derive(Debug, Clone, Default)]
pub(super) struct DirListing {
    asked: Option<PathBuf>,
    listed: bool,
    names: Vec<String>,
}

/// `raw` as a `cd` command line: the command's name, the directory part
/// of its argument (through the last `/`), and the name being typed after
/// it. `None` for any other line.
fn cd_query(raw: &str) -> Option<(&str, &str, &str)> {
    let (name, arg) = raw.trim_start().split_once(' ')?;
    if !matches!(name, "cd" | "change-current-directory") {
        return None;
    }
    let arg = arg.trim_start();
    let cut = arg.rfind('/').map_or(0, |i| i + 1);
    Some((name, &arg[..cut], &arg[cut..]))
}

impl Editor {
    /// `dir` as typed: `~` and `~/x` from the home directory, a relative
    /// path from the working directory. `..` is left for the frontend.
    fn typed_dir(&self, dir: &str) -> PathBuf {
        let home = |rest: &str| match &self.home_dir {
            Some(h) => h.join(rest),
            None => PathBuf::from("~").join(rest),
        };
        if dir == "~" {
            return home("");
        }
        if let Some(rest) = dir.strip_prefix("~/") {
            return home(rest);
        }
        match &self.working_dir {
            Some(base) if Path::new(dir).is_relative() => base.join(dir),
            _ => PathBuf::from(dir),
        }
    }

    /// `change-current-directory` (`:cd`): to `arg`, home without one, the
    /// previous directory for `-`. Refused while a save runs: its file
    /// was named relative to the old directory.
    pub(super) fn cd_command(&mut self, arg: Option<&str>) -> Effects {
        let target = match arg {
            None => match &self.home_dir {
                Some(home) => home.clone(),
                None => return self.notify("cd: no home directory"),
            },
            Some("-") => match &self.previous_working_dir {
                Some(dir) => dir.clone(),
                None => return self.notify("cd: no previous directory"),
            },
            Some(dir) => self.typed_dir(dir),
        };
        if self.saves_owed.values().any(|&n| n > 0) {
            return self.notify("cd: a save is still running; try again when it is done");
        }
        self.pin_document_paths();
        self.request(Request::ChangeDir { path: target });
        Effects {
            requests: true,
            ..Effects::default()
        }
    }

    /// `show-directory` (`:pwd`).
    pub(super) fn pwd_command(&mut self) -> Effects {
        match self.working_dir.clone() {
            Some(dir) => {
                let shown = self.shown_dir(&dir);
                self.notify(shown)
            }
            None => self.notify("no working directory"),
        }
    }

    /// Makes every document's relative path absolute against the working
    /// directory, so it names the same file after a change.
    fn pin_document_paths(&mut self) {
        let Some(base) = self.working_dir.clone() else {
            return;
        };
        for (_, doc) in self.documents.iter_mut() {
            doc.anchor_path(&base);
        }
    }

    /// The outcome of a [`Request::ChangeDir`]: `Ok` with the directory
    /// now current (canonical), or why not.
    pub fn dir_changed(&mut self, result: Result<PathBuf, String>) -> Effects {
        match result {
            Ok(dir) => {
                self.pin_document_paths();
                self.previous_working_dir = self.working_dir.replace(dir.clone());
                self.dir_listing = DirListing::default();
                let shown = self.shown_dir(&dir);
                self.notify(shown)
            }
            Err(e) => self.notify(format_args!("cd: {e}")),
        }
    }

    /// While a `cd` line is typed, asks for its directory's listing once
    /// (after each event); with no command prompt, forgets it.
    pub(super) fn request_dir_listing(&mut self) {
        let typed = self
            .prompt
            .as_ref()
            .filter(|p| p.kind() == &PromptKind::Command)
            .and_then(|p| cd_query(p.completion_query()).map(|(_, dir, _)| dir.to_owned()));
        let Some(typed) = typed else {
            if self.dir_listing.asked.is_some() {
                self.dir_listing = DirListing::default();
            }
            return;
        };
        let dir = self.typed_dir(&typed);
        if self.dir_listing.asked.as_deref() == Some(dir.as_path()) {
            return;
        }
        self.dir_listing = DirListing {
            asked: Some(dir.clone()),
            ..DirListing::default()
        };
        self.requests.push(Request::ListDir { dir });
    }

    /// The answer to a [`Request::ListDir`]: the names of `dir`'s
    /// subdirectories (none if it could not be read). Dropped unless
    /// `dir` is the one asked for last.
    pub fn dir_listed(&mut self, dir: PathBuf, mut names: Vec<String>) -> Effects {
        if self.dir_listing.asked.as_deref() != Some(dir.as_path()) {
            return Effects::default();
        }
        names.truncate(DIR_LIST_MAX);
        self.dir_listing.listed = true;
        self.dir_listing.names = names;
        Effects {
            prompt: true,
            ..Effects::default()
        }
    }

    /// The suggestions for a `cd` line (`None`: `raw` is not one): the
    /// listed directories matching the name being typed, hidden ones only
    /// once a `.` is typed. Ranked as command names are.
    pub(super) fn cd_suggestions(
        &self,
        raw: &str,
        rank: impl Fn(&str, &str) -> Option<u8>,
    ) -> Option<Vec<(u8, CommandSuggestion)>> {
        let (name, typed, leaf) = cd_query(raw)?;
        let mut out = Vec::new();
        let listing = &self.dir_listing;
        if !listing.listed || listing.asked.as_deref() != Some(self.typed_dir(typed).as_path()) {
            return Some(out);
        }
        for dir in &listing.names {
            if dir.starts_with('.') && !leaf.starts_with('.') {
                continue;
            }
            if let Some(r) = rank(dir, leaf) {
                out.push((
                    r,
                    CommandSuggestion {
                        insert: format!("{name} {typed}{dir}/"),
                        label: format!("{dir}/"),
                        doc: String::new(),
                        kind: SuggestionKind::Directory,
                    },
                ));
            }
        }
        Some(out)
    }
}
