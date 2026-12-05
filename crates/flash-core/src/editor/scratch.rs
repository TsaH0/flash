//! Scratch buffers (Stage 13a-1): pathless documents a plugin owns,
//! named where a path would show, optionally read-only to the user, and
//! closed with their owner.

use super::{DocumentId, Editor, EditorError, EditorEvent, Effects, Owner};
use crate::text::Text;

/// What [`Editor::open_scratch`] makes.
#[derive(Debug, Clone)]
pub struct ScratchSpec {
    /// Shown where a path would be (`yazi:///home/x`).
    pub name: String,
    pub text: Text,
    /// A registered language's name, for highlighting.
    pub language: Option<String>,
    /// The user's edits are refused; its owner still replaces the text.
    pub read_only: bool,
    /// Listed in the buffer picker.
    pub listed: bool,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ScratchEntry {
    pub(super) owner: Owner,
    pub(super) listed: bool,
}

impl Editor {
    /// Opens a scratch buffer owned by `owner`, with no view.
    pub fn open_scratch(
        &mut self,
        owner: Owner,
        spec: ScratchSpec,
    ) -> Result<DocumentId, EditorError> {
        let doc = self.open(spec.text, None);
        if let Some(d) = self.documents.get_mut(doc) {
            d.set_name(Some(spec.name));
            d.set_read_only(spec.read_only);
        }
        self.scratch.insert(
            doc,
            ScratchEntry {
                owner,
                listed: spec.listed,
            },
        );
        if let Some(language) = spec.language
            && self.set_language(doc, Some(&language)).is_err()
        {
            // An unknown language leaves the buffer plain.
        }
        Ok(doc)
    }

    /// Replaces scratch buffer `doc`'s text as `owner`, as one change
    /// outside the undo history, read-only or not. Only its owner may.
    pub fn replace_scratch_text(
        &mut self,
        owner: Owner,
        doc: DocumentId,
        text: &str,
    ) -> Result<Effects, EditorError> {
        if self.scratch.get(doc).is_none_or(|e| e.owner != owner) {
            return Err(EditorError::NoSuchDocument(doc));
        }
        let d = self
            .documents
            .get_mut(doc)
            .ok_or(EditorError::NoSuchDocument(doc))?;
        let from = d.revision();
        let to = d.reset_untracked(text);
        self.emit(EditorEvent::DocumentChanged { doc, from, to });
        Ok(Effects {
            text: true,
            selection: true,
            scroll: true,
            ..Effects::default()
        })
    }

    /// Appends `piece` to `owner`'s scratch buffer `doc` (Stage 14a; an
    /// output buffer, as Emacs's comint): O(piece) for a read-only buffer,
    /// whose selections stay where they were; a writable one is rewritten
    /// whole. The history starts over either way, as `set_text`'s does.
    pub fn append_scratch_text(
        &mut self,
        owner: Owner,
        doc: DocumentId,
        piece: &str,
    ) -> Result<Effects, EditorError> {
        if self.scratch.get(doc).is_none_or(|e| e.owner != owner) {
            return Err(EditorError::NoSuchDocument(doc));
        }
        let d = self
            .documents
            .get_mut(doc)
            .ok_or(EditorError::NoSuchDocument(doc))?;
        let from = d.revision();
        let to = if d.is_read_only() {
            d.append_untracked(piece)
        } else {
            let whole = format!("{}{piece}", d.text());
            d.reset_untracked(&whole)
        };
        if from != to {
            self.emit(EditorEvent::DocumentChanged { doc, from, to });
        }
        Ok(Effects {
            text: true,
            scroll: true,
            ..Effects::default()
        })
    }

    /// Whether `doc` is a scratch buffer the buffer picker leaves out.
    pub(super) fn scratch_unlisted(&self, doc: DocumentId) -> bool {
        self.scratch.get(doc).is_some_and(|e| !e.listed)
    }

    /// Whether `doc` is a scratch buffer the buffer picker lists even
    /// with no view (a terminal tab hidden before it was ever shown).
    pub(super) fn scratch_listed(&self, doc: DocumentId) -> bool {
        self.scratch.get(doc).is_some_and(|e| e.listed)
    }

    /// The owner of scratch buffer `doc`, if it is one.
    pub fn scratch_owner(&self, doc: DocumentId) -> Option<Owner> {
        self.scratch.get(doc).map(|e| e.owner)
    }

    /// Closes scratch buffer `doc` of `owner`'s (a terminal's program
    /// goes with it; Stage 13d-2).
    pub fn close_scratch(&mut self, owner: Owner, doc: DocumentId) -> Result<(), EditorError> {
        if self.scratch_owner(doc) != Some(owner) {
            return Err(EditorError::Plugin("not a buffer of this plugin"));
        }
        self.close_document(doc)
    }

    /// Part of `remove_owner`: `owner`'s scratch buffers close.
    pub(super) fn close_scratch_of(&mut self, owner: Owner) {
        let theirs: Vec<DocumentId> = self
            .scratch
            .iter()
            .filter(|(_, e)| e.owner == owner)
            .map(|(d, _)| d)
            .collect();
        for doc in theirs {
            let _ = self.close_document(doc);
        }
    }
}
