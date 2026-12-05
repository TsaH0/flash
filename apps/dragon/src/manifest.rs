//! `plugin.toml`, a package's manifest (Stage 13a-2, design §1):
//!
//! ```toml
//! name = "explorer"
//! api = 1
//! capabilities = ["fs.read:~", "open:~"]        # what it asks for
//! commands = [["explorer", "Toggle the explorer"]]
//! keys = [["normal", "space e", "explorer"]]
//! ```
//!
//! `capabilities` is what the package asks for, shown to the user; it
//! grants nothing (the config or a bundled default does). `commands` and
//! `keys` make it lazy: Dragon registers stubs and loads it on first use.
//! So does `events = ["pending"]` (Stage 13c): it loads on the first event
//! of that kind (which-key, which nothing else could load). And
//! `overrides = [["save", "what it does"]]` (Stage 13e): a stub overrides
//! the command, loads the plugin on its first run, then runs it again (the
//! plugin's own override by then).

use dragon_core::Capability;

/// A parsed manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub api: u32,
    pub capabilities: Vec<String>,
    /// `(name, doc)`.
    pub commands: Vec<(String, String)>,
    /// `(mode, keys, command)`.
    pub keys: Vec<(String, String, String)>,
    /// Event kinds whose first event loads it (only `pending`).
    pub events: Vec<String>,
    /// Commands of others it overrides, `(name, doc)`: their first run
    /// loads it.
    pub overrides: Vec<(String, String)>,
}

/// Entries in one list, at most (a manifest is a small file).
const MAX_ENTRIES: usize = 256;

/// Parses `text`; an error names the entry.
pub fn parse(text: &str) -> Result<Manifest, String> {
    let table: toml::Table = text.parse().map_err(|e| format!("plugin.toml: {e}"))?;
    if let Some(key) = table.keys().find(|k| {
        !matches!(
            k.as_str(),
            "name" | "api" | "capabilities" | "commands" | "keys" | "events" | "overrides"
        )
    }) {
        return Err(format!("plugin.toml: unknown key {key:?}"));
    }
    let name = table
        .get("name")
        .and_then(toml::Value::as_str)
        .filter(|n| {
            !n.is_empty()
                && n.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
        .ok_or("plugin.toml: expected name = \"letters, digits, - or _\"")?
        .to_owned();
    let api = table
        .get("api")
        .and_then(toml::Value::as_integer)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n >= 1)
        .ok_or("plugin.toml: expected api = 1")?;
    if api > dragon_plugin::API_VERSION {
        return Err(format!(
            "plugin.toml: written for plugin API {api}; this Dragon serves {}",
            dragon_plugin::API_VERSION
        ));
    }
    let list = |key: &str| -> Result<Vec<toml::Value>, String> {
        match table.get(key) {
            None => Ok(Vec::new()),
            Some(toml::Value::Array(a)) if a.len() <= MAX_ENTRIES => Ok(a.clone()),
            Some(_) => Err(format!(
                "plugin.toml: expected {key} = [...] of at most {MAX_ENTRIES} entries"
            )),
        }
    };
    let strings = |v: &toml::Value, n: usize, what: &str| -> Result<Vec<String>, String> {
        v.as_array()
            .filter(|a| a.len() == n)
            .and_then(|a| {
                a.iter()
                    .map(|s| s.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(|| format!("plugin.toml: {what}"))
    };
    let mut capabilities = Vec::new();
    for v in list("capabilities")? {
        let c = v
            .as_str()
            .filter(|c| Capability::from_name(c).is_some())
            .ok_or_else(|| {
                format!(
                    "plugin.toml: capability {}: not one Dragon knows",
                    v.as_str()
                        .map_or_else(|| v.type_str().to_owned(), |s| format!("{s:?}"))
                )
            })?;
        capabilities.push(c.to_owned());
    }
    let named = |key: &str| -> Result<Vec<(String, String)>, String> {
        let mut out = Vec::new();
        for v in list(key)? {
            let mut s = strings(
                &v,
                2,
                &format!("expected {key} = [[\"name\", \"what it does\"], ...]"),
            )?;
            let doc = s.pop().unwrap_or_default();
            let name = s.pop().unwrap_or_default();
            if name.is_empty() || name.chars().any(char::is_whitespace) {
                return Err(format!(
                    "plugin.toml: command {name:?}: a name without blanks"
                ));
            }
            out.push((name, doc));
        }
        Ok(out)
    };
    let commands = named("commands")?;
    let overrides = named("overrides")?;
    let mut keys = Vec::new();
    for v in list("keys")? {
        let s = strings(
            &v,
            3,
            "expected keys = [[\"mode\", \"keys\", \"command\"], ...]",
        )?;
        let (mode, seq, command) = (s[0].clone(), s[1].clone(), s[2].clone());
        let name = command.split_whitespace().next().unwrap_or("");
        if !commands.iter().any(|(c, _)| c == name) {
            return Err(format!(
                "plugin.toml: key {seq:?} runs {name:?}, which commands does not list"
            ));
        }
        keys.push((mode, seq, command));
    }
    let mut events = Vec::new();
    for v in list("events")? {
        match v.as_str() {
            Some("pending") => events.push("pending".to_owned()),
            _ => {
                return Err(format!(
                    "plugin.toml: event {v:?}: only \"pending\" loads a plugin"
                ));
            }
        }
    }
    Ok(Manifest {
        name,
        api,
        capabilities,
        commands,
        keys,
        events,
        overrides,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_parses() {
        let m = parse(
            "name = \"explorer\"\napi = 1\ncapabilities = [\"fs.read:~\"]\ncommands = [[\"explorer\", \"Toggle\"]]\nkeys = [[\"normal\", \"space e\", \"explorer\"]]\n",
        )
        .unwrap();
        assert_eq!(m.name, "explorer");
        assert!(m.events.is_empty());
        let w = parse("name = \"w\"\napi = 1\nevents = [\"pending\"]\n").unwrap();
        assert_eq!(w.events, ["pending"]);
        let f =
            parse("name = \"f\"\napi = 1\noverrides = [[\"save\", \"Format, save\"]]\n").unwrap();
        assert_eq!(f.overrides, [("save".into(), "Format, save".into())]);
        assert_eq!(m.commands, [("explorer".into(), "Toggle".into())]);
        assert_eq!(
            m.keys,
            [("normal".into(), "space e".into(), "explorer".into())]
        );
    }

    #[test]
    fn bad_manifests_say_what_is_wrong() {
        for (text, says) in [
            ("api = 1\n", "name"),
            ("name = \"a b\"\napi = 1\n", "name"),
            ("name = \"a\"\n", "api"),
            ("name = \"a\"\napi = 99\n", "API 99"),
            ("name = \"a\"\napi = 1\nwho = 1\n", "unknown key"),
            (
                "name = \"a\"\napi = 1\ncapabilities = [\"fs.read:x\"]\n",
                "capability",
            ),
            ("name = \"a\"\napi = 1\ncommands = [[\"a\"]]\n", "commands"),
            (
                "name = \"a\"\napi = 1\noverrides = [\"save\"]\n",
                "overrides",
            ),
            (
                "name = \"a\"\napi = 1\nevents = [\"visible\"]\n",
                "only \"pending\"",
            ),
            (
                "name = \"a\"\napi = 1\nkeys = [[\"normal\", \"Q\", \"b\"]]\n",
                "does not list",
            ),
        ] {
            let e = parse(text).unwrap_err();
            assert!(e.contains(says), "{text:?}: {e}");
        }
    }
}
