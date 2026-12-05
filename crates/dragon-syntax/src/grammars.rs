//! The statically linked grammars and their highlight queries.

use dragon_core::syntax::LanguageInfo;
use tree_sitter::Language;

/// One grammar: how the editor detects it, and what the worker parses and
/// queries with.
pub(crate) struct Grammar {
    pub(crate) name: &'static str,
    extensions: &'static [&'static str],
    first_lines: &'static [&'static str],
    pub(crate) language: fn() -> Language,
    /// Dragon's highlight query (`queries/<name>/highlights.scm`). Each is
    /// written for one precedence rule, the reference highlighter's: of
    /// the patterns capturing one node, the last wins (see
    /// [`crate::highlight::highlight`]). The grammar crates' own queries
    /// disagree on it, so none is used as shipped.
    pub(crate) highlights: &'static str,
    /// Helix 25.07.1's `textobjects.scm`, if the language has one (Stage
    /// 11b-2).
    pub(crate) textobjects: Option<&'static str>,
}

pub(crate) const GRAMMARS: [Grammar; 14] = [
    Grammar {
        name: "rust",
        extensions: &["rs"],
        first_lines: &[],
        language: || tree_sitter_rust::LANGUAGE.into(),
        highlights: include_str!("../queries/rust/highlights.scm"),
        textobjects: Some(include_str!("../queries/rust/textobjects.scm")),
    },
    Grammar {
        name: "toml",
        extensions: &["toml"],
        first_lines: &[],
        language: || tree_sitter_toml_ng::LANGUAGE.into(),
        highlights: include_str!("../queries/toml/highlights.scm"),
        textobjects: None,
    },
    Grammar {
        name: "json",
        // The grammar accepts comments, so JSON with comments too.
        extensions: &["json", "jsonc"],
        first_lines: &[],
        language: || tree_sitter_json::LANGUAGE.into(),
        highlights: include_str!("../queries/json/highlights.scm"),
        textobjects: None,
    },
    Grammar {
        name: "c",
        extensions: &["c", "h"],
        first_lines: &[],
        language: || tree_sitter_c::LANGUAGE.into(),
        highlights: include_str!("../queries/c/highlights.scm"),
        textobjects: Some(include_str!("../queries/c/textobjects.scm")),
    },
    // C++ has its own grammar, a superset of C's: the C query applies
    // first, the C++ additions after it (the last pattern wins).
    Grammar {
        name: "cpp",
        extensions: &[
            "cpp", "cc", "cxx", "hpp", "hh", "hxx", "C", "c++", "h++", "ipp", "tpp",
        ],
        first_lines: &[],
        language: || tree_sitter_cpp::LANGUAGE.into(),
        highlights: concat!(
            include_str!("../queries/c/highlights.scm"),
            include_str!("../queries/cpp/highlights.scm"),
        ),
        textobjects: Some(include_str!("../queries/c/textobjects.scm")),
    },
    Grammar {
        name: "python",
        extensions: &["py", "pyi", "pyw"],
        first_lines: &[
            "#!/usr/bin/env python",
            "#!/usr/bin/env -S python",
            "#!/usr/bin/python",
            "#!/usr/local/bin/python",
            "#!/bin/python",
        ],
        language: || tree_sitter_python::LANGUAGE.into(),
        highlights: include_str!("../queries/python/highlights.scm"),
        textobjects: Some(include_str!("../queries/python/textobjects.scm")),
    },
    // The JavaScript grammar parses JSX too.
    Grammar {
        name: "javascript",
        extensions: &["js", "mjs", "cjs", "jsx"],
        first_lines: &[
            "#!/usr/bin/env node",
            "#!/usr/bin/node",
            "#!/usr/local/bin/node",
        ],
        language: || tree_sitter_javascript::LANGUAGE.into(),
        highlights: concat!(
            include_str!("../queries/ecma/highlights.scm"),
            include_str!("../queries/javascript/highlights.scm"),
            include_str!("../queries/jsx/highlights.scm"),
        ),
        textobjects: None,
    },
    Grammar {
        name: "typescript",
        extensions: &["ts", "mts", "cts"],
        first_lines: &[],
        language: || tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        highlights: concat!(
            include_str!("../queries/ecma/highlights.scm"),
            include_str!("../queries/typescript/highlights.scm"),
        ),
        textobjects: None,
    },
    Grammar {
        name: "tsx",
        extensions: &["tsx"],
        first_lines: &[],
        language: || tree_sitter_typescript::LANGUAGE_TSX.into(),
        highlights: concat!(
            include_str!("../queries/ecma/highlights.scm"),
            include_str!("../queries/typescript/highlights.scm"),
            include_str!("../queries/jsx/highlights.scm"),
        ),
        textobjects: None,
    },
    Grammar {
        name: "go",
        extensions: &["go"],
        first_lines: &[],
        language: || tree_sitter_go::LANGUAGE.into(),
        highlights: include_str!("../queries/go/highlights.scm"),
        textobjects: None,
    },
    Grammar {
        name: "bash",
        extensions: &["sh", "bash", "zsh", "ksh", "bats", "ebuild", "eclass"],
        first_lines: &[
            "#!/bin/sh",
            "#!/bin/bash",
            "#!/usr/bin/env bash",
            "#!/usr/bin/env sh",
            "#!/usr/bin/bash",
            "#!/bin/zsh",
            "#!/usr/bin/env zsh",
        ],
        language: || tree_sitter_bash::LANGUAGE.into(),
        highlights: include_str!("../queries/bash/highlights.scm"),
        textobjects: None,
    },
    Grammar {
        name: "yaml",
        extensions: &["yaml", "yml"],
        first_lines: &[],
        language: || tree_sitter_yaml::LANGUAGE.into(),
        highlights: include_str!("../queries/yaml/highlights.scm"),
        textobjects: None,
    },
    // Dragon's own plugin language (`plugins/*.luau`, `init.luau`).
    Grammar {
        name: "luau",
        extensions: &["luau"],
        first_lines: &[],
        language: || tree_sitter_luau::LANGUAGE.into(),
        highlights: include_str!("../queries/luau/highlights.scm"),
        textobjects: None,
    },
    // Lua parses as Luau (a superset); Luau's type syntax never appears.
    Grammar {
        name: "lua",
        extensions: &["lua"],
        first_lines: &["#!/usr/bin/env lua", "#!/usr/bin/lua"],
        language: || tree_sitter_luau::LANGUAGE.into(),
        highlights: include_str!("../queries/luau/highlights.scm"),
        textobjects: None,
    },
];

pub(crate) fn grammar(name: &str) -> Option<&'static Grammar> {
    GRAMMARS.iter().find(|g| g.name == name)
}

/// The languages this crate parses, for [`dragon_core::Editor::register_language`].
pub fn languages() -> Vec<LanguageInfo> {
    GRAMMARS
        .iter()
        .map(|g| LanguageInfo {
            name: g.name.to_owned(),
            extensions: g.extensions.iter().map(|&e| e.to_owned()).collect(),
            first_lines: g.first_lines.iter().map(|&p| p.to_owned()).collect(),
        })
        .collect()
}
