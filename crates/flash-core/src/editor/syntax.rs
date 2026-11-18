//! Languages and parsing through the editor (PLAN Stage 9): registered
//! languages, detection when a document is created, the `syntax` option
//! and the `language` command.

use std::path::Path;

use super::{DocumentId, Editor, Effects, OptionId, OptionValue, Owner, ViewId};
use crate::syntax::{LanguageId, LanguageInfo};
use crate::text::Text;

/// Bytes of the first line read for detection.
const FIRST_LINE_BYTES: usize = 256;

/// A registered language.
#[derive(Debug, Clone)]
pub(crate) struct LanguageEntry {
    info: LanguageInfo,
    owner: Owner,
}

impl Editor {
    /// Registers a language for detection and parsing (`info.name` is the
    /// parser's name in the syntax worker). A name registered again
    /// replaces the entry and keeps its ID. Documents opened afterwards
    /// are detected against it; open ones are detected again.
    pub fn register_language(&mut self, info: LanguageInfo, owner: Owner) -> LanguageId {
        let entry = LanguageEntry { info, owner };
        let id = match self.language_id(&entry.info.name) {
            Some(id) => {
                self.languages[id.0 as usize] = Some(entry);
                id
            }
            None => {
                self.languages.push(Some(entry));
                LanguageId((self.languages.len() - 1) as u32)
            }
        };
        self.apply_languages();
        id
    }

    /// The language registered as `name`.
    pub fn language_id(&self, name: &str) -> Option<LanguageId> {
        self.languages
            .iter()
            .position(|e| e.as_ref().is_some_and(|e| e.info.name == name))
            .map(|i| LanguageId(i as u32))
    }

    pub fn language_info(&self, id: LanguageId) -> Option<&LanguageInfo> {
        self.languages.get(id.0 as usize)?.as_ref().map(|e| &e.info)
    }

    /// The language a document at `path` starting with `text` is in: the
    /// first registered language with the path's extension (any case),
    /// else the first whose first-line prefix the text starts with.
    pub fn detect_language(&self, path: Option<&Path>, text: &Text) -> Option<LanguageId> {
        let live = || {
            self.languages
                .iter()
                .enumerate()
                .filter_map(|(i, e)| Some((LanguageId(i as u32), &e.as_ref()?.info)))
        };
        let extension = path
            .and_then(Path::extension)
            .and_then(|e| e.to_str())
            .unwrap_or("");
        if !extension.is_empty() {
            let by_extension = live().find(|(_, info)| {
                info.extensions
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(extension))
            });
            if let Some((id, _)) = by_extension {
                return Some(id);
            }
        }
        let end = text
            .line_range(0)
            .map_or(0, |r| r.end)
            .min(FIRST_LINE_BYTES);
        let mut end = end;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let first = text
            .slice(0..end)
            .map(|s| s.to_string())
            .unwrap_or_default();
        live()
            .find(|(_, info)| {
                info.first_lines
                    .iter()
                    .any(|p| first.starts_with(p.as_str()))
            })
            .map(|(id, _)| id)
    }

    /// The name of `doc`'s language, if it is parsed.
    pub fn language_name(&self, doc: DocumentId) -> Option<&str> {
        let id = self.documents.get(doc)?.language()?;
        self.language_info(id).map(|i| i.name.as_str())
    }

    /// Sets `doc`'s language by name, or no language (`None`), instead of
    /// the detected one. An unknown name is an error and changes nothing.
    pub fn set_language(&mut self, doc: DocumentId, name: Option<&str>) -> Result<(), String> {
        if !self.documents.contains_key(doc) {
            return Err("no such document".to_owned());
        }
        let id = match name {
            None => None,
            Some(n) => Some(
                self.language_id(n)
                    .ok_or_else(|| format!("unknown language {n:?}"))?,
            ),
        };
        self.chosen_language.insert(doc, id);
        self.apply_language(doc);
        Ok(())
    }

    /// Whether `doc` is parsed at all (the `syntax` option).
    fn syntax_enabled(&self, doc: DocumentId) -> bool {
        self.options.get(OptionId::SYNTAX, None, Some(doc)) != Some(OptionValue::Bool(false))
    }

    /// Gives `doc` the language it should have: none with `syntax` off,
    /// else the one chosen with [`Editor::set_language`], else detected.
    pub(crate) fn apply_language(&mut self, doc: DocumentId) {
        let Some(document) = self.documents.get(doc) else {
            return;
        };
        let wanted = if !self.syntax_enabled(doc) {
            None
        } else {
            match self.chosen_language.get(doc) {
                Some(&chosen) => chosen,
                None => self.detect_language(document.path(), document.text()),
            }
        };
        if let Some(document) = self.documents.get_mut(doc) {
            document.set_syntax(wanted);
        }
    }

    /// [`Editor::apply_language`] for every document.
    pub(crate) fn apply_languages(&mut self) {
        let docs: Vec<DocumentId> = self.documents.keys().collect();
        for doc in docs {
            self.apply_language(doc);
        }
    }

    /// Removes the languages `owner` registered; documents in them are no
    /// longer parsed. Part of [`Editor::remove_owner`].
    pub(crate) fn remove_languages_of(&mut self, owner: Owner) {
        let mut removed = false;
        for e in &mut self.languages {
            if e.as_ref().is_some_and(|e| e.owner == owner) {
                *e = None;
                removed = true;
            }
        }
        if removed {
            let gone: Vec<DocumentId> = self
                .chosen_language
                .iter()
                .filter(|&(_, l)| l.is_some_and(|l| self.language_info(l).is_none()))
                .map(|(d, _)| d)
                .collect();
            for d in gone {
                self.chosen_language.remove(d);
            }
            self.apply_languages();
        }
    }

    /// `language [name|none]`: shows `view`'s document's language, or sets
    /// it (`none`: not parsed).
    pub(crate) fn language_command(&mut self, view: ViewId, arg: Option<&str>) -> Effects {
        let Ok(doc) = self.view_doc_id(view) else {
            return Effects::default();
        };
        match arg.map(str::trim).filter(|a| !a.is_empty()) {
            None => {
                let name = self.language_name(doc).unwrap_or("none").to_owned();
                self.notify(format_args!("language: {name}"))
            }
            Some(name) => {
                let name = (name != "none").then_some(name);
                match self.set_language(doc, name) {
                    Ok(()) => {
                        let shown = self.language_name(doc).unwrap_or("none").to_owned();
                        let mut fx = self.notify(format_args!("language: {shown}"));
                        fx.syntax = true;
                        fx
                    }
                    Err(e) => self.notify(e),
                }
            }
        }
    }
}
