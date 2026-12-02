//! The command line's presentation options and its live suggestions:
//! registered commands, the names the command line itself knows, and
//! after `set`/`setlocal` option names, then a bool's or a choice's
//! values. Tab and Shift-Tab cycle through them.

use super::options::{OptionId, OptionKind, OptionValue};
use super::prompt::{CommandSuggestion, PromptKind, SuggestionKind};
use super::{CmdlineBorder, CmdlinePosition, CmdlineStyle, Editor, Effects};

/// The most suggestions listed (and cycled through) at once.
pub const SUGGESTIONS_MAX: usize = 32;

/// The names [`Editor::command_line`] handles itself, with what they do.
/// Each is suggested as itself; those that take an argument with a space.
const LINE_NAMES: [(&str, &str, bool); 14] = [
    ("w", "Save the current document (w <path>: save as).", true),
    ("q", "Quit; refused while a document is modified.", false),
    ("q!", "Quit without saving.", false),
    ("wq", "Save, then quit.", false),
    ("o", "Open a file.", true),
    ("e", "Open a file.", true),
    (
        "cd",
        "Change the working directory (none: home; -: the previous one).",
        true,
    ),
    ("pwd", "Show the working directory.", false),
    ("noh", "Clear the search highlight.", false),
    ("sp", "Split the view.", false),
    ("vs", "Split the view vertically.", false),
    ("on", "Close every other view.", false),
    ("set", "Set a global option: set <name> <value>.", true),
    (
        "setlocal",
        "Set an option for this view: setlocal <name> <value>.",
        true,
    ),
];

impl Editor {
    /// The `cmdline-style` option.
    pub fn cmdline_style(&self) -> CmdlineStyle {
        match self.option(OptionId::CMDLINE_STYLE, None) {
            Some(OptionValue::Choice(1)) => CmdlineStyle::Noice,
            Some(OptionValue::Choice(2)) => CmdlineStyle::Flow,
            Some(OptionValue::Choice(3)) => CmdlineStyle::Classic,
            Some(OptionValue::Choice(4)) => CmdlineStyle::Zed,
            Some(OptionValue::Choice(5)) => CmdlineStyle::Minimal,
            _ => CmdlineStyle::Auto,
        }
    }

    /// Resolves the default for `:` while leaving other prompts to the frontend.
    pub fn prompt_style(&self, kind: &PromptKind) -> CmdlineStyle {
        match (self.cmdline_style(), kind) {
            (CmdlineStyle::Auto, PromptKind::Command) => CmdlineStyle::Zed,
            (style, PromptKind::Command) => style,
            (CmdlineStyle::Zed | CmdlineStyle::Minimal, _) => CmdlineStyle::Auto,
            (style, _) => style,
        }
    }

    /// The `cmdline-position` option.
    pub fn cmdline_position(&self) -> CmdlinePosition {
        match self.option(OptionId::CMDLINE_POSITION, None) {
            Some(OptionValue::Choice(1)) => CmdlinePosition::TopRight,
            Some(OptionValue::Choice(2)) => CmdlinePosition::Top,
            Some(OptionValue::Choice(3)) => CmdlinePosition::Bottom,
            _ => CmdlinePosition::Center,
        }
    }

    /// The `cmdline-border` option.
    pub fn cmdline_border(&self) -> CmdlineBorder {
        match self.option(OptionId::CMDLINE_BORDER, None) {
            Some(OptionValue::Choice(1)) => CmdlineBorder::Single,
            Some(OptionValue::Choice(2)) => CmdlineBorder::Double,
            Some(OptionValue::Choice(3)) => CmdlineBorder::Heavy,
            Some(OptionValue::Choice(4)) => CmdlineBorder::None,
            _ => CmdlineBorder::Rounded,
        }
    }

    /// The open command prompt's suggestions (at most [`SUGGESTIONS_MAX`],
    /// best first) and the one Tab put in the input, if cycling. Empty
    /// for any other prompt, or with `cmdline-suggestions` off.
    pub fn command_suggestions(&self) -> (Vec<CommandSuggestion>, Option<usize>) {
        let Some(prompt) = self.prompt.as_ref() else {
            return (Vec::new(), None);
        };
        if prompt.kind() != &PromptKind::Command
            || matches!(
                self.option(OptionId::CMDLINE_SUGGESTIONS, None),
                Some(OptionValue::Bool(false))
            )
        {
            return (Vec::new(), None);
        }
        (
            self.suggestions_for(prompt.completion_query()),
            prompt.completion(),
        )
    }

    /// `prompt-complete-next`/`-prev`: the next (previous) suggestion
    /// into the command line; the first (last) one on the first Tab.
    pub(crate) fn prompt_complete(&mut self, forward: bool) -> Effects {
        let (list, at) = self.command_suggestions();
        let Some(prompt) = self.prompt.as_mut() else {
            return Effects::default();
        };
        let len = list.len();
        if len == 0 {
            return Effects::default();
        }
        let next = match (at, forward) {
            (Some(i), true) => (i + 1) % len,
            (Some(i), false) => (i + len - 1) % len,
            (None, true) => 0,
            (None, false) => len - 1,
        };
        let query = prompt.completion_query().to_owned();
        let Some(chosen) = list.into_iter().nth(next) else {
            return Effects::default();
        };
        let lone_dir = len == 1 && chosen.kind == SuggestionKind::Directory;
        prompt.complete_to(query, next, chosen.insert);
        // A lone directory is taken as typed: the next Tab goes on inside
        // it, as Emacs' C-x C-f does.
        if lone_dir {
            prompt.accept_completion();
        }
        Effects {
            prompt: true,
            ..Effects::default()
        }
    }

    /// The suggestions for command line `raw`: prefix matches first, then
    /// substring, then subsequence (ASCII case ignored), each by name.
    fn suggestions_for(&self, raw: &str) -> Vec<CommandSuggestion> {
        let raw = raw.trim_start();
        let mut out: Vec<(u8, CommandSuggestion)> = Vec::new();
        let set = ["set", "setlocal"]
            .into_iter()
            .find_map(|name| Some((name, raw.strip_prefix(name)?.strip_prefix(' ')?)));
        if let Some((set, rest)) = set {
            let rest = rest.trim_start();
            match rest.split_once(' ') {
                // `set name value`: the option's values.
                Some((name, value)) => {
                    let Some(info) = self.options.iter().find(|o| o.name == name) else {
                        return Vec::new();
                    };
                    let value = value.trim_start();
                    let values: Vec<&str> = match info.kind {
                        OptionKind::Bool => vec!["true", "false"],
                        OptionKind::Choice(names) => names.iter().map(|n| &**n).collect(),
                        _ => Vec::new(),
                    };
                    for v in values {
                        if let Some(rank) = match_rank(v, value) {
                            out.push((
                                rank,
                                CommandSuggestion {
                                    insert: format!("{set} {name} {v}"),
                                    label: v.to_owned(),
                                    doc: info.doc.to_owned(),
                                    kind: SuggestionKind::Value,
                                },
                            ));
                        }
                    }
                }
                // `set na`: option names.
                None => {
                    for info in self.options.iter() {
                        if let Some(rank) = match_rank(info.name, rest) {
                            out.push((
                                rank,
                                CommandSuggestion {
                                    insert: format!("{set} {} ", info.name),
                                    label: info.name.to_owned(),
                                    doc: info.doc.to_owned(),
                                    kind: SuggestionKind::Option,
                                },
                            ));
                        }
                    }
                }
            }
        } else if let Some(dirs) = self.cd_suggestions(raw, match_rank) {
            out = dirs;
        } else if let Some(rest) = raw.strip_prefix("theme ") {
            let query = rest.trim_start();
            for preset in crate::themes::builtin_theme_presets() {
                if let Some(rank) = match_rank(preset.name, query) {
                    out.push((
                        rank,
                        CommandSuggestion {
                            insert: format!("theme {}", preset.name),
                            label: preset.name.to_owned(),
                            doc: preset.description.to_owned(),
                            kind: SuggestionKind::Value,
                        },
                    ));
                }
            }
        } else if let Some(rest) = raw.strip_prefix("notify ") {
            let query = rest.trim_start();
            if !query.contains(' ') {
                for (lvl, doc) in [
                    ("info", "Informational notification toast."),
                    ("success", "Success notification toast."),
                    ("warn", "Warning notification toast."),
                    ("error", "Error notification toast."),
                    ("progress", "Progress notification toast."),
                ] {
                    if let Some(rank) = match_rank(lvl, query) {
                        out.push((
                            rank,
                            CommandSuggestion {
                                insert: format!("notify {lvl} "),
                                label: lvl.to_owned(),
                                doc: doc.to_owned(),
                                kind: SuggestionKind::Value,
                            },
                        ));
                    }
                }
            }
        } else if !raw.contains(' ') {
            for (name, doc, takes_arg) in LINE_NAMES {
                if let Some(rank) = match_rank(name, raw) {
                    out.push((
                        rank,
                        CommandSuggestion {
                            insert: if takes_arg {
                                format!("{name} ")
                            } else {
                                name.to_owned()
                            },
                            label: name.to_owned(),
                            doc: doc.to_owned(),
                            kind: SuggestionKind::Alias,
                        },
                    ));
                }
            }
            for info in self.commands.iter() {
                if let Some(rank) = match_rank(info.name, raw) {
                    out.push((
                        rank,
                        CommandSuggestion {
                            insert: info.name.to_owned(),
                            label: info.name.to_owned(),
                            doc: info.doc.to_owned(),
                            kind: SuggestionKind::Command,
                        },
                    ));
                }
            }
        }
        // Stable: equal ranks and labels keep their order (an alias
        // before a command of the same name).
        out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.label.cmp(&b.1.label)));
        out.truncate(SUGGESTIONS_MAX);
        out.into_iter().map(|(_, s)| s).collect()
    }
}

/// How `candidate` matches `query`, ASCII case ignored: 0 a prefix (or
/// an empty query), 1 a substring, 2 a subsequence; `None` no match. No
/// allocation: it runs for every command on every frame the list shows.
fn match_rank(candidate: &str, query: &str) -> Option<u8> {
    let (c, q) = (candidate.as_bytes(), query.as_bytes());
    if q.len() > c.len() {
        return None;
    }
    if c[..q.len()].eq_ignore_ascii_case(q) {
        return Some(0);
    }
    if c.windows(q.len()).any(|w| w.eq_ignore_ascii_case(q)) {
        return Some(1);
    }
    let mut want = q.iter().peekable();
    for b in c {
        if want.peek().is_some_and(|w| w.eq_ignore_ascii_case(b)) {
            want.next();
        }
    }
    want.peek().is_none().then_some(2)
}

#[cfg(test)]
mod tests {
    use super::match_rank;

    #[test]
    fn match_rank_orders_prefix_substring_subsequence() {
        assert_eq!(match_rank("save", ""), Some(0));
        assert_eq!(match_rank("save", "SA"), Some(0));
        assert_eq!(match_rank("file-save", "save"), Some(1));
        assert_eq!(match_rank("split-vertical", "spv"), Some(2));
        assert_eq!(match_rank("save", "saves"), None);
        assert_eq!(match_rank("save", "x"), None);
        // A multi-byte name: compared by bytes, never split.
        assert_eq!(match_rank("é-name", "name"), Some(1));
    }
}
