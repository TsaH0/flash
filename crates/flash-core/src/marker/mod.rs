//! Markers (PLAN Stage 8): ranges of a document's text that follow its
//! edits, for diagnostics, plugin annotations, and decorations.
//!
//! A marker has an ID, a range `start..=end` in bytes (`start <= end`,
//! both char boundaries), a gravity per end, what happens when its text
//! is deleted, a namespace, an owner, an opaque `u64` for its creator,
//! and optionally a decoration (a theme scope the renderer draws its
//! range in).
//!
//! # Mapping
//!
//! Every commit (edits, undo, redo, history jumps) maps every marker of
//! the document through the change set, before the commit returns:
//!
//! - Each end maps as [`ChangeSet::map_pos`] maps it with its gravity
//!   ([`Assoc::Before`]: stays before text inserted at it;
//!   [`Assoc::After`]: moves after it). Text inserted strictly inside a
//!   marker is inside it afterwards.
//! - If the ends cross (only possible when both lie in one edit, e.g. an
//!   empty marker with `start: After, end: Before` at an insertion), the
//!   end moves to the start: the marker is empty at the start's image.
//! - [`OnDelete::Invalidate`]: a marker is removed when the change
//!   deletes all of its text: a non-empty marker whose range lies inside
//!   one deleted run, or an empty one strictly inside one (the characters
//!   on both sides of it deleted). [`OnDelete::Collapse`] markers stay,
//!   empty, where the deletion was.
//! - Undo maps markers through the inverse change like any other commit;
//!   it does not bring back removed markers or restore earlier ranges.
//!
//! # Storage (Phase A)
//!
//! One vector of slots sorted by `(start, end, id)`, mapped in one pass
//! per commit: O(markers · log edit groups) time, no allocation once its
//! scratch space is grown. Range queries use an implicit interval tree
//! over the same vector (the `cgranges` layout: each slot also holds the
//! largest end in its subtree, recomputed in O(markers) after each
//! change), so a viewport query costs O(log markers + hits). A marker ID
//! finds its slot through a slot map.

use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicU64, Ordering};

use slotmap::{SlotMap, new_key_type};

use crate::changeset::{Assoc, ChangeSet, Group, map_through};
use crate::editor::Owner;
use crate::text::Text;

#[cfg(test)]
mod proptests;
#[cfg(test)]
mod tests;

new_key_type! {
    /// A marker's key within its store.
    struct Key;
}

/// A marker. It names a marker of one store (one document): each store
/// takes a process-unique tag when its first marker is added, and an ID
/// resolves only in the store whose tag it carries, so a handle from one
/// document never finds a marker of another. IDs are not reused while
/// the store lives. A cloned store (a cloned document) keeps its tag:
/// the same IDs resolve in the copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MarkerId {
    store: u64,
    key: Key,
}

/// The next store tag (0: none yet).
static NEXT_STORE: AtomicU64 = AtomicU64::new(1);

/// A group of markers: who made them and what for. Registered with the
/// editor ([`crate::Editor::register_namespace`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Namespace(pub(crate) u32);

impl Namespace {
    pub fn get(self) -> u32 {
        self.0
    }
}

/// A theme scope interned by the editor ([`crate::Editor::scope`]): what
/// a decoration is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScopeId(pub(crate) u32);

/// What happens to a marker when the change deletes all of its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnDelete {
    /// It stays, empty, where the text was.
    #[default]
    Collapse,
    /// It is removed.
    Invalidate,
}

/// What to create.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarkerSpec {
    pub start: usize,
    pub end: usize,
    /// Gravity of each end.
    pub start_gravity: Assoc,
    pub end_gravity: Assoc,
    pub on_delete: OnDelete,
    pub namespace: Namespace,
    pub owner: Owner,
    /// Opaque to the editor: the creator's handle for its own data.
    pub data: u64,
    /// Drawn in this scope's style, if any.
    pub decoration: Option<ScopeId>,
}

impl MarkerSpec {
    /// `start..=end` in `namespace` by `owner`, not growing at either end
    /// (start `After`, end `Before`), collapsing when deleted, no data,
    /// no decoration.
    pub fn new(start: usize, end: usize, namespace: Namespace, owner: Owner) -> MarkerSpec {
        MarkerSpec {
            start,
            end,
            start_gravity: Assoc::After,
            end_gravity: Assoc::Before,
            on_delete: OnDelete::Collapse,
            namespace,
            owner,
            data: 0,
            decoration: None,
        }
    }
}

/// A marker as it is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marker {
    pub id: MarkerId,
    pub start: usize,
    pub end: usize,
    pub start_gravity: Assoc,
    pub end_gravity: Assoc,
    pub on_delete: OnDelete,
    pub namespace: Namespace,
    pub owner: Owner,
    pub data: u64,
    pub decoration: Option<ScopeId>,
}

/// Why a marker cannot be created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerError {
    /// `start > end`, past the end of the text, or not on a char
    /// boundary.
    InvalidRange { start: usize, end: usize },
}

impl std::fmt::Display for MarkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MarkerError::InvalidRange { start, end } => {
                write!(f, "invalid marker range {start}..={end}")
            }
        }
    }
}

impl std::error::Error for MarkerError {}

/// Gravity and deletion flags, kept in the slot for the mapping pass.
const START_AFTER: u8 = 1;
const END_AFTER: u8 = 2;
const INVALIDATE: u8 = 4;

/// One marker's place in the sorted vector.
#[derive(Debug, Clone, Copy)]
struct Slot {
    start: usize,
    end: usize,
    /// The largest `end` in this slot's subtree of the implicit interval
    /// tree.
    max: usize,
    id: Key,
    flags: u8,
}

impl Slot {
    fn assoc(&self, flag: u8) -> Assoc {
        if self.flags & flag != 0 {
            Assoc::After
        } else {
            Assoc::Before
        }
    }

    fn key(&self) -> (usize, usize, Key) {
        (self.start, self.end, self.id)
    }
}

/// What a marker carries besides its range.
#[derive(Debug, Clone, Copy)]
struct Entry {
    /// Index of its slot.
    slot: usize,
    namespace: Namespace,
    owner: Owner,
    data: u64,
    decoration: Option<ScopeId>,
}

/// The markers of one document.
#[derive(Debug, Clone, Default)]
pub struct Markers {
    /// Sorted by [`Slot::key`].
    slots: Vec<Slot>,
    entries: SlotMap<Key, Entry>,
    /// This store's tag in its [`MarkerId`]s (0 until the first marker).
    tag: u64,
    /// The interval tree's top level (`floor(log2(len))`), if not empty.
    levels: Option<u32>,
    /// Scratch for the change set's edit groups.
    groups: Vec<Group>,
}

impl Markers {
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Adds a marker after checking its range against `text`. O(markers).
    pub fn add(&mut self, text: &Text, spec: MarkerSpec) -> Result<MarkerId, MarkerError> {
        let key = self.insert_entry(text, spec)?;
        let slot = self.slot_for(key, &spec);
        let at = self.slots.partition_point(|s| s.key() < slot.key());
        self.slots.insert(at, slot);
        self.reindex_from(at);
        self.build_index();
        Ok(self.id(key))
    }

    /// Adds many markers: all, or none if any range is invalid.
    /// O((markers + new) log(markers + new)).
    pub fn add_all(
        &mut self,
        text: &Text,
        specs: impl IntoIterator<Item = MarkerSpec>,
    ) -> Result<Vec<MarkerId>, MarkerError> {
        let specs: Vec<MarkerSpec> = specs.into_iter().collect();
        for spec in &specs {
            check(text, spec)?;
        }
        let mut ids = Vec::with_capacity(specs.len());
        for spec in specs {
            let key = self.insert_entry(text, spec)?;
            let slot = self.slot_for(key, &spec);
            self.slots.push(slot);
            ids.push(self.id(key));
        }
        self.slots.sort_unstable_by_key(Slot::key);
        self.reindex_from(0);
        self.build_index();
        Ok(ids)
    }

    /// Removes a marker; whether it existed. O(markers).
    pub fn remove(&mut self, id: MarkerId) -> bool {
        let Some(entry) = self.own(id).and_then(|key| self.entries.remove(key)) else {
            return false;
        };
        self.slots.remove(entry.slot);
        self.reindex_from(entry.slot);
        self.build_index();
        true
    }

    /// Removes every marker `remove` says to; how many. O(markers).
    pub fn remove_where(&mut self, mut remove: impl FnMut(&Marker) -> bool) -> usize {
        let before = self.slots.len();
        let tag = self.tag;
        let entries = &mut self.entries;
        self.slots.retain(|slot| {
            let m = marker(tag, slot, &entries[slot.id]);
            if remove(&m) {
                entries.remove(slot.id);
                false
            } else {
                true
            }
        });
        let removed = before - self.slots.len();
        if removed > 0 {
            self.reindex_from(0);
            self.build_index();
        }
        removed
    }

    /// The marker `id`, as it is now. O(1).
    pub fn get(&self, id: MarkerId) -> Option<Marker> {
        let entry = self.entries.get(self.own(id)?)?;
        Some(marker(self.tag, &self.slots[entry.slot], entry))
    }

    /// Every marker, sorted by start (then end, then ID).
    pub fn iter(&self) -> impl Iterator<Item = Marker> + '_ {
        self.slots
            .iter()
            .map(|s| marker(self.tag, s, &self.entries[s.id]))
    }

    /// Calls `f` with every marker touching `range` (`start <=
    /// range.end() && end >= range.start()`), in order of start (then
    /// end, then ID). O(log markers + hits).
    pub fn for_each_in(&self, range: RangeInclusive<usize>, mut f: impl FnMut(Marker)) {
        let (a, b) = (*range.start(), *range.end());
        let Some(levels) = self.levels else {
            return;
        };
        let slots = &self.slots;
        let n = slots.len();
        let mut hit = |i: usize| f(marker(self.tag, &slots[i], &self.entries[slots[i].id]));
        // (node, level, left subtree done): at most two entries per level.
        let mut stack: [(usize, u32, bool); 130] = [(0, 0, false); 130];
        let mut top = 0;
        stack[top] = ((1usize << levels) - 1, levels, false);
        top += 1;
        while top > 0 {
            top -= 1;
            let (x, level, left_done) = stack[top];
            if level <= 3 {
                // A small subtree: scan it.
                let i0 = x >> level << level;
                let i1 = (i0 + (1usize << (level + 1)) - 1).min(n);
                for (i, slot) in slots.iter().enumerate().take(i1).skip(i0) {
                    if slot.start > b {
                        break;
                    }
                    if slot.end >= a {
                        hit(i);
                    }
                }
            } else if !left_done {
                let y = x - (1usize << (level - 1));
                stack[top] = (x, level, true);
                top += 1;
                // The left child may be past the end (an incomplete tree):
                // visit it then, its own children decide.
                if y >= n || slots[y].max >= a {
                    stack[top] = (y, level - 1, false);
                    top += 1;
                }
            } else if x < n && slots[x].start <= b {
                if slots[x].end >= a {
                    hit(x);
                }
                stack[top] = (x + (1usize << (level - 1)), level - 1, false);
                top += 1;
            }
        }
    }

    /// Maps every marker through `changes` (valid for the text they were
    /// placed in; see the module docs). O(markers · log groups + ops);
    /// nothing when there are no markers or `changes` is the identity.
    pub(crate) fn map(&mut self, changes: &ChangeSet) {
        if self.slots.is_empty() || changes.is_identity() {
            return;
        }
        let mut groups = std::mem::take(&mut self.groups);
        changes.groups_into(&mut groups);
        let mut sorted = true;
        let mut removed = false;
        let mut prev: Option<(usize, usize, Key)> = None;
        for slot in &mut self.slots {
            if slot.flags & INVALIDATE != 0 && deleted_whole(&groups, slot.start, slot.end) {
                // Marked for removal below: an impossible range.
                slot.start = usize::MAX;
                removed = true;
                continue;
            }
            let start = map_through(&groups, slot.start, slot.assoc(START_AFTER));
            let end = map_through(&groups, slot.end, slot.assoc(END_AFTER));
            slot.start = start;
            slot.end = end.max(start);
            let key = slot.key();
            if prev.is_some_and(|p| p > key) {
                sorted = false;
            }
            prev = Some(key);
        }
        if removed {
            let entries = &mut self.entries;
            self.slots.retain(|slot| {
                if slot.start == usize::MAX {
                    entries.remove(slot.id);
                    false
                } else {
                    true
                }
            });
            // The removed slots broke the sortedness check's chain.
            sorted = self.slots.windows(2).all(|w| w[0].key() <= w[1].key());
        }
        if !sorted {
            self.slots.sort_unstable_by_key(Slot::key);
        }
        if removed || !sorted {
            self.reindex_from(0);
        }
        self.build_index();
        self.groups = groups;
    }

    /// `id`'s key if it names a marker of this store.
    fn own(&self, id: MarkerId) -> Option<Key> {
        (self.tag != 0 && id.store == self.tag).then_some(id.key)
    }

    fn id(&self, key: Key) -> MarkerId {
        MarkerId {
            store: self.tag,
            key,
        }
    }

    fn insert_entry(&mut self, text: &Text, spec: MarkerSpec) -> Result<Key, MarkerError> {
        check(text, &spec)?;
        if self.tag == 0 {
            self.tag = NEXT_STORE.fetch_add(1, Ordering::Relaxed);
        }
        Ok(self.entries.insert(Entry {
            slot: usize::MAX,
            namespace: spec.namespace,
            owner: spec.owner,
            data: spec.data,
            decoration: spec.decoration,
        }))
    }

    fn slot_for(&self, id: Key, spec: &MarkerSpec) -> Slot {
        let mut flags = 0;
        if spec.start_gravity == Assoc::After {
            flags |= START_AFTER;
        }
        if spec.end_gravity == Assoc::After {
            flags |= END_AFTER;
        }
        if spec.on_delete == OnDelete::Invalidate {
            flags |= INVALIDATE;
        }
        Slot {
            start: spec.start,
            end: spec.end,
            max: spec.end,
            id,
            flags,
        }
    }

    /// Records each slot's index in its entry, from `from` on.
    fn reindex_from(&mut self, from: usize) {
        for (i, slot) in self.slots.iter().enumerate().skip(from) {
            self.entries[slot.id].slot = i;
        }
    }

    /// Recomputes the interval tree's subtree maxima (`cgranges`'
    /// `cr_index`): leaves are the even indices; the node at index `i` of
    /// level `k` (`i` ends in exactly `k` one bits) has children
    /// `i ± 2^(k-1)`. A right child past the end stands for the
    /// incomplete subtree whose maximum is carried in `last`. O(markers).
    fn build_index(&mut self) {
        let a = &mut self.slots;
        let n = a.len();
        if n == 0 {
            self.levels = None;
            return;
        }
        let mut last_i = 0;
        let mut last = 0;
        for i in (0..n).step_by(2) {
            a[i].max = a[i].end;
            last_i = i;
            last = a[i].max;
        }
        let mut k = 1;
        while (1usize << k) <= n {
            let x = 1usize << (k - 1);
            let i0 = (x << 1) - 1;
            let step = x << 2;
            let mut i = i0;
            while i < n {
                let left = a[i - x].max;
                let right = if i + x < n { a[i + x].max } else { last };
                a[i].max = a[i].end.max(left).max(right);
                i += step;
            }
            last_i = if (last_i >> k) & 1 != 0 {
                last_i - x
            } else {
                last_i + x
            };
            if last_i < n && a[last_i].max > last {
                last = a[last_i].max;
            }
            k += 1;
        }
        self.levels = Some(k - 1);
    }
}

fn marker(tag: u64, slot: &Slot, entry: &Entry) -> Marker {
    Marker {
        id: MarkerId {
            store: tag,
            key: slot.id,
        },
        start: slot.start,
        end: slot.end,
        start_gravity: slot.assoc(START_AFTER),
        end_gravity: slot.assoc(END_AFTER),
        on_delete: if slot.flags & INVALIDATE != 0 {
            OnDelete::Invalidate
        } else {
            OnDelete::Collapse
        },
        namespace: entry.namespace,
        owner: entry.owner,
        data: entry.data,
        decoration: entry.decoration,
    }
}

fn check(text: &Text, spec: &MarkerSpec) -> Result<(), MarkerError> {
    let ok = spec.start <= spec.end
        && spec.end <= text.byte_len()
        && text.is_char_boundary(spec.start)
        && text.is_char_boundary(spec.end);
    if ok {
        Ok(())
    } else {
        Err(MarkerError::InvalidRange {
            start: spec.start,
            end: spec.end,
        })
    }
}

/// Whether the change deletes all the text of `start..=end` (old
/// offsets): a non-empty range inside one deleted run, or an empty one
/// strictly inside one.
fn deleted_whole(groups: &[Group], start: usize, end: usize) -> bool {
    // The first group whose deleted run ends at or after `end`.
    let i = groups.partition_point(|g| g.old + g.deleted < end);
    groups.get(i).is_some_and(|g| {
        g.deleted > 0
            && if start == end {
                g.old < start && start < g.old + g.deleted
            } else {
                g.old <= start && end <= g.old + g.deleted
            }
    })
}
