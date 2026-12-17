//! Bundled plugins: packages compiled into the binary from
//! `plugins/<name>/`, loaded lazily through their manifests' commands and
//! keys, each with its own default grants (only these get defaults; a user
//! file of the same name gets none).

use flash_core::{Capability, Editor};
use flash_plugin::PackageFiles;

use crate::manifest::{self, Manifest};

/// One compiled-in package.
#[derive(Debug)]
pub struct Bundled {
    pub name: &'static str,
    /// Its files, `plugin.toml` among them, by path inside the package.
    pub files: &'static [(&'static str, &'static str)],
    /// Its default grants.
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

/// Writes each shipped plugin's files to `root/<name>/`, skipping a plugin
/// whose directory exists: its name and whether it was written, in order.
pub fn export(root: &std::path::Path) -> std::io::Result<Vec<(String, bool)>> {
    let mut done = Vec::new();
    for b in SHIPPED {
        let dir = root.join(b.name);
        if dir.exists() {
            done.push((b.name.to_owned(), false));
            continue;
        }
        for (path, text) in b.files {
            let file = dir.join(path);
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(file, text)?;
        }
        done.push((b.name.to_owned(), true));
    }
    Ok(done)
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
        // Its default grants.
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
        // Its default grants.
        defaults: &["run:git", "fs.read:.", "open:."],
    },
    Bundled {
        name: "cp",
        files: &[
            (MANIFEST, include_str!("../../../plugins/cp/plugin.toml")),
            ("init.luau", include_str!("../../../plugins/cp/init.luau")),
            (
                "config.luau",
                include_str!("../../../plugins/cp/config.luau"),
            ),
            (
                "storage.luau",
                include_str!("../../../plugins/cp/storage.luau"),
            ),
            (
                "runner.luau",
                include_str!("../../../plugins/cp/runner.luau"),
            ),
            (
                "receiver.luau",
                include_str!("../../../plugins/cp/receiver.luau"),
            ),
            (
                "bridge.luau",
                include_str!("../../../plugins/cp/bridge.luau"),
            ),
            ("ui.luau", include_str!("../../../plugins/cp/ui.luau")),
            ("util.luau", include_str!("../../../plugins/cp/util.luau")),
        ],
        // None: only the explorer and git have defaults.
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
        // Its keys reload and unload plugins.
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
        // None: it runs the agent's program, granted by the user
        // ([plugins.agent] allow = ["run:claude"]).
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
        // None; see its manifest for what it uses.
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
        // None: it reads and writes the vault.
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
        // None: it runs notmuch and the send program.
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
    Bundled {
        name: "terminal",
        files: &[
            (
                MANIFEST,
                include_str!("../../../plugins/terminal/plugin.toml"),
            ),
            (
                "init.luau",
                include_str!("../../../plugins/terminal/init.luau"),
            ),
        ],
        // The shells it may start as `$SHELL`, and lazygit, in the start
        // directory.
        defaults: &[
            "run:sh",
            "run:bash",
            "run:zsh",
            "run:fish",
            "run:lazygit",
            "fs.read:.",
        ],
    },
    Bundled {
        name: "format",
        files: &[
            (
                MANIFEST,
                include_str!("../../../plugins/format/plugin.toml"),
            ),
            (
                "init.luau",
                include_str!("../../../plugins/format/init.luau"),
            ),
            (
                "formatters.luau",
                include_str!("../../../plugins/format/formatters.luau"),
            ),
        ],
        // The formatters, on the files in the start directory.
        defaults: &[
            "run:stylua",
            "run:ruff",
            "run:rustfmt",
            "run:goimports",
            "run:gofmt",
            "run:clang-format",
            "run:zig",
            "run:shfmt",
            "run:fish_indent",
            "run:biome",
            "run:prettierd",
            "run:prettier",
            "run:taplo",
            "fs.read:.",
            // Format on save runs the save itself.
            "save",
        ],
    },
    Bundled {
        name: "trouble",
        files: &[
            (
                MANIFEST,
                include_str!("../../../plugins/trouble/plugin.toml"),
            ),
            (
                "init.luau",
                include_str!("../../../plugins/trouble/init.luau"),
            ),
            // todo's own scanner, shared.
            ("scan.luau", include_str!("../../../plugins/todo/scan.luau")),
        ],
        // None: it reads diagnostics, symbols and buffers.
        defaults: &[],
    },
    Bundled {
        name: "rainbow",
        files: &[
            (
                MANIFEST,
                include_str!("../../../plugins/rainbow/plugin.toml"),
            ),
            (
                "init.luau",
                include_str!("../../../plugins/rainbow/init.luau"),
            ),
        ],
        // None: it reads the lines on screen and marks them.
        defaults: &[],
    },
    Bundled {
        name: "multibuffer",
        files: &[
            (
                MANIFEST,
                include_str!("../../../plugins/multibuffer/plugin.toml"),
            ),
            (
                "init.luau",
                include_str!("../../../plugins/multibuffer/init.luau"),
            ),
        ],
        // None: open buffers need no grant. Searching and opening other
        // files does, and is the user's to allow.
        defaults: &[],
    },
    Bundled {
        name: "flash-session",
        files: &[
            (
                MANIFEST,
                include_str!("../../../plugins/flash-session/plugin.toml"),
            ),
            (
                "init.luau",
                include_str!("../../../plugins/flash-session/init.luau"),
            ),
        ],
        // A session's files may be anywhere under the home directory. The
        // sessions themselves are in the plugin's own data directory.
        defaults: &["open:~"],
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
#[cfg(not(test))]
pub fn all() -> impl Iterator<Item = &'static Bundled> {
    SHIPPED.iter().chain(TEST)
}

/// Every bundled package, and the ones this test thread added.
#[cfg(test)]
pub fn all() -> impl Iterator<Item = &'static Bundled> {
    let extra: Vec<&'static Bundled> = EXTRA.with(|e| e.borrow().clone());
    SHIPPED.iter().chain(TEST).chain(extra)
}

#[cfg(test)]
thread_local! {
    static EXTRA: std::cell::RefCell<Vec<&'static Bundled>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Adds a package for this test thread only (one that would disturb
/// other tests, such as one overriding `save`).
#[cfg(test)]
pub fn add_test_package(b: &'static Bundled) {
    EXTRA.with(|e| e.borrow_mut().push(b));
}

/// Shipped plugins left off unless the config turns them on with
/// `[plugins] enabled = [...]`: they reach outside the editor (an agent's
/// program, mail) and do nothing without grants anyway.
pub const OFF_BY_DEFAULT: &[&str] = &["agent", "mail"];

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
        if OFF_BY_DEFAULT.contains(&b.name) {
            editor.set_bundled_off_by_default(b.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exported, each shipped plugin reads back as the package compiled in;
    /// a copy already there is kept as it is.
    #[test]
    fn exported_plugins_read_back_as_compiled_and_copies_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("plugins");
        std::fs::create_dir_all(root.join("git")).unwrap();
        std::fs::write(root.join("git/init.luau"), "-- mine\n").unwrap();
        let done = export(&root).unwrap();
        assert_eq!(done.len(), SHIPPED.len());
        for (name, wrote) in &done {
            assert_eq!(*wrote, name != "git", "{name}");
        }
        assert_eq!(
            std::fs::read_to_string(root.join("git/init.luau")).unwrap(),
            "-- mine\n"
        );
        for b in SHIPPED.iter().filter(|b| b.name != "git") {
            let pkg = std::fs::canonicalize(root.join(b.name)).unwrap();
            let (manifest, files) =
                crate::plugins::read_package(&pkg).unwrap_or_else(|e| panic!("{}: {e}", b.name));
            assert_eq!(manifest, b.manifest().unwrap(), "{}", b.name);
            assert_eq!(files, b.package(), "{}", b.name);
        }
    }

    #[test]
    fn every_plugin_off_by_default_is_shipped() {
        for name in OFF_BY_DEFAULT {
            assert!(SHIPPED.iter().any(|b| b.name == *name), "{name}");
        }
    }

    #[test]
    fn every_bundled_manifest_parses_and_every_default_is_a_capability() {
        for b in all() {
            b.manifest().unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(b.default_grants().len(), b.defaults.len(), "{}", b.name);
            assert!(b.package().contains_key("init.luau"), "{}", b.name);
        }
    }
}
