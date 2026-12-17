//! Markers: ranges of a document's text that follow its edits, for
//! diagnostics, plugin annotations, and decorations.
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
//! - [`OnDelete::Invalidate`]: a marker is removed when the change deletes
//!   all of its text: a non-empty marker whose range lies inside one
//!   deleted run, or an empty one strictly inside one (the characters on
//!   both sides of it deleted). [`OnDelete::Collapse`] markers stay, empty,
//!   at the image of their start, even when new text replaces the deleted
//!   text.
//! - Undo maps markers through the inverse change like any other commit;
//!   it does not bring back removed markers or restore earlier ranges.
//!
//! # Storage
//!
//! Markers sorted by `(start, end, id)` and cut into chunks of 256 to
//! 512. Each chunk stores positions relative to its own `delta`. An edit
//! remaps only the chunks whose span (first start to largest end) one of
//! its edit groups touches; every other chunk lies strictly between
//! groups, where the change shifts all positions by the same amount, and
//! only adds that to its `delta`. A typing commit with 100,000 markers is
//! then O(chunks + one chunk), not O(markers). Range queries skip chunks
//! by their span and scan the rest. A marker ID finds its chunk and index
//! through a slot map. The Phase A store (one sorted vector, every marker
//! mapped on every commit) measured 1.7 ms per commit at 100,000 markers;
//! the property tests check this store against a naive model (each
//! marker mapped alone with `map_pos`).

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
/// document never finds a marker of another. IDs are not reused while the
/// store lives. A cloned store (a cloned document) takes a new tag, so
/// markers added to the copy and to the original never share an ID; IDs
/// from the original do not resolve in the copy.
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
pub struct Namespace(pub(crate) crate::editor::slots::SlotKey);

impl Namespace {
    /// The namespace's slot (a removed namespace's slot is reused, under a
    /// new generation: compare `Namespace`s, not this).
    pub fn get(self) -> u32 {
        self.0.index
    }

    /// The ID at `index`, generation 0 (tests).
    #[cfg(test)]
    pub(crate) const fn at(index: u32) -> Namespace {
        Namespace(crate::editor::slots::SlotKey::builtin(index))
    }
}

/// A theme scope interned by the editor ([`crate::Editor::scope`]): what
/// a decoration is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScopeId(pub(crate) u32);

/// A sign: one character drawn in the sign column of its marker's start
/// line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sign {
    pub ch: char,
    pub scope: ScopeId,
}

/// What a marker draws besides its range's decoration: a sign, its start
/// line's background, and text after that line's end. Kept beside the
/// marker, dropped with it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Decor {
    pub sign: Option<Sign>,
    pub line_scope: Option<ScopeId>,
    /// End-of-line virtual text: never part of the text, never wrapped.
    pub text: Option<(Box<str>, ScopeId)>,
    /// The lines of its range are one block, framed where the frontend can:
    /// the first is its header, whose background is the scope's.
    pub block: Option<ScopeId>,
}

/// What happens to a marker when the change deletes all of its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnDelete {
    /// It stays, empty, at its start's image (also when the deleted text
    /// is replaced).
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
    /// A commit that changes text inside its range is refused (a commit
    /// buffer's header, a REPL's prompt). Text inserted at either end is
    /// allowed.
    pub read_only: bool,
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
            read_only: false,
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

/// Markers per chunk a chunk is split at twice of (Phase B).
const CHUNK: usize = 256;

/// One marker's place in its chunk. Positions are stored relative to the
/// chunk's `delta`: the marker's offsets are `start + delta` and
/// `end + delta`.
#[derive(Debug, Clone, Copy)]
struct Slot {
    start: usize,
    end: usize,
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

new_key_type! {
    /// A chunk, by a key that survives chunks being added and removed.
    struct ChunkKey;
}

/// A run of markers, sorted by `(start, end, id)`, whose positions all
/// move together while no edit touches the run.
#[derive(Debug, Clone, Default)]
struct Chunk {
    slots: Vec<Slot>,
    /// Added to every stored position (an edit before the chunk shifts
    /// it in O(1)).
    delta: isize,
    /// The largest stored `end` (without `delta`).
    max_end: usize,
    /// Remapped by the edit being mapped (cleared after it).
    touched: bool,
}

impl Chunk {
    fn abs(&self, stored: usize) -> usize {
        stored.wrapping_add_signed(self.delta)
    }

    /// The first marker's start and the largest end, as offsets.
    fn span(&self) -> (usize, usize) {
        (self.abs(self.slots[0].start), self.abs(self.max_end))
    }

    fn first_key(&self) -> (usize, usize, Key) {
        let s = self.slots[0];
        (self.abs(s.start), self.abs(s.end), s.id)
    }

    fn last_key(&self) -> (usize, usize, Key) {
        let s = self.slots[self.slots.len() - 1];
        (self.abs(s.start), self.abs(s.end), s.id)
    }

    /// Folds `delta` into the stored positions.
    fn normalize(&mut self) {
        if self.delta != 0 {
            for s in &mut self.slots {
                s.start = s.start.wrapping_add_signed(self.delta);
                s.end = s.end.wrapping_add_signed(self.delta);
            }
            self.max_end = self.max_end.wrapping_add_signed(self.delta);
            self.delta = 0;
        }
    }

    fn recompute_max(&mut self) {
        self.max_end = self.slots.iter().map(|s| s.end).max().unwrap_or(0);
    }
}

/// What a marker carries besides its range, and where its slot is.
#[derive(Debug, Clone, Copy)]
struct Entry {
    chunk: ChunkKey,
    index: usize,
    namespace: Namespace,
    owner: Owner,
    data: u64,
    decoration: Option<ScopeId>,
}

/// The markers of one document.
#[derive(Debug, Default)]
pub struct Markers {
    /// The chunks in order: every marker of one sorts at or before every
    /// marker of the next.
    order: Vec<ChunkKey>,
    chunks: SlotMap<ChunkKey, Chunk>,
    entries: SlotMap<Key, Entry>,
    /// This store's tag in its [`MarkerId`]s (0 until the first marker).
    tag: u64,
    /// Markers per chunk before a split halves it (tests make it small).
    chunk_max: usize,
    /// Scratch for the change set's edit groups.
    groups: Vec<Group>,
    /// Scratch: the chunks an edit touched.
    touched: Vec<ChunkKey>,
    /// Decorations beside markers, and how many have a sign.
    decor: std::collections::HashMap<Key, Decor>,
    signs: usize,
    /// The read-only markers.
    read_only: std::collections::HashSet<Key>,
}

impl Clone for Markers {
    /// The same markers under a new store tag (see [`MarkerId`]).
    fn clone(&self) -> Markers {
        Markers {
            order: self.order.clone(),
            chunks: self.chunks.clone(),
            entries: self.entries.clone(),
            tag: if self.tag == 0 {
                0
            } else {
                NEXT_STORE.fetch_add(1, Ordering::Relaxed)
            },
            chunk_max: self.chunk_max,
            groups: Vec::new(),
            touched: Vec::new(),
            decor: self.decor.clone(),
            signs: self.signs,
            read_only: self.read_only.clone(),
        }
    }
}

impl Markers {
    /// A store whose chunks split above `chunk_max` markers (tests).
    #[cfg(test)]
    pub(crate) fn with_chunk_max(chunk_max: usize) -> Markers {
        Markers {
            chunk_max: chunk_max.max(2),
            ..Markers::default()
        }
    }

    fn max(&self) -> usize {
        if self.chunk_max == 0 {
            2 * CHUNK
        } else {
            self.chunk_max
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Sets marker `id`'s decoration (replacing any); whether it is here.
    pub fn set_decor(&mut self, id: MarkerId, decor: Decor) -> bool {
        let Some(key) = self.own(id).filter(|k| self.entries.contains_key(*k)) else {
            return false;
        };
        let signed = decor.sign.is_some();
        if let Some(old) = self.decor.insert(key, decor)
            && old.sign.is_some()
        {
            self.signs -= 1;
        }
        if signed {
            self.signs += 1;
        }
        true
    }

    /// Marker `id`'s decoration, if it has one.
    pub fn decor(&self, id: MarkerId) -> Option<&Decor> {
        self.decor.get(&self.own(id)?)
    }

    /// Whether any marker has a decoration. O(1).
    pub fn has_decor(&self) -> bool {
        !self.decor.is_empty()
    }

    /// Markers with a sign. O(1).
    pub fn signs(&self) -> usize {
        self.signs
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Adds a marker after checking its range against `text`.
    /// O(log chunks + chunk size).
    pub fn add(&mut self, text: &Text, spec: MarkerSpec) -> Result<MarkerId, MarkerError> {
        let key = self.insert_entry(text, spec)?;
        let slot = slot_for(key, &spec);
        let k = slot.key();
        // The last chunk whose first marker sorts at or before it.
        let at = self
            .order
            .partition_point(|&c| self.chunks[c].first_key() <= k)
            .saturating_sub(1);
        match self.order.get(at).copied() {
            None => {
                let c = self.chunks.insert(Chunk {
                    slots: vec![slot],
                    max_end: slot.end,
                    ..Chunk::default()
                });
                self.order.push(c);
                self.reindex(c, 0);
            }
            Some(c) => {
                let chunk = &mut self.chunks[c];
                chunk.normalize();
                let i = chunk.slots.partition_point(|s| s.key() < k);
                chunk.slots.insert(i, slot);
                chunk.max_end = chunk.max_end.max(slot.end);
                self.reindex(c, i);
                self.split_if_full(at);
            }
        }
        Ok(self.id(key))
    }

    /// Adds many markers: all, or none if any range is invalid. When every
    /// new marker sorts after every marker already here (output appended at
    /// the end), they are appended: O(new log new + chunk size). Otherwise
    /// the store is rebuilt: O((markers + new) log(markers + new)).
    pub fn add_all(
        &mut self,
        text: &Text,
        specs: impl IntoIterator<Item = MarkerSpec>,
    ) -> Result<Vec<MarkerId>, MarkerError> {
        self.add_all_with(text, specs, true)
    }

    /// [`Markers::add_all`], with the append path allowed or not (the
    /// tests compare both).
    fn add_all_with(
        &mut self,
        text: &Text,
        specs: impl IntoIterator<Item = MarkerSpec>,
        may_append: bool,
    ) -> Result<Vec<MarkerId>, MarkerError> {
        let specs: Vec<MarkerSpec> = specs.into_iter().collect();
        for spec in &specs {
            check(text, spec)?;
        }
        let mut new = Vec::with_capacity(specs.len());
        let mut ids = Vec::with_capacity(specs.len());
        for spec in specs {
            let key = self.insert_entry(text, spec)?;
            new.push(slot_for(key, &spec));
            ids.push(self.id(key));
        }
        new.sort_unstable_by_key(Slot::key);
        let last = self.order.last().map(|&c| self.chunks[c].last_key());
        let after = new
            .first()
            .is_some_and(|first| last.is_none_or(|last| last < first.key()));
        if may_append && after {
            self.append(&new);
        } else {
            let mut all = self.take_all();
            all.append(&mut new);
            self.rebuild(all);
        }
        Ok(ids)
    }

    /// [`Markers::add_all`] that always rebuilds (the tests' reference).
    #[cfg(test)]
    pub(crate) fn add_all_rebuilding(
        &mut self,
        text: &Text,
        specs: impl IntoIterator<Item = MarkerSpec>,
    ) -> Result<Vec<MarkerId>, MarkerError> {
        self.add_all_with(text, specs, false)
    }

    /// Removes a marker; whether it existed. O(chunk size).
    pub fn remove(&mut self, id: MarkerId) -> bool {
        let Some(key) = self.own(id) else {
            return false;
        };
        let Some(entry) = self.entries.remove(key) else {
            return false;
        };
        drop_decor(&mut self.decor, &mut self.signs, key);
        self.read_only.remove(&key);
        let chunk = &mut self.chunks[entry.chunk];
        chunk.slots.remove(entry.index);
        if chunk.slots.is_empty() {
            self.chunks.remove(entry.chunk);
            self.order.retain(|&c| c != entry.chunk);
        } else {
            chunk.recompute_max();
            self.reindex(entry.chunk, entry.index);
        }
        true
    }

    /// Removes every marker `remove` says to; how many. O(markers).
    pub fn remove_where(&mut self, mut remove: impl FnMut(&Marker) -> bool) -> usize {
        let tag = self.tag;
        let mut removed = 0;
        for &c in &self.order {
            let chunk = &mut self.chunks[c];
            let delta = chunk.delta;
            let entries = &mut self.entries;
            let (decor, signs, read_only) = (&mut self.decor, &mut self.signs, &mut self.read_only);
            chunk.slots.retain(|slot| {
                let m = marker(tag, delta, slot, &entries[slot.id]);
                if remove(&m) {
                    entries.remove(slot.id);
                    drop_decor(decor, signs, slot.id);
                    read_only.remove(&slot.id);
                    removed += 1;
                    false
                } else {
                    true
                }
            });
        }
        if removed > 0 {
            let all = self.take_all();
            self.rebuild(all);
        }
        removed
    }

    /// The marker `id`, as it is now. O(1).
    pub fn get(&self, id: MarkerId) -> Option<Marker> {
        let entry = self.entries.get(self.own(id)?)?;
        let chunk = &self.chunks[entry.chunk];
        Some(marker(
            self.tag,
            chunk.delta,
            &chunk.slots[entry.index],
            entry,
        ))
    }

    /// Every marker, sorted by start (then end, then ID).
    pub fn iter(&self) -> impl Iterator<Item = Marker> + '_ {
        self.order.iter().flat_map(move |&c| {
            let chunk = &self.chunks[c];
            chunk
                .slots
                .iter()
                .map(move |s| marker(self.tag, chunk.delta, s, &self.entries[s.id]))
        })
    }

    /// Calls `f` with every marker touching `range` (`start <=
    /// range.end() && end >= range.start()`), in order of start (then
    /// end, then ID). O(chunks + markers in the chunks that touch it).
    pub fn for_each_in(&self, range: RangeInclusive<usize>, mut f: impl FnMut(Marker)) {
        let (a, b) = (*range.start(), *range.end());
        for &c in &self.order {
            let chunk = &self.chunks[c];
            let (first, max_end) = chunk.span();
            if first > b {
                break;
            }
            if max_end < a {
                continue;
            }
            for s in &chunk.slots {
                let (start, end) = (chunk.abs(s.start), chunk.abs(s.end));
                if start > b {
                    break;
                }
                if end >= a {
                    f(marker(self.tag, chunk.delta, s, &self.entries[s.id]));
                }
            }
        }
    }

    /// Maps every marker through `changes` (valid for the text they were
    /// placed in; see the module docs). A chunk no edit group touches
    /// only shifts its `delta`: O(chunks · log groups + markers in
    /// touched chunks · log groups + ops). Nothing when there are no
    /// markers or `changes` is the identity.
    pub(crate) fn map(&mut self, changes: &ChangeSet) {
        if self.entries.is_empty() || changes.is_identity() {
            return;
        }
        let mut groups = std::mem::take(&mut self.groups);
        changes.groups_into(&mut groups);
        let mut touched = std::mem::take(&mut self.touched);
        touched.clear();
        let mut emptied = false;
        for &c in &self.order {
            let chunk = &mut self.chunks[c];
            let (lo, hi) = chunk.span();
            // The first group whose closed range ends at or after `lo`.
            let i = groups.partition_point(|g| g.old + g.deleted < lo);
            if groups.get(i).is_none_or(|g| g.old > hi) {
                // Strictly between groups: the net shift of those before.
                if let Some(g) = i.checked_sub(1).map(|j| groups[j]) {
                    chunk.delta += (g.new + g.inserted) as isize - (g.old + g.deleted) as isize;
                }
                continue;
            }
            touched.push(c);
            chunk.touched = true;
            chunk.normalize();
            let mut sorted = true;
            let mut prev: Option<(usize, usize, Key)> = None;
            let entries = &mut self.entries;
            let (decor, signs, read_only) = (&mut self.decor, &mut self.signs, &mut self.read_only);
            chunk.slots.retain_mut(|slot| {
                let whole = deleted_whole(&groups, slot.start, slot.end);
                if whole && slot.flags & INVALIDATE != 0 {
                    entries.remove(slot.id);
                    drop_decor(decor, signs, slot.id);
                    read_only.remove(&slot.id);
                    return false;
                }
                let start = map_through(&groups, slot.start, slot.assoc(START_AFTER));
                let end = map_through(&groups, slot.end, slot.assoc(END_AFTER));
                slot.start = start;
                // Collapse: all its text deleted, it is empty at its start
                // (even when the deletion is replaced by new text).
                slot.end = if whole { start } else { end.max(start) };
                let key = slot.key();
                if prev.is_some_and(|p| p > key) {
                    sorted = false;
                }
                prev = Some(key);
                true
            });
            if !sorted {
                chunk.slots.sort_unstable_by_key(Slot::key);
            }
            chunk.recompute_max();
            emptied |= chunk.slots.is_empty();
        }
        self.groups = groups;
        if touched.is_empty() {
            self.touched = touched;
            return;
        }
        if emptied {
            let chunks = &mut self.chunks;
            self.order.retain(|&c| {
                if chunks[c].slots.is_empty() {
                    chunks.remove(c);
                    false
                } else {
                    true
                }
            });
        }
        // A remapped chunk may now sort past a neighbour (gravity inside
        // an edit): then rebuild the order (rare). Else reindex the
        // chunks whose slots moved.
        // Only boundaries next to a remapped chunk can have moved (the
        // others shifted together).
        let in_order = (1..self.order.len()).all(|i| {
            let (a, b) = (&self.chunks[self.order[i - 1]], &self.chunks[self.order[i]]);
            !(a.touched || b.touched) || a.last_key() <= b.first_key()
        });
        for &c in &touched {
            if let Some(chunk) = self.chunks.get_mut(c) {
                chunk.touched = false;
            }
        }
        if !in_order {
            let all = self.take_all();
            self.rebuild(all);
        } else {
            for &c in &touched {
                if self.chunks.contains_key(c) {
                    self.reindex(c, 0);
                }
            }
        }
        self.touched = touched;
    }

    /// Checks the store's own bookkeeping (tests): chunks in order and
    /// never empty or over the maximum, each chunk's `max_end` its
    /// largest end, and each entry pointing at its slot.
    #[cfg(test)]
    pub(crate) fn assert_consistent(&self) {
        let keys: Vec<(usize, usize, Key)> = self
            .order
            .iter()
            .flat_map(|&c| {
                let chunk = &self.chunks[c];
                chunk
                    .slots
                    .iter()
                    .map(move |s| (chunk.abs(s.start), chunk.abs(s.end), s.id))
            })
            .collect();
        assert!(keys.windows(2).all(|w| w[0] < w[1]), "unsorted: {keys:?}");
        assert_eq!(keys.len(), self.entries.len(), "every entry has a slot");
        assert_eq!(
            self.order.len(),
            self.chunks.len(),
            "every chunk is ordered"
        );
        for &c in &self.order {
            let chunk = &self.chunks[c];
            assert!(!chunk.slots.is_empty(), "an empty chunk");
            assert!(chunk.slots.len() <= self.max(), "an overfull chunk");
            let max = chunk.slots.iter().map(|s| s.end).max().unwrap();
            assert_eq!(chunk.max_end, max, "max_end");
            for (i, s) in chunk.slots.iter().enumerate() {
                let e = &self.entries[s.id];
                assert_eq!((e.chunk, e.index), (c, i), "entry index");
            }
        }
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
        let key = self.entries.insert(Entry {
            chunk: ChunkKey::default(),
            index: usize::MAX,
            namespace: spec.namespace,
            owner: spec.owner,
            data: spec.data,
            decoration: spec.decoration,
        });
        if spec.read_only {
            self.read_only.insert(key);
        }
        Ok(key)
    }

    /// Whether `changes` (against this store's text) changes text inside a
    /// read-only marker: deletes bytes of its range, or inserts strictly
    /// inside it. O(1) with none; else O(ops × markers met).
    pub fn blocks(&self, changes: &crate::ChangeSet) -> bool {
        use crate::changeset::Op;
        if self.read_only.is_empty() {
            return false;
        }
        let mut at = 0;
        for op in changes.ops() {
            let (from, to, inserting) = match op {
                Op::Retain(n) => {
                    at += n;
                    continue;
                }
                Op::Delete(n) => (at, at + n, false),
                Op::Insert(_) => (at, at, true),
            };
            let mut hit = false;
            self.for_each_in(from.saturating_sub(1)..=to + 1, |m| {
                if hit || m.start == m.end || !self.read_only.contains(&m.id.key) {
                    return;
                }
                hit = if inserting {
                    m.start < from && from < m.end
                } else {
                    from < m.end && to > m.start
                };
            });
            if hit {
                return true;
            }
            if let Op::Delete(n) = op {
                at += n;
            }
        }
        false
    }

    /// Whether marker `id` is read-only.
    pub fn is_read_only(&self, id: MarkerId) -> bool {
        self.own(id).is_some_and(|k| self.read_only.contains(&k))
    }

    /// Records chunk `c` and each slot's index in its entry, from `from`.
    fn reindex(&mut self, c: ChunkKey, from: usize) {
        for (i, slot) in self.chunks[c].slots.iter().enumerate().skip(from) {
            let e = &mut self.entries[slot.id];
            e.chunk = c;
            e.index = i;
        }
    }

    /// Splits the chunk at `order[at]` in two if it holds more than the
    /// maximum.
    fn split_if_full(&mut self, at: usize) {
        let c = self.order[at];
        if self.chunks[c].slots.len() <= self.max() {
            return;
        }
        let chunk = &mut self.chunks[c];
        chunk.normalize();
        let tail = chunk.slots.split_off(chunk.slots.len() / 2);
        chunk.recompute_max();
        let mut new = Chunk {
            slots: tail,
            ..Chunk::default()
        };
        new.recompute_max();
        let n = self.chunks.insert(new);
        self.order.insert(at + 1, n);
        self.reindex(n, 0);
    }

    /// Every slot, as offsets (the chunks are emptied).
    fn take_all(&mut self) -> Vec<Slot> {
        let mut all = Vec::with_capacity(self.entries.len());
        for c in self.order.drain(..) {
            let mut chunk = self.chunks.remove(c).expect("ordered chunk");
            chunk.normalize();
            all.append(&mut chunk.slots);
        }
        all
    }

    /// Sorts `all` into fresh chunks of half the maximum.
    fn rebuild(&mut self, mut all: Vec<Slot>) {
        all.sort_unstable_by_key(Slot::key);
        self.push_chunks(&all);
    }

    /// Adds `new` (sorted, each after every marker here) at the end
    /// without touching the earlier chunks: the last chunk is filled up
    /// to the maximum, the rest go into fresh chunks of half of it.
    fn append(&mut self, new: &[Slot]) {
        let mut rest = new;
        let max = self.max();
        if let Some(&c) = self.order.last() {
            let chunk = &mut self.chunks[c];
            let room = max.saturating_sub(chunk.slots.len()).min(rest.len());
            if room > 0 {
                chunk.normalize();
                let from = chunk.slots.len();
                let (head, tail) = rest.split_at(room);
                chunk.slots.extend_from_slice(head);
                chunk.max_end = head.iter().map(|s| s.end).fold(chunk.max_end, usize::max);
                self.reindex(c, from);
                rest = tail;
            }
        }
        self.push_chunks(rest);
    }

    /// Puts `sorted` (each after every marker here) into fresh chunks of
    /// half the maximum, at the end of the order.
    fn push_chunks(&mut self, sorted: &[Slot]) {
        let size = (self.max() / 2).max(1);
        for piece in sorted.chunks(size) {
            let mut chunk = Chunk {
                slots: piece.to_vec(),
                ..Chunk::default()
            };
            chunk.recompute_max();
            let c = self.chunks.insert(chunk);
            self.order.push(c);
            self.reindex(c, 0);
        }
    }
}

fn slot_for(id: Key, spec: &MarkerSpec) -> Slot {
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
        id,
        flags,
    }
}

/// Drops marker `key`'s decoration (it went), keeping the sign count.
fn drop_decor(decor: &mut std::collections::HashMap<Key, Decor>, signs: &mut usize, key: Key) {
    if let Some(old) = decor.remove(&key)
        && old.sign.is_some()
    {
        *signs -= 1;
    }
}

fn marker(tag: u64, delta: isize, slot: &Slot, entry: &Entry) -> Marker {
    Marker {
        id: MarkerId {
            store: tag,
            key: slot.id,
        },
        start: slot.start.wrapping_add_signed(delta),
        end: slot.end.wrapping_add_signed(delta),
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
