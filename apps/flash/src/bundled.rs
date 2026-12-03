//! Bundled plugins (Stage 13a-2, design §1): packages compiled into the
//! binary from `plugins/<name>/`, loaded lazily through their manifests'
//! commands and keys, each with the default grants the owner chose (only
//! these get defaults; a user file of the same name gets none).

use flash_core::{Capability, Editor};
use flash_plugin::PackageFiles;

use crate::manifest::{self, Manifest};

/// One compiled-in package.
#[derive(Debug)]
pub struct Bundled {
    pub name: &'static str,
    /// Its files, `plugin.toml` among them, by path inside the package.
    pub files: &'static [(&'static str, &'static str)],
    /// Its default grants (design §2; the owner's list).
    pub defaults: &'static [&'static str],
}

/// The manifest's name inside a package.
pub const MANIFEST: &str = "plugin.toml";

impl Bundled {
    /// Its modules (every file but the manifest).
    pub fn package(&self) -> PackageFiles {
        self.files
            .iter()
            .filter(|(path, _)| *path != MANIFEST)
            .map(|&(path, source)| (path.to_owned(), source.to_owned()))
            .collect()
    }

    /// Its parsed manifest; its name must be the package's.
    pub fn manifest(&self) -> Result<Manifest, String> {
        let text = self
            .files
            .iter()
            .find(|(path, _)| *path == MANIFEST)
            .map(|(_, text)| *text)
            .ok_or_else(|| format!("bundled {}: no {MANIFEST}", self.name))?;
        let m = manifest::parse(text)?;
        if m.name != self.name {
            return Err(format!(
                "bundled {}: {MANIFEST} names {:?}",
                self.name, m.name
            ));
        }
        Ok(m)
    }

    fn default_grants(&self) -> Vec<Capability> {
        self.defaults
            .iter()
            .filter_map(|c| Capability::from_name(c))
            .collect()
    }
}

/// The packages shipped, from `plugins/<name>/`.
const SHIPPED: &[Bundled] = &[
    Bundled {
        name: "explorer",
        files: &[
            (
                MANIFEST,
                include_str!("../../../plugins/explorer/plugin.toml"),
            ),
            (
                "init.luau",
                include_str!("../../../plugins/explorer/init.luau"),
            ),
            (
                "list.luau",
                include_str!("../../../plugins/explorer/list.luau"),
            ),
            (
                "view.luau",
                include_str!("../../../plugins/explorer/view.luau"),
            ),
        ],
        // The owner's defaults (design §2).
        defaults: &["fs.read:~", "fs.write:~", "fs.trash:~", "open:~"],
    },
    Bundled {
        name: "git",
        files: &[
            (MANIFEST, include_str!("../../../plugins/git/plugin.toml")),
            ("init.luau", include_str!("../../../plugins/git/init.luau")),
            (
                "model.luau",
                include_str!("../../../plugins/git/model.luau"),
            ),
        ],
        // The owner's defaults (design §2).
        defaults: &["run:git", "fs.read:.", "open:."],
    },
    Bundled {
        name: "cp",
        files: &[
            (MANIFEST, include_str!("../../../plugins/cp/plugin.toml")),
            ("init.luau", include_str!("../../../plugins/cp/init.luau")),
            ("judge.luau", include_str!("../../../plugins/cp/judge.luau")),
        ],
        // None: the owner gave defaults to the explorer and git only.
        defaults: &[],
    },
    Bundled {
        name: "plugin-panel",
        files: &[
            (
                MANIFEST,
                include_str!("../../../plugins/plugin-panel/plugin.toml"),
            ),
            (
                "init.luau",
                include_str!("../../../plugins/plugin-panel/init.luau"),
            ),
        ],
        // Its keys reload and unload plugins (design §13).
        defaults: &["plugins"],
    },
    Bundled {
        name: "which-key",
        files: &[
            (
                MANIFEST,
                include_str!("../../../plugins/which-key/plugin.toml"),
            ),
            (
                "init.luau",
                include_str!("../../../plugins/which-key/init.luau"),
            ),
        ],
        // None: it only reads the pending keys and draws a dock.
        defaults: &[],
    },
    Bundled {
        name: "agent",
        files: &[
            (MANIFEST, include_str!("../../../plugins/agent/plugin.toml")),
            (
                "init.luau",
                include_str!("../../../plugins/agent/init.luau"),
            ),
            (
                "protocol.luau",
                include_str!("../../../plugins/agent/protocol.luau"),
            ),
        ],
        // None (the owner's rule): it runs the agent's program, granted by
        // the user ([plugins.agent] allow = ["run:claude"]).
        defaults: &[],
    },
    Bundled {
        name: "agent-files",
        files: &[
            (
                MANIFEST,
                include_str!("../../../plugins/agent-files/plugin.toml"),
            ),
            (
                "init.luau",
                include_str!("../../../plugins/agent-files/init.luau"),
            ),
            (
                "diff.luau",
                include_str!("../../../plugins/agent-files/diff.luau"),
            ),
        ],
        // None (the owner's rule); see its manifest for what it uses.
        defaults: &[],
    },
    Bundled {
        name: "notes",
        files: &[
            (MANIFEST, include_str!("../../../plugins/notes/plugin.toml")),
            (
                "init.luau",
                include_str!("../../../plugins/notes/init.luau"),
            ),
            ("md.luau", include_str!("../../../plugins/notes/md.luau")),
        ],
        // None (the owner's rule): it reads and writes the vault.
        defaults: &[],
    },
    Bundled {
        name: "mail",
        files: &[
            (MANIFEST, include_str!("../../../plugins/mail/plugin.toml")),
            ("init.luau", include_str!("../../../plugins/mail/init.luau")),
            (
                "message.luau",
                include_str!("../../../plugins/mail/message.luau"),
            ),
            (
                "notmuch.luau",
                include_str!("../../../plugins/mail/notmuch.luau"),
            ),
        ],
        // None (the owner's rule): it runs notmuch and the send program.
        defaults: &[],
    },
    Bundled {
        name: "todo",
        files: &[
            (MANIFEST, include_str!("../../../plugins/todo/plugin.toml")),
            ("init.luau", include_str!("../../../plugins/todo/init.luau")),
            ("scan.luau", include_str!("../../../plugins/todo/scan.luau")),
        ],
        // None: it reads buffers and marks them.
        defaults: &[],
    },
];

/// Test packages, in test builds only.
#[cfg(test)]
const TEST: &[Bundled] = &[
    Bundled {
        name: "hello",
        files: &[
            (
                MANIFEST,
                "name = \"hello\"\napi = 1\ncommands = [[\"hello\", \"Say hi\"]]\nkeys = [[\"normal\", \"F9\", \"hello\"]]\n",
            ),
            (
                "init.luau",
                "local ed = ...\nlocal say = require(\"./say\")\ned:command(\"hello\", \"Say hi\", function(ed, arg) ed:notify(say(arg)) end)\n",
            ),
            (
                "say.luau",
                "return function(arg) return arg and (\"hi \" .. arg) or \"hi\" end\n",
            ),
        ],
        defaults: &["open:~"],
    },
    Bundled {
        name: "broken",
        files: &[
            (
                MANIFEST,
                "name = \"broken\"\napi = 1\ncommands = [[\"broken\", \"Fails to load\"]]\n",
            ),
            ("init.luau", "error(\"it broke\")\n"),
        ],
        defaults: &[],
    },
];

#[cfg(not(test))]
const TEST: &[Bundled] = &[];

/// Every bundled package.
pub fn all() -> impl Iterator<Item = &'static Bundled> {
    SHIPPED.iter().chain(TEST)
}

/// The bundled package `name`.
pub fn find(name: &str) -> Option<&'static Bundled> {
    all().find(|b| b.name == name)
}

/// Tells the editor which plugins are compiled in, with their default
/// grants: before the config loads, so a config entry for one needs no
/// `path`.
pub fn register(editor: &mut Editor) {
    for b in all() {
        editor.set_bundled_defaults(b.name, b.default_grants());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_manifest_parses_and_every_default_is_a_capability() {
        for b in all() {
            b.manifest().unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(b.default_grants().len(), b.defaults.len(), "{}", b.name);
            assert!(b.package().contains_key("init.luau"), "{}", b.name);
        }
    }
}
