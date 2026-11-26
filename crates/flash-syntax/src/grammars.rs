//! The statically linked grammars and their highlight queries.

use flash_core::syntax::LanguageInfo;
use tree_sitter::Language;

/// One grammar: how the editor detects it, and what the worker parses and
/// queries with.
pub(crate) struct Grammar {
    pub(crate) name: &'static str,
    extensions: &'static [&'static str],
    first_lines: &'static [&'static str],
    pub(crate) language: fn() -> Language,
    pub(crate) highlights: &'static str,
    /// Helix 25.07.1's `textobjects.scm`, if the language has one (Stage
    /// 11b-2).
    pub(crate) textobjects: Option<&'static str>,
}

pub(crate) const GRAMMARS: [Grammar; 6] = [
    Grammar {
        name: "rust",
        extensions: &["rs"],
        first_lines: &[],
        language: || tree_sitter_rust::LANGUAGE.into(),
        highlights: tree_sitter_rust::HIGHLIGHTS_QUERY,
        textobjects: Some(include_str!("../queries/rust/textobjects.scm")),
    },
    Grammar {
        name: "toml",
        extensions: &["toml"],
        first_lines: &[],
        language: || tree_sitter_toml_ng::LANGUAGE.into(),
        highlights: tree_sitter_toml_ng::HIGHLIGHTS_QUERY,
        textobjects: None,
    },
    Grammar {
        name: "json",
        extensions: &["json"],
        first_lines: &[],
        language: || tree_sitter_json::LANGUAGE.into(),
        highlights: tree_sitter_json::HIGHLIGHTS_QUERY,
        textobjects: None,
    },
    Grammar {
        name: "c",
        extensions: &["c", "h"],
        first_lines: &[],
        language: || tree_sitter_c::LANGUAGE.into(),
        highlights: tree_sitter_c::HIGHLIGHT_QUERY,
        textobjects: Some(include_str!("../queries/c/textobjects.scm")),
    },
    // Recognize C++ independently (also for language settings and LSP).
    // Until a C++ grammar ships, use the same parser as a manual :language c.
    Grammar {
        name: "cpp",
        extensions: &["cpp", "cc", "cxx", "hpp", "hh", "hxx", "C", "c++", "h++"],
        first_lines: &[],
        language: || tree_sitter_c::LANGUAGE.into(),
        highlights: tree_sitter_c::HIGHLIGHT_QUERY,
        textobjects: Some(include_str!("../queries/c/textobjects.scm")),
    },
    Grammar {
        name: "python",
        extensions: &["py", "pyi"],
        first_lines: &["#!/usr/bin/env python", "#!/usr/bin/python"],
        language: || tree_sitter_python::LANGUAGE.into(),
        highlights: tree_sitter_python::HIGHLIGHTS_QUERY,
        textobjects: Some(include_str!("../queries/python/textobjects.scm")),
    },
];

pub(crate) fn grammar(name: &str) -> Option<&'static Grammar> {
    GRAMMARS.iter().find(|g| g.name == name)
}

/// The languages this crate parses, for [`flash_core::Editor::register_language`].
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
