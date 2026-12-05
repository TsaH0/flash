//! Revision-checked proposals (Stage 12a T3, DECISIONS 125): an edit
//! built from what a plugin read commits only if the document has not
//! changed since. Revisions only grow (an undo makes a new one), so a
//! proposal read before an undo is stale even when the text is back to
//! what it read. A stale proposal is refused whole, never mapped: the
//! plugin reads again and retries.

use std::fmt;

use super::{Editor, EditorError, ViewId};
use crate::document::Revision;
use crate::transaction::Transaction;

/// Why a proposal did not commit. Nothing changed either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProposeError {
    /// The document moved on from the revision the proposal was built at.
    Stale {
        expected: Revision,
        current: Revision,
    },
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
            ProposeError::Editor(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ProposeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ProposeError::Editor(e) => Some(e),
            ProposeError::Stale { .. } => None,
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
}
