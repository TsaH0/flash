//! Revision-checked proposals (Stage 12a T3, DECISIONS 125): an edit
//! built from what a plugin read commits only if the document has not
//! changed since. Revisions only grow (an undo makes a new one), so a
//! proposal read before an undo is stale even when the text is back to
//! what it read. A stale proposal is refused whole by default.
//!
//! ADR-016 adds [`ProposalMode::MapNonOverlapping`]: a proposal whose
//! edits no change since touched is moved to the current text and
//! committed (a formatter's result survives typing elsewhere); one an
//! edit since touched is a [`ProposeError::Conflict`]. And
//! [`Editor::propose_batch`]: proposals to several documents, all
//! committed or none, undone and redone together.

use std::fmt;

use super::{DocumentId, Editor, EditorError, Effects, ViewId};
use crate::ChangeSet;
use crate::document::{NonOverlapError, Revision, UndoGroupId};
use crate::transaction::Transaction;

/// How a proposal built at an older revision is treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProposalMode {
    /// Refused ([`ProposeError::Stale`]).
    #[default]
    Strict,
    /// Moved to the current text if no change since touched its edits,
    /// else [`ProposeError::Conflict`].
    MapNonOverlapping,
}

impl ProposalMode {
    /// `strict` or `map`, as plugins name them.
    pub fn parse(s: &str) -> Option<ProposalMode> {
        match s {
            "strict" => Some(ProposalMode::Strict),
            "map" => Some(ProposalMode::MapNonOverlapping),
            _ => None,
        }
    }
}

/// One document's part of [`Editor::propose_batch`]: `changes` built
/// against `doc` at revision `expected`.
#[derive(Debug, Clone)]
pub struct DocProposal {
    pub doc: DocumentId,
    pub expected: Revision,
    pub changes: ChangeSet,
}

/// Why a batch did not commit. Nothing changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchProposeError {
    Empty,
    /// The batch names a document twice.
    Duplicate(DocumentId),
    NoSuchDocument(DocumentId),
    /// The document has no view to commit for.
    NoView(DocumentId),
    Proposal {
        doc: DocumentId,
        error: ProposeError,
    },
}

impl fmt::Display for BatchProposeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("empty batch"),
            Self::Duplicate(d) => write!(f, "document {d:?} named twice"),
            Self::NoSuchDocument(d) => write!(f, "no document {d:?}"),
            Self::NoView(d) => write!(f, "document {d:?} has no view"),
            Self::Proposal { doc, error } => write!(f, "document {doc:?}: {error}"),
        }
    }
}

impl std::error::Error for BatchProposeError {}

/// Why a group undo or redo did not happen. Nothing changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupStepError {
    /// The document changed past the group's step since (or another
    /// branch is current): undoing the group there would undo something
    /// else.
    Diverged(DocumentId),
    /// The document has no view to undo for.
    NoView(DocumentId),
}

impl fmt::Display for GroupStepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Diverged(_) => f.write_str(
                "another buffer of this change was edited since: undo-local undoes this buffer alone",
            ),
            Self::NoView(_) => f.write_str("a buffer of this change has no view"),
        }
    }
}

impl std::error::Error for GroupStepError {}

/// The newest multi-document groups remembered for undo.
const MAX_UNDO_GROUPS: usize = 256;

/// Why a proposal did not commit. Nothing changed either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposeError {
    /// The document moved on from the revision the proposal was built at.
    Stale {
        expected: Revision,
        current: Revision,
    },
    /// A change since the proposal's revision touched its edit at
    /// `start..end` (offsets at that revision).
    Conflict { start: usize, end: usize },
    /// The view is gone, or the transaction does not fit the text.
    Editor(EditorError),
}

impl fmt::Display for ProposeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProposeError::Stale { expected, current } => write!(
                f,
                "stale proposal: built at revision {}, the document is at {}",
                expected.get(),
                current.get()
            ),
            ProposeError::Conflict { start, end } => {
                write!(f, "conflicting proposal: {start}..{end} changed since")
            }
            ProposeError::Editor(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ProposeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ProposeError::Editor(e) => Some(e),
            ProposeError::Stale { .. } | ProposeError::Conflict { .. } => None,
        }
    }
}

impl Editor {
    /// Commits `txn` to `view`'s document if it is still at `expected`, as
    /// [`Editor::commit`] does (one undo step, events queued); otherwise
    /// [`ProposeError::Stale`] and nothing changes. O(1) beyond the commit.
    pub fn propose(
        &mut self,
        view: ViewId,
        expected: Revision,
        txn: Transaction,
    ) -> Result<Revision, ProposeError> {
        let current = self
            .document_of_mut(view)
            .map_err(ProposeError::Editor)?
            .revision();
        if current != expected {
            return Err(ProposeError::Stale { expected, current });
        }
        self.commit(view, txn).map_err(ProposeError::Editor)
    }

    /// [`propose`](Self::propose) in `mode`. With
    /// [`ProposalMode::MapNonOverlapping`], a proposal built at an older
    /// revision is moved to the current text if no change since touched
    /// its edits (its own selection, if any, is dropped: the view's is
    /// mapped through it), else [`ProposeError::Conflict`]; one built
    /// before the revision log reaches is [`ProposeError::Stale`].
    pub fn propose_with(
        &mut self,
        view: ViewId,
        expected: Revision,
        txn: Transaction,
        mode: ProposalMode,
    ) -> Result<Revision, ProposeError> {
        let doc = self
            .view(view)
            .map(|v| v.doc())
            .ok_or(ProposeError::Editor(EditorError::NoSuchView(view)))?;
        let txn = self.prepare_proposal(doc, expected, txn, mode)?;
        self.commit(view, txn).map_err(ProposeError::Editor)
    }

    /// `txn` (built at `expected`) as it commits to `doc` now, per `mode`.
    fn prepare_proposal(
        &self,
        doc: DocumentId,
        expected: Revision,
        txn: Transaction,
        mode: ProposalMode,
    ) -> Result<Transaction, ProposeError> {
        let d = self
            .documents
            .get(doc)
            .ok_or(ProposeError::Editor(EditorError::NoSuchDocument(doc)))?;
        let current = d.revision();
        if current == expected {
            return Ok(txn);
        }
        if mode == ProposalMode::Strict || expected > current {
            return Err(ProposeError::Stale { expected, current });
        }
        match d.map_changes_from(expected, txn.changes()) {
            Ok(changes) => Ok(Transaction::new(changes, None)),
            Err(NonOverlapError::Conflict { start, end }) => {
                Err(ProposeError::Conflict { start, end })
            }
            // Evicted, or edits that did not fit the text they were built
            // against: as stale.
            Err(NonOverlapError::Map(_)) => Err(ProposeError::Stale { expected, current }),
        }
    }

    /// Commits a proposal to each of several documents, all or none
    /// (ADR-016): every one is checked (revision or mapping, read-only
    /// text, fit) before any commits. Each commits as one undo step for
    /// one of its document's views; the steps form one group, which
    /// [`undo`](Self::undo_group) and redo move together. The group.
    pub fn propose_batch(
        &mut self,
        batch: Vec<DocProposal>,
        mode: ProposalMode,
    ) -> Result<UndoGroupId, BatchProposeError> {
        if batch.is_empty() {
            return Err(BatchProposeError::Empty);
        }
        let mut ready: Vec<(DocumentId, ViewId, Transaction)> = Vec::with_capacity(batch.len());
        for p in batch {
            if ready.iter().any(|r| r.0 == p.doc) {
                return Err(BatchProposeError::Duplicate(p.doc));
            }
            let d = self
                .documents
                .get(p.doc)
                .ok_or(BatchProposeError::NoSuchDocument(p.doc))?;
            let view = self
                .focus
                .filter(|&f| self.views.get(f).is_some_and(|v| v.doc == p.doc))
                .or_else(|| d.views().next())
                .ok_or(BatchProposeError::NoView(p.doc))?;
            let failed = |error| BatchProposeError::Proposal { doc: p.doc, error };
            let txn = self
                .prepare_proposal(p.doc, p.expected, Transaction::new(p.changes, None), mode)
                .map_err(failed)?;
            d.check_commit(view, &txn)
                .map_err(|e| failed(ProposeError::Editor(EditorError::Commit(e))))?;
            ready.push((p.doc, view, txn));
        }
        self.next_undo_group += 1;
        let group = UndoGroupId(self.next_undo_group);
        // The documents a step was recorded in (an edit that changes
        // nothing records none).
        let mut docs: Vec<DocumentId> = Vec::with_capacity(ready.len());
        for (doc, view, txn) in ready {
            let len = self.documents.get(doc).map_or(0, |d| d.history().len());
            // Checked above: a commit cannot fail here.
            let result = self.commit(view, txn);
            debug_assert!(result.is_ok(), "checked batch commit failed: {result:?}");
            if self
                .documents
                .get_mut(doc)
                .is_some_and(|d| d.tag_batch(len, group))
            {
                docs.push(doc);
            }
        }
        if self.undo_groups.len() == MAX_UNDO_GROUPS {
            self.undo_groups.pop_front();
        }
        self.undo_groups.push_back((group, docs));
        Ok(group)
    }

    /// Undoes (or redoes) the group of `view`'s document's next undo (or
    /// redo) step, in every document of the group still open: `Some` with
    /// those documents, or `None` if that step is in no group (or a group
    /// too old to remember). Refused if any of them moved past the
    /// group's step since.
    pub fn undo_group(
        &mut self,
        view: ViewId,
        redo: bool,
    ) -> Result<Option<Vec<DocumentId>>, GroupStepError> {
        let Some((_, d)) = self.view_document(view) else {
            return Ok(None);
        };
        let Some(group) = next_batch(d, redo) else {
            return Ok(None);
        };
        let Some(docs) = self
            .undo_groups
            .iter()
            .find(|(g, _)| *g == group)
            .map(|(_, docs)| docs.clone())
        else {
            return Ok(None);
        };
        let own = self.view(view).map(|v| v.doc());
        let mut steps = Vec::with_capacity(docs.len());
        for doc in docs {
            let Some(d) = self.documents.get(doc) else {
                continue;
            };
            if next_batch(d, redo) != Some(group) {
                return Err(GroupStepError::Diverged(doc));
            }
            let v = if own == Some(doc) {
                view
            } else {
                d.views().next().ok_or(GroupStepError::NoView(doc))?
            };
            steps.push((doc, v));
        }
        for &(_, v) in &steps {
            let result = if redo { self.redo(v) } else { self.undo(v) };
            debug_assert!(result.is_ok(), "checked group step failed: {result:?}");
        }
        Ok(Some(steps.into_iter().map(|(d, _)| d).collect()))
    }

    /// `undo`/`redo` as commands: a group's step in every document of the
    /// group; `local`, this document's alone.
    pub(crate) fn history_command(&mut self, view: ViewId, redo: bool, local: bool) -> Effects {
        if !local {
            match self.undo_group(view, redo) {
                Ok(Some(docs)) => {
                    let n = docs.len();
                    let mut fx = Effects {
                        text: true,
                        selection: true,
                        ..Effects::default()
                    };
                    if n > 1 {
                        fx = fx.or(self.notify(format!(
                            "{} in {n} buffers",
                            if redo { "redone" } else { "undone" }
                        )));
                    }
                    return fx;
                }
                Err(e) => return self.notify(e.to_string()),
                Ok(None) => {}
            }
        }
        self.history_step(view, redo)
    }
}

/// The group of `d`'s next undo (or redo) step.
fn next_batch(d: &crate::Document, redo: bool) -> Option<UndoGroupId> {
    let h = d.history();
    let head = h.node(h.head())?;
    let node = if redo {
        h.node(head.last_child()?)?
    } else {
        head
    };
    node.batch()
}
