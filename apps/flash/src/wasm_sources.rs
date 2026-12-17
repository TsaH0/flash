//! The bundled WASM plugins' sources, for `--export-plugins`: a standalone
//! cargo workspace in `~/.config/flash/wasm-src/` (every plugin crate, the
//! `flash-wasm-sdk` it builds against, the lock file, and `build.sh`).
//!
//! Exporting installs nothing: each built-in `.wasm` stays in use until the
//! user builds a plugin (`./build.sh statusline`), which puts it in
//! `~/.config/flash/wasm/` as an override of the built-in one. So editing
//! one plugin never freezes the others at an old version.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::wasm_plugins::wasm_dir;

/// One plugin crate: its name (the override's file stem), manifest, and
/// source, as in `wasm-plugins/<name>/`.
struct Crate {
    name: &'static str,
    manifest: &'static str,
    lib: &'static str,
    /// `lib.rs`'s modules, by file name.
    modules: &'static [(&'static str, &'static str)],
}

macro_rules! plugin {
    ($name:literal $(, $module:literal)*) => {
        Crate {
            name: $name,
            manifest: include_str!(concat!("../../../wasm-plugins/", $name, "/Cargo.toml")),
            lib: include_str!(concat!("../../../wasm-plugins/", $name, "/src/lib.rs")),
            modules: &[$((
                $module,
                include_str!(concat!("../../../wasm-plugins/", $name, "/src/", $module)),
            )),*],
        }
    };
}

const PLUGINS: &[Crate] = &[
    plugin!("helix-mode"),
    plugin!(
        "neovim-mode",
        "engine.rs",
        "ex.rs",
        "insert.rs",
        "motion.rs",
        "multi.rs",
        "normal.rs",
        "object.rs",
        "ops.rs",
        "pattern.rs",
        "text.rs",
        "visual.rs"
    ),
    plugin!("chord-mode"),
    plugin!("workbench"),
    plugin!("quickfix"),
    plugin!("pickers"),
    plugin!("statusline"),
    plugin!("cmdline"),
    plugin!("flash2-theme"),
    plugin!(
        "jupyter",
        "cells.rs",
        "edit.rs",
        "ipynb.rs",
        "output.rs",
        "run.rs",
        "state.rs",
        "view.rs"
    ),
    plugin!("colab"),
];

const SDK: &str = "flash-wasm-sdk";
const SDK_MANIFEST: &str = include_str!("../../../crates/flash-wasm-sdk/Cargo.toml");
const SDK_LIB: &str = include_str!("../../../crates/flash-wasm-sdk/src/lib.rs");
const WORKSPACE: &str = include_str!("../../../wasm-plugins/Cargo.toml");
const LOCK: &str = include_str!("../../../wasm-plugins/Cargo.lock");

/// A plugin's dependency on the SDK, in the repository and once exported.
const SDK_PATH_REPO: &str = r#"path = "../../crates/flash-wasm-sdk""#;
const SDK_PATH_EXPORTED: &str = r#"path = "../flash-wasm-sdk""#;

const BUILD_SH: &str = r#"#!/usr/bin/env bash
# Builds the named Flash WASM plugins and installs each in ../wasm/ (the
# override folder), where Flash loads it instead of its built-in copy.
#
#   ./build.sh statusline            build and install one plugin
#   ./build.sh statusline cmdline    several
#   ./build.sh --all                 every plugin here
#
# Then, in a running Flash: :wasm-reload <name> (or restart).
# Needs: rustup target add wasm32-unknown-unknown
set -euo pipefail
cd "$(dirname "$0")"

if [ $# -eq 0 ]; then
    sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'
    exit 2
fi
if [ "$1" = "--all" ]; then
    set --
    for manifest in */Cargo.toml; do
        name="${manifest%/Cargo.toml}"
        [ "$name" = "flash-wasm-sdk" ] || set -- "$@" "$name"
    done
fi

mkdir -p ../wasm
for name in "$@"; do
    if [ ! -f "$name/Cargo.toml" ] || [ "$name" = "flash-wasm-sdk" ]; then
        echo "build.sh: no plugin named '$name' here" >&2
        exit 2
    fi
    cargo build --target wasm32-unknown-unknown --release -p "$name"
    cp "target/wasm32-unknown-unknown/release/${name//-/_}.wasm" "../wasm/$name.wasm"
    echo "installed ../wasm/$name.wasm  (in Flash: :wasm-reload $name)"
done
"#;

const README: &str = r#"# Flash WASM plugin sources

The sources of Flash's built-in WebAssembly plugins, written here by
`flash --export-plugins`. Flash keeps running its built-in copies until
you build one of these.

## Change a plugin

1. Edit `<plugin>/src/lib.rs` (for example `statusline/src/lib.rs`).
2. Build and install it: `./build.sh statusline`. This writes
   `../wasm/statusline.wasm`, which Flash loads instead of its built-in
   statusline.
3. In a running Flash: `:wasm-reload statusline` (or restart).

No rebuild of Flash is needed. `rustup target add wasm32-unknown-unknown`
once, if the target is missing.

## Go back to the built-in plugin

Delete `../wasm/<plugin>.wasm`, then `:wasm-reload <plugin>`. An override
stays in use until it is deleted, also after Flash itself is updated.

## Notes

- `flash-wasm-sdk/` is the SDK these plugins build against; the API is in
  Flash's `docs/reference/wasm-plugins.md`.
- A new plugin: copy a plugin's folder, rename the crate, add it to
  `members` in `Cargo.toml`, and `./build.sh <name>`. Any `.wasm` in
  `../wasm/` that is not a built-in plugin's name loads at startup.
- A built-in `quickfix` may open the file named in a compiler error from a
  key press; a `quickfix.wasm` built here does not get that permission.
- `--export-plugins` keeps every folder and file already here, so your
  edits are never overwritten; delete one to export it again.
"#;

/// `~/.config/flash/wasm-src`, beside the override folder.
pub fn wasm_src_dir() -> Option<PathBuf> {
    Some(wasm_dir()?.parent()?.join("wasm-src"))
}

/// The SDK's manifest without Flash's workspace inheritance, so it builds
/// in the exported workspace.
fn sdk_manifest() -> String {
    SDK_MANIFEST
        .replace("[lints]\nworkspace = true\n\n", "")
        .lines()
        .map(|line| match line.trim() {
            "version.workspace = true" => {
                format!("version = \"{}\"", env!("CARGO_PKG_VERSION"))
            }
            "edition.workspace = true" => "edition = \"2024\"".to_owned(),
            "rust-version.workspace = true" => {
                format!("rust-version = \"{}\"", env!("CARGO_PKG_RUST_VERSION"))
            }
            "publish.workspace = true" => "publish = false".to_owned(),
            "license.workspace = true" => {
                format!("license = \"{}\"", env!("CARGO_PKG_LICENSE"))
            }
            "repository.workspace = true" => {
                format!("repository = \"{}\"", env!("CARGO_PKG_REPOSITORY"))
            }
            _ => line.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// The files of each unit (a crate's folder, or one top-level file), by
/// path inside `root`.
fn units() -> Vec<(String, Vec<(String, String)>)> {
    let mut units = vec![
        (
            "Cargo.toml".to_owned(),
            vec![("Cargo.toml".to_owned(), WORKSPACE.to_owned())],
        ),
        (
            "Cargo.lock".to_owned(),
            vec![("Cargo.lock".to_owned(), LOCK.to_owned())],
        ),
        (
            "build.sh".to_owned(),
            vec![("build.sh".to_owned(), BUILD_SH.to_owned())],
        ),
        (
            "README.md".to_owned(),
            vec![("README.md".to_owned(), README.to_owned())],
        ),
        (
            SDK.to_owned(),
            vec![
                (format!("{SDK}/Cargo.toml"), sdk_manifest()),
                (format!("{SDK}/src/lib.rs"), SDK_LIB.to_owned()),
            ],
        ),
    ];
    for p in PLUGINS {
        let mut files = vec![
            (
                format!("{}/Cargo.toml", p.name),
                p.manifest.replace(SDK_PATH_REPO, SDK_PATH_EXPORTED),
            ),
            (format!("{}/src/lib.rs", p.name), p.lib.to_owned()),
        ];
        for (file, text) in p.modules {
            files.push((format!("{}/src/{file}", p.name), (*text).to_owned()));
        }
        units.push((p.name.to_owned(), files));
    }
    units
}

/// Writes the plugin sources to `root`, skipping each crate folder or
/// top-level file already there: its name and whether it was written, in
/// order.
pub fn export(root: &Path) -> io::Result<Vec<(String, bool)>> {
    let mut done = Vec::new();
    for (unit, files) in units() {
        if root.join(&unit).exists() {
            done.push((unit, false));
            continue;
        }
        for (path, text) in files {
            let file = root.join(&path);
            if let Some(parent) = file.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&file, text)?;
            #[cfg(unix)]
            if path.ends_with(".sh") {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&file, fs::Permissions::from_mode(0o755))?;
            }
        }
        done.push((unit, true));
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_plugin_depends_on_the_sdk_by_the_rewritten_path() {
        for p in PLUGINS {
            assert!(p.manifest.contains(SDK_PATH_REPO), "{}", p.name);
            assert!(
                WORKSPACE.contains(&format!("\"{}\"", p.name)),
                "{} is a member",
                p.name
            );
        }
    }

    #[test]
    fn every_module_of_a_plugin_is_exported() {
        for p in PLUGINS {
            let named: Vec<String> = p
                .lib
                .lines()
                .filter_map(|l| Some(format!("{}.rs", l.strip_prefix("mod ")?.strip_suffix(';')?)))
                .collect();
            let files: Vec<&str> = p.modules.iter().map(|m| m.0).collect();
            assert_eq!(named, files, "{}", p.name);
        }
    }

    #[test]
    fn every_workspace_member_is_exported() {
        let members = WORKSPACE
            .split("members")
            .nth(1)
            .unwrap()
            .split(']')
            .next()
            .unwrap();
        let count = members.matches('"').count() / 2;
        assert_eq!(
            count,
            PLUGINS.len(),
            "a new plugin crate needs a `plugin!` entry"
        );
    }

    #[test]
    fn the_sdk_manifest_needs_no_workspace() {
        let m = sdk_manifest();
        assert!(!m.contains("workspace"), "{m}");
        assert!(m.contains("name = \"flash-wasm-sdk\""), "{m}");
    }
}
