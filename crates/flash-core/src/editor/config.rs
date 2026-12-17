//! Configuration from TOML: options and key bindings.
//!
//! ```toml
//! [options]
//! tab-width = 8
//! cursor-shape-insert = "underline"
//!
//! [keys.normal]
//! "g g" = "move-document-start"
//! "C-s" = false            # unbind
//! "Q" = "insert-text TODO" # a command with an argument
//!
//! [theme]
//! "ui.selection" = { bg = "#264f78" }
//! ```
//!
//! The default keymap is the embedded `default-config.toml`, applied by
//! [`Editor::new`] through the same code as a user's file, into the
//! default layer: its `[options]` set option defaults. A user's file goes
//! into the user layer: its `[options]` set global values. Every entry is
//! checked on its own; a bad one is reported and skipped, and everything
//! else applies (a config never prevents startup). Applying replaces the
//! owner's previous layers and values as a whole, after checking.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use super::keymap::{Bind, KeySeq, parse_sequence};
use super::mode::ModeId;
use super::owner::Owner;
use super::{Editor, OptionId, OptionKind, OptionValue};
use crate::theme::{Style, UI_SCOPES};

#[cfg(test)]
mod tests;

/// The default configuration: the default keymap.
pub const DEFAULT_CONFIG: &str = include_str!("default-config.toml");
/// Minimal microkernel config (insert-mode & low-level prompt/picker navigation only).
pub const MINIMAL_CONFIG: &str = include_str!("minimal-config.toml");

/// A problem with one config entry (or the whole file, if it does not
/// parse).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// Where the config came from (a path, or "default config").
    pub source: String,
    /// The entry, e.g. `keys.normal."g g"` or `options.tab-width`.
    pub entry: String,
    pub reason: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.entry.is_empty() {
            write!(f, "{}: {}", self.source, self.reason)
        } else {
            write!(f, "{}: {}: {}", self.source, self.entry, self.reason)
        }
    }
}

impl std::error::Error for ConfigError {}

/// A checked config, ready to apply.
struct Checked {
    options: Vec<(OptionId, OptionValue)>,
    keys: Vec<(ModeId, Vec<(KeySeq, Bind)>)>,
    theme: BTreeMap<String, Style>,
    /// `[language-server.<name>]`.
    servers: BTreeMap<String, crate::lsp::ServerConfig>,
    /// `[languages.<name>] language-servers`.
    languages: BTreeMap<String, Vec<String>>,
    /// `[languages.<name>] comment-token`.
    comment_tokens: BTreeMap<String, String>,
    /// `[plugins.<name>] allow = [...]`, if the file has a `[plugins]`
    /// section.
    grants: Option<std::collections::HashMap<String, super::plugin_state::Grant>>,
    /// `[plugins] disabled = [...]`.
    disabled: Option<Vec<String>>,
    /// `[plugins] enabled = [...]`: bundled plugins off by default to turn on.
    enabled: Option<Vec<String>>,
    /// `[plugins] only = [...]`: the bundled plugins to run, and no others.
    only: Option<Vec<String>>,
    /// `[secrets]`, if the file has one.
    secrets: Option<std::collections::HashMap<String, super::SecretSource>>,
}

impl Editor {
    /// Applies the user's config file (`text`, or `None` if there is none,
    /// which clears the user layer) from `source`, and says on the status
    /// line how it went. The skipped entries are in
    /// [`config_errors`](Self::config_errors).
    pub fn load_config(&mut self, source: &str, text: Option<&str>) -> super::Effects {
        self.user_config = Some((source.to_owned(), text.map(str::to_owned)));
        let errors = self.apply_config(Owner::CONFIG, source, text.unwrap_or(""));
        let message = match (text, errors.first()) {
            (_, Some(first)) if errors.len() == 1 => format!("config: 1 entry skipped: {first}"),
            (_, Some(first)) => {
                format!("config: {} entries skipped; first: {first}", errors.len())
            }
            (Some(_), None) => format!("config: loaded {source}"),
            (None, None) => String::new(),
        };
        self.config_errors = errors;
        self.notify(message)
    }

    /// Applies the user's config again, as last loaded: entries that name a
    /// plugin's commands, modes or options resolve once it has registered
    /// them, and again after it reloads (its registrations are new). Says
    /// so only if what is skipped changed. Plugin hosts call it after a
    /// load, an unload or a reload.
    pub fn reapply_config(&mut self) -> super::Effects {
        let Some((source, text)) = self.user_config.clone() else {
            return super::Effects::default();
        };
        let errors = self.apply_config(Owner::CONFIG, &source, text.as_deref().unwrap_or(""));
        if errors == self.config_errors {
            return super::Effects::default();
        }
        let message = match errors.first() {
            Some(first) if errors.len() == 1 => format!("config: 1 entry skipped: {first}"),
            Some(first) => format!("config: {} entries skipped; first: {first}", errors.len()),
            None => format!("config: every entry of {source} applies"),
        };
        self.config_errors = errors;
        self.notify(message)
    }

    /// The entries the last [`load_config`](Self::load_config) skipped.
    pub fn config_errors(&self) -> &[ConfigError] {
        &self.config_errors
    }

    /// Checks and applies config `text` from `source` as `owner`'s layer
    /// ([`Owner::DEFAULTS`] or [`Owner::CONFIG`]), replacing that owner's
    /// previous bindings and values. Returns the entries it skipped.
    pub fn apply_config(&mut self, owner: Owner, source: &str, text: &str) -> Vec<ConfigError> {
        // A removed owner sets nothing, key layers included.
        if let Err(e) = self.owners.check(owner) {
            return vec![ConfigError {
                source: source.to_owned(),
                entry: String::new(),
                reason: e.to_string(),
            }];
        }
        let mut errors = Vec::new();
        let checked = self.check_config(source, text, &mut errors);
        // Replace the owner's previous values and layers as a whole (only
        // the values the config set: `:set` values stay unless this config
        // sets them too).
        if owner == Owner::CONFIG {
            self.options.unset_config_globals();
        }
        for (id, value) in checked.options {
            let set = if owner == Owner::DEFAULTS {
                self.options.set_default(id, value)
            } else {
                self.options.set_from_config(id, value)
            };
            if let Err(e) = set {
                errors.push(ConfigError {
                    source: source.to_owned(),
                    entry: String::new(),
                    reason: e.to_string(),
                });
            }
        }
        // Only the user grants plugins anything; a reload replaces the
        // grants as a whole.
        if owner == Owner::CONFIG {
            self.plugins.grants = checked.grants.unwrap_or_default();
            self.plugins.disabled = checked.disabled.unwrap_or_default();
            self.plugins.enabled = checked.enabled.unwrap_or_default();
            self.plugins.only = checked.only;
            self.plugins.secrets = checked.secrets.unwrap_or_default();
        } else if checked.secrets.is_some() {
            errors.push(ConfigError {
                source: source.to_owned(),
                entry: "secrets".into(),
                reason: "secrets belong in the user's config".into(),
            });
        } else if checked.grants.is_some()
            || checked.disabled.is_some()
            || checked.enabled.is_some()
            || checked.only.is_some()
        {
            errors.push(ConfigError {
                source: source.to_owned(),
                entry: "plugins".into(),
                reason: "plugin grants belong in the user's config".into(),
            });
        }
        self.set_config_key_layers(owner, checked.keys);
        self.theme.set_layer(owner == Owner::CONFIG, checked.theme);
        let layer = usize::from(owner == Owner::CONFIG);
        self.lsp_servers[layer] = checked.servers;
        self.lsp_languages[layer] = checked.languages;
        self.comment_tokens[layer] = checked.comment_tokens;
        self.refresh_scope_styles();
        self.refresh_options();
        errors
    }

    /// Replaces the default key layers without changing the shared theme or
    /// language settings.
    pub(super) fn apply_minimal_keys(&mut self) {
        let mut errors = Vec::new();
        let checked = self.check_config("minimal config", MINIMAL_CONFIG, &mut errors);
        assert!(errors.is_empty(), "minimal config: {errors:?}");
        self.set_config_key_layers(Owner::DEFAULTS, checked.keys);
    }

    /// Keys bound as they were stay as they are: the config is applied
    /// again at each plugin load, and a rebuilt mode drops the sequence
    /// pending in it.
    fn set_config_key_layers(&mut self, owner: Owner, keys: Vec<(ModeId, Vec<(KeySeq, Bind)>)>) {
        if self.keymap.binds_exactly(owner, &keys) {
            return;
        }
        self.keymap.remove_owner(owner);
        for (mode, binds) in keys {
            self.keymap.set_layer(owner, mode, binds);
        }
    }

    /// Sets plugin `owner`'s theme layer (`ed:theme`): `styles` by scope
    /// name, as the config's `[theme]` (an unknown `ui.*` name is refused,
    /// with nothing set). Empty clears it.
    pub fn set_plugin_theme(
        &mut self,
        owner: Owner,
        styles: BTreeMap<String, Style>,
    ) -> super::Effects {
        self.theme.set_plugin_layer(owner, styles, false);
        self.refresh_scope_styles();
        super::Effects {
            markers: true,
            syntax: true,
            ..super::Effects::default()
        }
    }

    /// Sets plugin `owner`'s base theme layer: as
    /// [`set_plugin_theme`](Self::set_plugin_theme), but over Flash's
    /// defaults and under the `theme` preset, so a look plugin's colors
    /// are the default ones and `:theme <preset>` (and the user's
    /// `[theme]`) still win. Empty clears it; an unload too.
    pub fn set_plugin_base_theme(
        &mut self,
        owner: Owner,
        styles: BTreeMap<String, Style>,
    ) -> super::Effects {
        self.theme.set_plugin_layer(owner, styles, true);
        self.refresh_scope_styles();
        super::Effects {
            markers: true,
            syntax: true,
            ..super::Effects::default()
        }
    }

    /// `scope` may be themed: a `ui.*` name the editor draws, or any
    /// other (a syntax scope).
    pub fn themable_scope(scope: &str) -> bool {
        !scope.starts_with("ui.") || UI_SCOPES.contains(&scope)
    }

    fn check_config(&self, source: &str, text: &str, errors: &mut Vec<ConfigError>) -> Checked {
        let mut checked = Checked {
            options: Vec::new(),
            keys: Vec::new(),
            theme: BTreeMap::new(),
            servers: BTreeMap::new(),
            languages: BTreeMap::new(),
            comment_tokens: BTreeMap::new(),
            grants: None,
            disabled: None,
            enabled: None,
            only: None,
            secrets: None,
        };
        let error = |entry: String, reason: String| ConfigError {
            source: source.to_owned(),
            entry,
            reason,
        };
        let table: toml::Table = match text.parse() {
            Ok(t) => t,
            Err(e) => {
                errors.push(error(String::new(), format!("not valid TOML: {e}")));
                return checked;
            }
        };
        for (section, value) in &table {
            match (section.as_str(), value) {
                ("options", toml::Value::Table(options)) => {
                    for (name, value) in options {
                        let entry = format!("options.{name}");
                        let Some(id) = self.options.id(name) else {
                            errors.push(error(entry, "unknown option".into()));
                            continue;
                        };
                        let string = matches!(
                            self.options.info(id).map(|i| i.kind),
                            Some(OptionKind::Str { .. })
                        );
                        let text = match value {
                            toml::Value::String(s) => s.clone(),
                            // A string option takes strings only.
                            other if string => {
                                errors.push(error(
                                    entry,
                                    format!("expected a string, got {}", other.type_str()),
                                ));
                                continue;
                            }
                            toml::Value::Integer(n) => n.to_string(),
                            toml::Value::Boolean(b) => b.to_string(),
                            other => {
                                errors
                                    .push(error(entry, format!("unexpected {}", other.type_str())));
                                continue;
                            }
                        };
                        match self.options.parse(id, &text) {
                            Ok(v) => checked.options.push((id, v)),
                            Err(e) => errors.push(error(entry, e.to_string())),
                        }
                    }
                }
                ("keys", toml::Value::Table(modes)) => {
                    for (mode_name, binds) in modes {
                        let Some(mode) = self.modes.id(mode_name) else {
                            errors.push(error(format!("keys.{mode_name}"), "unknown mode".into()));
                            continue;
                        };
                        let toml::Value::Table(binds) = binds else {
                            errors.push(error(
                                format!("keys.{mode_name}"),
                                "expected a table".into(),
                            ));
                            continue;
                        };
                        let mut layer = Vec::new();
                        for (keys, bind) in binds {
                            let entry = format!("keys.{mode_name}.{keys:?}");
                            let seq = match parse_sequence(keys) {
                                Ok(s) => s,
                                Err(e) => {
                                    errors.push(error(entry, e.to_string()));
                                    continue;
                                }
                            };
                            match self.check_bind(bind) {
                                Ok(b) => layer.push((seq, b)),
                                Err(reason) => errors.push(error(entry, reason)),
                            }
                        }
                        checked.keys.push((mode, layer));
                    }
                }
                // `[secrets] name = { env = "VAR" }` or `{ file = "~/path"
                // }`: where a value is, never the value.
                ("secrets", toml::Value::Table(secrets)) => {
                    let out = checked.secrets.get_or_insert_default();
                    for (name, value) in secrets {
                        let entry = format!("secrets.{name}");
                        if !super::valid_secret_name(name) {
                            errors.push(error(entry, "a secret's name is [a-z0-9-]+".into()));
                            continue;
                        }
                        let source = match value {
                            toml::Value::Table(t) if t.len() == 1 => {
                                match t.iter().next() {
                                    Some((k, toml::Value::String(v)))
                                        if k == "env" && !v.is_empty() =>
                                    {
                                        Some(super::SecretSource::Env(v.clone()))
                                    }
                                    Some((k, toml::Value::String(v)))
                                        if k == "file"
                                            && (v.starts_with("~/") || v.starts_with('/')) =>
                                    {
                                        Some(super::SecretSource::File(v.clone()))
                                    }
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                        match source {
                            Some(s) => {
                                out.insert(name.clone(), s);
                            }
                            None => errors.push(error(
                                entry,
                                "expected { env = \"VAR\" } or { file = \"~/path\" } (never the value itself)".into(),
                            )),
                        }
                    }
                }
                ("theme", toml::Value::Table(styles)) => {
                    for (scope, value) in styles {
                        let entry = format!("theme.{scope:?}");
                        // `ui.*` names are a fixed set (a typo would do
                        // nothing); other names are for syntax. The mode
                        // badge's `ui.statusline.<mode>` went with the
                        // badge.
                        if scope.starts_with("ui.") && !UI_SCOPES.contains(&scope.as_str()) {
                            errors.push(error(entry, "unknown ui scope".into()));
                            continue;
                        }
                        match Style::from_toml(value) {
                            Ok(style) => {
                                checked.theme.insert(scope.clone(), style);
                            }
                            Err(reason) => errors.push(error(entry, reason)),
                        }
                    }
                }
                ("language-server", toml::Value::Table(servers)) => {
                    for (name, value) in servers {
                        let entry = format!("language-server.{name}");
                        match check_server(name, value) {
                            Ok(server) => {
                                checked.servers.insert(name.clone(), server);
                            }
                            Err(reason) => errors.push(error(entry, reason)),
                        }
                    }
                }
                ("languages", toml::Value::Table(languages)) => {
                    for (name, value) in languages {
                        let entry = format!("languages.{name}");
                        let Some(table) = value.as_table().filter(|t| !t.is_empty()) else {
                            errors.push(error(
                                entry,
                                "expected language-servers = [\"name\", ...] or comment-token = \"token\"".into(),
                            ));
                            continue;
                        };
                        for (key, value) in table {
                            let entry = format!("{entry}.{key}");
                            match key.as_str() {
                                "language-servers" => {
                                    let servers = value.as_array().and_then(|a| {
                                        a.iter()
                                            .map(|v| v.as_str().map(str::to_owned))
                                            .collect::<Option<Vec<String>>>()
                                    });
                                    match servers {
                                        Some(servers) => {
                                            checked.languages.insert(name.clone(), servers);
                                        }
                                        None => errors.push(error(
                                            entry,
                                            "expected language-servers = [\"name\", ...]".into(),
                                        )),
                                    }
                                }
                                // Matched at a line's first non-blank, so
                                // blanks at its ends could never match: it
                                // would only ever be added; a line token
                                // holds no line break.
                                "comment-token" => match value.as_str() {
                                    Some(token)
                                        if !token.is_empty()
                                            && token.trim() == token
                                            && !token.chars().any(char::is_control) =>
                                    {
                                        checked.comment_tokens.insert(name.clone(), token.to_owned());
                                    }
                                    _ => errors.push(error(
                                        entry,
                                        "expected comment-token = \"token\" (not blank, no blanks at either end, no line breaks or control characters)".into(),
                                    )),
                                },
                                _ => errors.push(error(
                                    entry,
                                    "unknown key (expected language-servers or comment-token)".into(),
                                )),
                            }
                        }
                    }
                }
                ("plugins", toml::Value::Table(plugins)) => {
                    let grants = checked.grants.get_or_insert_default();
                    for (name, value) in plugins {
                        let entry = format!("plugins.{name}");
                        // `[plugins] disabled = [...]`, `enabled = [...]`
                        // (bundled plugins off by default) and `only = [...]`.
                        if matches!(name.as_str(), "disabled" | "enabled" | "only")
                            && !value.is_table()
                        {
                            match value.as_array().and_then(|a| {
                                a.iter()
                                    .map(|v| v.as_str().map(str::to_owned))
                                    .collect::<Option<Vec<_>>>()
                            }) {
                                Some(list) if name == "disabled" => checked.disabled = Some(list),
                                Some(list) if name == "only" => checked.only = Some(list),
                                Some(list) => checked.enabled = Some(list),
                                None if name == "disabled" => errors.push(error(
                                    entry,
                                    "expected disabled = [\"name\", ...] (bundled plugins to leave off)".into(),
                                )),
                                None if name == "only" => errors.push(error(
                                    entry,
                                    "expected only = [\"name\", ...] (the plugins to run, and no others)".into(),
                                )),
                                None => errors.push(error(
                                    entry,
                                    "expected enabled = [\"name\", ...] (bundled plugins off by default to turn on)".into(),
                                )),
                            }
                            continue;
                        }
                        let Some(table) = value.as_table() else {
                            errors.push(error(entry, "expected a table: [plugins.<name>] allow = [...]".into()));
                            continue;
                        };
                        if let Some(key) = table.keys().find(|k| *k != "path" && *k != "allow") {
                            errors.push(error(entry, format!("unknown key {key:?} (expected path and allow)")));
                            continue;
                        }
                        let path = match table.get("path") {
                            None => None,
                            Some(p) => match p.as_str().filter(|p| p.starts_with('/')) {
                                Some(p) => Some(p.to_owned()),
                                None => {
                                    errors.push(error(entry, "expected path = \"/absolute/path/to/plugin\"".into()));
                                    continue;
                                }
                            },
                        };
                        // A bundled plugin's grant names no file; any other
                        // names the file it is for.
                        if path.is_none() && !self.is_bundled(name) {
                            errors.push(error(
                                entry,
                                "expected path = \"/absolute/path/to/plugin.luau\" and allow = [\"save\", \"shell\"]: only a bundled plugin's grant may leave out path".into(),
                            ));
                            continue;
                        }
                        let Some(list) = table.get("allow").and_then(toml::Value::as_array) else {
                            errors.push(error(entry, "expected allow = [\"save\", \"shell\", ...]".into()));
                            continue;
                        };
                        let mut allow = Vec::with_capacity(list.len());
                        let mut bad = None;
                        for v in list {
                            match v.as_str().and_then(super::Capability::from_name) {
                                Some(c) => allow.push(c),
                                None => {
                                    bad = Some(v.as_str().map_or_else(|| format!("{:?}", v.type_str()), |s| format!("{s:?}")));
                                    break;
                                }
                            }
                        }
                        if let Some(bad) = bad {
                            errors.push(error(
                                entry,
                                format!("allow entry {bad}: expected save, shell, clipboard, plugins, fs.read:<dir>, fs.write:<dir>, fs.trash:<dir>, open:<dir> or run:<program>, where <dir> is ~, ~/x, ., ./x or an absolute path without .."),
                            ));
                            continue;
                        }
                        grants.insert(
                            name.clone(),
                            super::plugin_state::Grant { path, allow },
                        );
                    }
                }
                (name, _) => errors.push(error(
                    name.to_owned(),
                    "unknown section (expected [options], [keys.<mode>], [theme], [language-server.<name>], [languages.<name>], or [plugins.<name>])".into(),
                )),
            }
        }
        checked
    }

    /// `"command [argument]"` or `false`.
    fn check_bind(&self, value: &toml::Value) -> Result<Bind, String> {
        match value {
            toml::Value::Boolean(false) => Ok(Bind::Unbound),
            toml::Value::String(s) => {
                let (name, arg) = match s.trim().split_once(char::is_whitespace) {
                    Some((name, arg)) => (name, Some(arg.trim())),
                    None => (s.trim(), None),
                };
                let id = self
                    .commands
                    .base(name)
                    .ok_or_else(|| format!("unknown command {name:?}"))?;
                Ok(Bind::Command {
                    id,
                    arg: arg.filter(|a| !a.is_empty()).map(Arc::from),
                })
            }
            // `{ sticky = true }`: a sticky prefix.
            toml::Value::Table(t)
                if t.len() == 1 && t.get("sticky") == Some(&toml::Value::Boolean(true)) =>
            {
                Ok(Bind::Sticky)
            }
            other => Err(format!(
                "expected a command name, false, or {{ sticky = true }}, got {}",
                other.type_str()
            )),
        }
    }
}

/// `[language-server.<name>]`: `command` (required), `args`, `roots`
/// (lists of strings). Other keys are refused, so a typo is reported.
fn check_server(name: &str, value: &toml::Value) -> Result<crate::lsp::ServerConfig, String> {
    let table = value.as_table().ok_or("expected a table")?;
    let strings = |key: &str| -> Result<Vec<String>, String> {
        match table.get(key) {
            None => Ok(Vec::new()),
            Some(v) => v
                .as_array()
                .and_then(|a| {
                    a.iter()
                        .map(|v| v.as_str().map(str::to_owned))
                        .collect::<Option<Vec<String>>>()
                })
                .ok_or_else(|| format!("{key}: expected a list of strings")),
        }
    };
    if let Some(key) = table
        .keys()
        .find(|k| !matches!(k.as_str(), "command" | "args" | "roots"))
    {
        return Err(format!(
            "unknown key {key:?} (expected command, args, roots)"
        ));
    }
    let command = table
        .get("command")
        .and_then(toml::Value::as_str)
        .filter(|c| !c.is_empty())
        .ok_or("command: expected a non-empty string")?;
    Ok(crate::lsp::ServerConfig {
        name: name.to_owned(),
        command: command.to_owned(),
        args: strings("args")?,
        roots: strings("roots")?,
    })
}
