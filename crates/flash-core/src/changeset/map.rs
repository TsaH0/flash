//! Mapping positions in the old text to positions in the new text.
//!
//! The policy is in the module docs of [`crate::changeset`].

use super::{Assoc, ChangeSet, ChangeSetError, Op};

impl ChangeSet {
    /// Maps `start..end` (offsets in the text before this change) to the
    /// text after it, if the change left the range and the character
    /// before it alone: nothing inserted at `start` or strictly inside the
    /// range, nothing deleted that overlaps it or ends at `start`. Then
    /// the range holds the same text, preceded by the same character, so
    /// a line start stays a line start. `None` otherwise, or if
    /// `start > end` or `end > len_before()`. Conservative: an insert at
    /// `start` that ends in a newline also gives `None`. O(ops before
    /// `end`).
    pub(crate) fn map_untouched(&self, start: usize, end: usize) -> Option<(usize, usize)> {
        if start > end || end > self.len_before() {
            return None;
        }
        // Net bytes added before `start`.
        let (mut old, mut inserted, mut deleted) = (0usize, 0usize, 0usize);
        for op in self.ops() {
            if old > end || (old == end && old > start) {
                break;
            }
            match op {
                Op::Retain(n) => old += n,
                Op::Insert(s) if old < start => inserted += s.len(),
                Op::Insert(_) => return None,
                Op::Delete(n) if old + n < start => {
                    deleted += n;
                    old += n;
                }
                // Only for an empty range: a delete starting at its end.
                Op::Delete(_) if old == end => break,
                Op::Delete(_) => return None,
            }
        }
        let shift = |p: usize| p - deleted + inserted;
        Some((shift(start), shift(end)))
    }

    /// Maps `pos`, an offset in the text before this change, to the
    /// corresponding offset after it. O(ops).
    ///
    /// Fails with [`ChangeSetError::PositionOutOfBounds`] if
    /// `pos > len_before()`.
    pub fn map_pos(&self, pos: usize, assoc: Assoc) -> Result<usize, ChangeSetError> {
        let mut one = [pos];
        self.map_sorted(&mut one, assoc)?;
        Ok(one[0])
    }

    /// Maps every position in `positions` (sorted ascending, duplicates
    /// allowed) in place, in one pass over the ops: O(ops + positions), no
    /// allocation. Equal to calling [`map_pos`](Self::map_pos) on each, and
    /// the results stay sorted.
    ///
    /// Fails with [`ChangeSetError::UnsortedPositions`] or
    /// [`ChangeSetError::PositionOutOfBounds`] for the first offending
    /// element; then `positions` is unchanged.
    pub fn map_sorted(&self, positions: &mut [usize], assoc: Assoc) -> Result<(), ChangeSetError> {
        self.map_sorted_with(positions, |_| assoc)
    }

    /// Like [`map_sorted`](Self::map_sorted), but `assoc(i)` gives the
    /// [`Assoc`] for `positions[i]`. Same errors, same single pass, and
    /// `positions` is unchanged on error.
    pub fn map_sorted_with(
        &self,
        positions: &mut [usize],
        assoc: impl Fn(usize) -> Assoc,
    ) -> Result<(), ChangeSetError> {
        let mut prev = 0;
        for (index, &position) in positions.iter().enumerate() {
            if position > self.len_before {
                return Err(ChangeSetError::PositionOutOfBounds {
                    position,
                    len: self.len_before,
                });
            }
            if position < prev {
                return Err(ChangeSetError::UnsortedPositions { index });
            }
            prev = position;
        }
        self.map_sorted_unchecked(positions, assoc);
        Ok(())
    }

    /// `positions` must be sorted and at most `len_before`.
    fn map_sorted_unchecked(&self, positions: &mut [usize], assoc: impl Fn(usize) -> Assoc) {
        // `old`/`new`: where the op being visited starts in the old and the
        // new text.
        let (mut old, mut new) = (0, 0);
        let mut pending = positions.iter_mut().enumerate().peekable();
        let mut ops = self.ops.iter().peekable();
        while let Some(op) = ops.next() {
            let (deleted, inserted) = match op {
                Op::Retain(k) => {
                    // Strictly inside the run; its end belongs to whatever
                    // follows (an edit group or the end of the text).
                    while let Some((_, p)) = pending.next_if(|(_, p)| **p < old + k) {
                        *p = new + (*p - old);
                    }
                    old += k;
                    new += k;
                    continue;
                }
                Op::Delete(d) => match ops.next_if(|op| matches!(op, Op::Insert(_))) {
                    Some(Op::Insert(s)) => (*d, s.len()),
                    _ => (*d, 0),
                },
                Op::Insert(s) => (0, s.len()),
            };
            // An edit group covers the closed range [old, old + deleted].
            while let Some((i, p)) = pending.next_if(|(_, p)| **p <= old + deleted) {
                *p = group_image(*p - old, deleted, new, inserted, assoc(i));
            }
            old += deleted;
            new += inserted;
        }
        // Only `len_before` itself can remain, with no edit at the end.
        for (_, p) in pending {
            *p = new;
        }
    }
}

/// Image of a position `offset` bytes into an edit group that deletes
/// `deleted` bytes and inserts `inserted` bytes at new offset `new`
/// (`offset <= deleted`). With a deletion, the group's old edges map to the
/// replacement's edges and only interior positions follow `assoc`; a pure
/// insertion follows `assoc`.
fn group_image(offset: usize, deleted: usize, new: usize, inserted: usize, assoc: Assoc) -> usize {
    let left = new;
    let right = new + inserted;
    if deleted > 0 && offset == 0 {
        left
    } else if deleted > 0 && offset == deleted {
        right
    } else {
        match assoc {
            Assoc::Before => left,
            Assoc::After => right,
        }
    }
}

/// One edit group of a change set: at old offset `old` (new offset `new`),
/// `deleted` bytes are replaced by `inserted` bytes. Between groups the
/// text is retained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Group {
    pub old: usize,
    pub deleted: usize,
    pub new: usize,
    pub inserted: usize,
}

impl ChangeSet {
    /// This change set's edit groups, in order, into `out` (cleared
    /// first). O(ops); no allocation once `out` has the capacity.
    pub(crate) fn groups_into(&self, out: &mut Vec<Group>) {
        out.clear();
        let (mut old, mut new) = (0, 0);
        let mut ops = self.ops.iter().peekable();
        while let Some(op) = ops.next() {
            let (deleted, inserted) = match op {
                Op::Retain(k) => {
                    old += k;
                    new += k;
                    continue;
                }
                Op::Delete(d) => match ops.next_if(|op| matches!(op, Op::Insert(_))) {
                    Some(Op::Insert(s)) => (*d, s.len()),
                    _ => (*d, 0),
                },
                Op::Insert(s) => (0, s.len()),
            };
            out.push(Group {
                old,
                deleted,
                new,
                inserted,
            });
            old += deleted;
            new += inserted;
        }
    }
}

/// Maps `pos` (at most the old length) through `groups` (from
/// [`ChangeSet::groups_into`]) exactly as [`ChangeSet::map_pos`] does, in
/// O(log groups) and for positions in any order: a position belongs to
/// the first group whose closed range `[old, old + deleted]` holds it,
/// else to the retained run before the next group.
pub(crate) fn map_through(groups: &[Group], pos: usize, assoc: Assoc) -> usize {
    let i = groups.partition_point(|g| g.old + g.deleted < pos);
    match groups.get(i) {
        Some(g) if g.old <= pos => group_image(pos - g.old, g.deleted, g.new, g.inserted, assoc),
        _ => match i.checked_sub(1).map(|j| groups[j]) {
            None => pos,
            Some(g) => g.new + g.inserted + (pos - g.old - g.deleted),
        },
    }
}
