//! The branching undo tree (PLAN 2.7, Stage 5).
//!
//! Every effective commit of a [`Document`](super::Document) becomes a
//! [`Node`] holding the change set from its parent's text to its own
//! (`forward`), the reverse (`inverse`), and the committing view's
//! selection before and after. Undo, redo, and jumps commit those change
//! sets through `Document::commit`'s machinery, so revisions, the revision
//! log, and other views' selections behave as for any edit; they move the
//! head instead of recording new nodes.
//!
//! Node IDs count nodes in creation order and are distinct from revisions:
//! undo advances the revision but moves the head to an older node.
//!
//! # Grouping
//!
//! A commit recorded with [`Record::group`] set merges into the head node
//! instead of creating one when the head is the open group of the same
//! view and the pause since its last edit is at most the group pause. The
//! node's change sets are then composed: `forward = compose(forward, c)`,
//! `inverse = compose(c⁻¹, inverse)`. The group closes on a commit without
//! `group`, a selection change, a checkpoint, undo, redo, or a jump, so a
//! merge only ever extends the newest node.
//!
//! A group also ends at a size bound: a commit merges only while the bytes
//! the group's commits inserted and deleted stay within
//! [`History::group_max_bytes`]. Composition rebuilds the group's change
//! sets on every merge, so without the bound a key in an unbroken run (a
//! paste without bracketed paste, a program typing) costs time
//! proportional to everything typed before it in the run.

use std::ops::{Index, IndexMut};
use std::time::Duration;

use crate::changeset::{ChangeSet, Op};
use crate::editor::ViewId;
use crate::selection::Selection;

/// A point in time, in nanoseconds since an epoch the frontend chooses
/// (the trace's session start). Time is an input so that replaying a trace
/// groups undo steps exactly as the recorded session did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Timestamp(u64);

impl Timestamp {
    pub const ZERO: Timestamp = Timestamp(0);

    pub fn from_nanos(nanos: u64) -> Timestamp {
        Timestamp(nanos)
    }

    pub fn as_nanos(self) -> u64 {
        self.0
    }

    /// The time `d` after this one, saturating.
    pub fn saturating_add(self, d: Duration) -> Timestamp {
        Timestamp(self.0.saturating_add(nanos(d)))
    }

    /// The time `d` before this one, saturating at zero.
    pub fn saturating_sub(self, d: Duration) -> Timestamp {
        Timestamp(self.0.saturating_sub(nanos(d)))
    }
}

fn nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

/// A node of a document's history, by creation order. The root is
/// [`NodeId::ROOT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub(crate) usize);

impl NodeId {
    /// The text as opened.
    pub const ROOT: NodeId = NodeId(0);

    pub fn index(self) -> usize {
        self.0
    }
}

/// How a commit is recorded in history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Record {
    /// When the commit happened.
    pub time: Timestamp,
    /// Whether the commit may join the open undo group (typing).
    pub group: bool,
}

impl Record {
    /// A commit that starts its own undo step.
    pub fn step(time: Timestamp) -> Record {
        Record { time, group: false }
    }

    /// A typing commit, which may join the open undo group.
    pub fn typing(time: Timestamp) -> Record {
        Record { time, group: true }
    }
}

/// The undo steps of one multi-document proposal (ADR-016): undone and
/// redone together, in every document that took part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UndoGroupId(pub u64);

/// One undo step: the change from its parent's text to its own.
#[derive(Debug, Clone)]
pub struct Node {
    parent: Option<NodeId>,
    last_child: Option<NodeId>,
    depth: usize,
    forward: ChangeSet,
    inverse: ChangeSet,
    before: Selection,
    after: Selection,
    time: Timestamp,
    /// The multi-document group this step belongs to, if any.
    batch: Option<UndoGroupId>,
}

impl Node {
    /// The node this one was recorded on top of; `None` for the root.
    pub fn parent(&self) -> Option<NodeId> {
        self.parent
    }

    /// The child redo moves to: the one last created or visited.
    pub fn last_child(&self) -> Option<NodeId> {
        self.last_child
    }

    /// Distance from the root.
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// Turns the parent's text into this node's (identity for the root).
    pub fn forward(&self) -> &ChangeSet {
        &self.forward
    }

    /// Turns this node's text into the parent's (identity for the root).
    pub fn inverse(&self) -> &ChangeSet {
        &self.inverse
    }

    /// The committing view's selection before the node's first edit:
    /// restored by undo.
    pub fn before(&self) -> &Selection {
        &self.before
    }

    /// The committing view's selection after the node's last edit:
    /// restored by redo.
    pub fn after(&self) -> &Selection {
        &self.after
    }

    /// When the node's last edit happened. Never decreases in creation
    /// order.
    /// The multi-document group this step belongs to (ADR-016).
    pub fn batch(&self) -> Option<UndoGroupId> {
        self.batch
    }

    pub fn time(&self) -> Timestamp {
        self.time
    }

    /// Approximate heap bytes held by this node.
    fn heap_bytes(&self) -> usize {
        changeset_heap_bytes(&self.forward)
            + changeset_heap_bytes(&self.inverse)
            + self.before.heap_bytes()
            + self.after.heap_bytes()
    }
}

fn changeset_heap_bytes(c: &ChangeSet) -> usize {
    let strings: usize = c
        .ops()
        .iter()
        .map(|op| match op {
            Op::Insert(s) if s.is_heap_allocated() => s.capacity(),
            _ => 0,
        })
        .sum();
    c.ops_capacity() * size_of::<Op>() + strings
}

/// Nodes per storage chunk (about 60 KB).
const CHUNK: usize = 256;

/// Node storage in fixed-size chunks, indexed by creation order. Pushing
/// never moves existing nodes, so a commit's cost does not grow with the
/// history: a plain `Vec` copies every node when it doubles (measured: 2 ms
/// at 65,536 nodes, growing linearly).
#[derive(Debug, Clone)]
pub(crate) struct Nodes {
    chunks: Vec<Vec<Node>>,
    len: usize,
}

impl Nodes {
    fn new(root: Node) -> Nodes {
        let mut nodes = Nodes {
            chunks: Vec::new(),
            len: 0,
        };
        nodes.push(root);
        nodes
    }

    fn len(&self) -> usize {
        self.len
    }

    fn get(&self, i: usize) -> Option<&Node> {
        self.chunks.get(i / CHUNK)?.get(i % CHUNK)
    }

    fn push(&mut self, node: Node) {
        if self.len.is_multiple_of(CHUNK) {
            self.chunks.push(Vec::with_capacity(CHUNK));
        }
        let last = self.chunks.len() - 1;
        self.chunks[last].push(node);
        self.len += 1;
    }

    fn iter(&self) -> impl Iterator<Item = &Node> {
        self.chunks.iter().flatten()
    }

    fn last(&self) -> &Node {
        &self[self.len - 1]
    }

    /// Heap bytes of the storage itself (not of what nodes point to).
    fn storage_bytes(&self) -> usize {
        self.chunks.capacity() * size_of::<Vec<Node>>()
            + self
                .chunks
                .iter()
                .map(|c| c.capacity() * size_of::<Node>())
                .sum::<usize>()
    }
}

impl Index<usize> for Nodes {
    type Output = Node;

    fn index(&self, i: usize) -> &Node {
        &self.chunks[i / CHUNK][i % CHUNK]
    }
}

impl IndexMut<usize> for Nodes {
    fn index_mut(&mut self, i: usize) -> &mut Node {
        &mut self.chunks[i / CHUNK][i % CHUNK]
    }
}

/// A macro replay (Stage 11b-1 T6): while one runs, every commit to the
/// document merges into one node, whoever makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ReplayId(pub(crate) u64);

/// The replay merging commits into this document's history.
#[derive(Debug, Clone, Copy)]
struct Replay {
    id: ReplayId,
    /// The view of the replay's open node's first commit (its snapshot
    /// pane), while the node is open: a history move closes it, and the
    /// next commit opens another.
    snapshot: Option<ViewId>,
}

/// A document's undo tree, its head, and the open undo group.
#[derive(Debug, Clone)]
pub struct History {
    nodes: Nodes,
    head: NodeId,
    /// The view whose typing may merge into the head (always the newest
    /// node while set).
    open: Option<ViewId>,
    /// A replay's merge, owned by the replay: neither a pause, the size
    /// bound, a checkpoint nor a selection change ends it.
    replay: Option<Replay>,
    group_pause: Duration,
    /// Bytes inserted and deleted by the open group's commits.
    group_bytes: usize,
    group_max_bytes: usize,
}

/// A change to the history, computed before the text changes and applied
/// after (so a failed commit changes nothing).
#[derive(Debug)]
pub(crate) enum Plan {
    /// Record nothing; close the open group unless `keep_open`.
    Nothing { keep_open: bool },
    /// Replace the head's change sets with these compositions.
    Merge {
        forward: ChangeSet,
        inverse: ChangeSet,
        after: Selection,
        time: Timestamp,
        /// The merged commit's [`edit_bytes`].
        bytes: usize,
    },
    /// Add a child of the head and move there.
    Push {
        forward: ChangeSet,
        inverse: ChangeSet,
        before: Selection,
        after: Selection,
        time: Timestamp,
        view: ViewId,
        group: bool,
        /// The commit's [`edit_bytes`].
        bytes: usize,
    },
    /// Move the head along `path` (undo, redo, jump) to its last node.
    Move(Path),
}

/// The nodes a jump passes: `up` from the head to just below the lowest
/// common ancestor, then `down` from just below it to the target.
///
/// Invariant kept by [`History::apply`]: every ancestor of the head has
/// its `last_child` on the path to the head.
#[derive(Debug)]
pub(crate) struct Path {
    pub(crate) up: Vec<NodeId>,
    pub(crate) down: Vec<NodeId>,
    pub(crate) target: NodeId,
}

impl History {
    /// Default longest pause between two typing commits of one undo step.
    /// An option from Stage 7 (PLAN 2.11, "undo-group pause").
    pub const DEFAULT_GROUP_PAUSE: Duration = Duration::from_secs(1);

    /// Default bound on the bytes one undo group inserts and deletes
    /// (option `undo-group-max-bytes`).
    pub const DEFAULT_GROUP_MAX_BYTES: usize = 64 * 1024;

    /// A history whose root is a text of `len` bytes.
    pub(crate) fn new(len: usize) -> History {
        History {
            nodes: Nodes::new(Node {
                parent: None,
                last_child: None,
                depth: 0,
                forward: ChangeSet::identity(len),
                inverse: ChangeSet::identity(len),
                before: Selection::point(0),
                after: Selection::point(0),
                time: Timestamp::ZERO,
                batch: None,
            }),
            head: NodeId::ROOT,
            open: None,
            replay: None,
            group_pause: Self::DEFAULT_GROUP_PAUSE,
            group_bytes: 0,
            group_max_bytes: Self::DEFAULT_GROUP_MAX_BYTES,
        }
    }

    /// The node whose text the document has now.
    pub fn head(&self) -> NodeId {
        self.head
    }

    /// The number of nodes, the root included. Never zero.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Always `false`: the root is always present.
    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.0)
    }

    /// Every node, in creation order.
    pub fn nodes(&self) -> impl Iterator<Item = (NodeId, &Node)> {
        self.nodes.iter().enumerate().map(|(i, n)| (NodeId(i), n))
    }

    /// The children of `id`, in creation order. O(nodes).
    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes()
            .filter(move |(_, n)| n.parent == Some(id))
            .map(|(c, _)| c)
    }

    /// The view whose typing commits may join the head node, if any.
    pub fn open_group(&self) -> Option<ViewId> {
        self.open
    }

    pub fn group_pause(&self) -> Duration {
        self.group_pause
    }

    /// The most bytes one undo group may insert and delete; 0 turns
    /// grouping off.
    pub fn group_max_bytes(&self) -> usize {
        self.group_max_bytes
    }

    /// The node `steps` before the head in creation order (Vim's
    /// `:earlier`), clamped to the root.
    pub fn earlier(&self, steps: usize) -> NodeId {
        NodeId(self.head.0.saturating_sub(steps))
    }

    /// The node `steps` after the head in creation order (`:later`),
    /// clamped to the newest node.
    pub fn later(&self, steps: usize) -> NodeId {
        NodeId(self.head.0.saturating_add(steps).min(self.nodes.len() - 1))
    }

    /// The newest node whose time is at most `time`, or the root. Node
    /// times never decrease in creation order, so this is a binary search.
    pub fn at_time(&self, time: Timestamp) -> NodeId {
        // The first node with a later time.
        let (mut lo, mut hi) = (0, self.nodes.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.nodes[mid].time <= time {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        NodeId(lo.saturating_sub(1))
    }

    /// The time of the newest node: the latest time history has seen.
    pub fn latest_time(&self) -> Timestamp {
        self.nodes.last().time
    }

    /// Approximate heap bytes held by the history (node storage, change
    /// sets, selections). For measurement and future caps.
    pub fn heap_bytes(&self) -> usize {
        self.nodes.storage_bytes() + self.nodes.iter().map(Node::heap_bytes).sum::<usize>()
    }

    pub(crate) fn set_group_pause(&mut self, pause: Duration) {
        self.group_pause = pause;
    }

    pub(crate) fn set_group_max_bytes(&mut self, max: usize) {
        self.group_max_bytes = max;
    }

    /// Closes the open undo group: the next commit starts a new node. A
    /// replay's merge stays open (it ends with the replay or a history
    /// move).
    pub(crate) fn close_group(&mut self) {
        self.open = None;
    }

    /// Starts merging every commit into one node per open stretch, until
    /// [`end_replay`](Self::end_replay). The node opens at the next
    /// commit, whose view becomes its snapshot pane.
    pub(crate) fn begin_replay(&mut self, id: ReplayId) {
        if self.replay.is_none_or(|r| r.id != id) {
            self.open = None;
            self.replay = Some(Replay { id, snapshot: None });
        }
    }

    /// The snapshot pane of `id`'s open node, if one is open.
    pub(crate) fn replay_snapshot(&self, id: ReplayId) -> Option<ViewId> {
        self.replay.filter(|r| r.id == id).and_then(|r| r.snapshot)
    }

    /// Ends replay `id`'s merge. `after`: the snapshot pane's selection
    /// now, if it is still open, for the node's `after`; otherwise the node
    /// keeps the one mapped through its later commits.
    pub(crate) fn end_replay(&mut self, id: ReplayId, after: Option<Selection>) {
        let Some(replay) = self.replay.filter(|r| r.id == id) else {
            return;
        };
        if replay.snapshot.is_some()
            && let Some(after) = after
        {
            self.nodes[self.head.0].after = after;
        }
        self.replay = None;
    }

    /// The snapshot pane of the replay node open now, if any.
    pub(crate) fn open_replay_snapshot(&self) -> Option<ViewId> {
        self.replay.and_then(|r| r.snapshot)
    }

    /// Whether a replay's node is open (commits merge into the head).
    fn replay_open(&self) -> bool {
        self.replay.is_some_and(|r| r.snapshot.is_some())
    }

    /// Puts the head node in group `batch` if it is a node newer than
    /// the first `len` (one just recorded). Whether it was.
    pub(crate) fn tag_new_head(&mut self, len: usize, batch: UndoGroupId) -> bool {
        if self.head.0 < len {
            return false;
        }
        let head = self.head.0;
        self.nodes[head].batch = Some(batch);
        true
    }

    pub(crate) fn head_node(&self) -> &Node {
        &self.nodes[self.head.0]
    }

    pub(crate) fn node_store(&self) -> &Nodes {
        &self.nodes
    }

    /// Whether a commit from `view` recorded as `record` merges into the
    /// head node.
    ///
    /// Invariant: while a group is open the head is the newest node (every
    /// move closes the group), so a merge never rewrites a node with
    /// children.
    ///
    /// `bytes` is the commit's [`edit_bytes`]: the merge must keep the
    /// group within the size bound.
    pub(crate) fn merges(&self, view: ViewId, record: Record, bytes: usize) -> bool {
        debug_assert!(self.open.is_none() || self.head.0 == self.nodes.len() - 1);
        debug_assert!(!self.replay_open() || self.head.0 == self.nodes.len() - 1);
        // During a replay only its own node merges (whatever the view,
        // pause or size); a typing group from before it does not.
        if self.replay.is_some() {
            return self.replay_open();
        }
        let head = self.head_node();
        record.group
            && self.open == Some(view)
            && self.clamp(record.time).0 - head.time.0 <= nanos(self.group_pause)
            && self.group_bytes.saturating_add(bytes) <= self.group_max_bytes
    }

    /// `time`, raised to the newest node's time so times never decrease.
    pub(crate) fn clamp(&self, time: Timestamp) -> Timestamp {
        time.max(self.latest_time())
    }

    /// The path from the head to `target` (which must exist).
    pub(crate) fn path_to(&self, target: NodeId) -> Path {
        let (mut a, mut b) = (self.head, target);
        let mut up = Vec::new();
        let mut down = Vec::new();
        while self.nodes[a.0].depth > self.nodes[b.0].depth {
            up.push(a);
            a = self.parent_of(a);
        }
        while self.nodes[b.0].depth > self.nodes[a.0].depth {
            down.push(b);
            b = self.parent_of(b);
        }
        while a != b {
            up.push(a);
            down.push(b);
            a = self.parent_of(a);
            b = self.parent_of(b);
        }
        down.reverse();
        Path { up, down, target }
    }

    fn parent_of(&self, id: NodeId) -> NodeId {
        // Only the root has no parent, and it has depth 0, so the loops in
        // `path_to` never ask for its parent.
        self.nodes[id.0].parent.unwrap_or(NodeId::ROOT)
    }

    /// Applies a plan computed before the commit's text change.
    pub(crate) fn apply(&mut self, plan: Plan) {
        match plan {
            Plan::Nothing { keep_open } => {
                // An identity commit does not end a replay's merge.
                if !keep_open {
                    self.open = None;
                }
            }
            Plan::Merge {
                forward,
                inverse,
                after,
                time,
                bytes,
            } => {
                self.group_bytes = self.group_bytes.saturating_add(bytes);
                let head = &mut self.nodes[self.head.0];
                head.forward = forward;
                head.inverse = inverse;
                head.after = after;
                head.time = time;
            }
            Plan::Push {
                forward,
                inverse,
                before,
                after,
                time,
                view,
                group,
                bytes,
            } => {
                self.group_bytes = bytes;
                let id = NodeId(self.nodes.len());
                let parent = self.head;
                let depth = self.nodes[parent.0].depth + 1;
                self.nodes.push(Node {
                    parent: Some(parent),
                    last_child: None,
                    depth,
                    forward,
                    inverse,
                    before,
                    after,
                    time,
                    batch: None,
                });
                self.nodes[parent.0].last_child = Some(id);
                self.head = id;
                match &mut self.replay {
                    // A replay's node: its first commit's view is the
                    // snapshot pane.
                    Some(replay) => {
                        replay.snapshot = Some(view);
                        self.open = None;
                    }
                    None => self.open = group.then_some(view),
                }
            }
            Plan::Move(path) => {
                // Moving up needs no update: every ancestor of the head
                // already has its `last_child` on the path to the head
                // (set when the child was created or moved down into), so
                // redo after undo returns to the node just left.
                for &d in &path.down {
                    let parent = self.parent_of(d);
                    self.nodes[parent.0].last_child = Some(d);
                }
                self.head = path.target;
                self.open = None;
                // An undo, redo or jump in a macro ends its step; later
                // commits open another (DECISIONS 078).
                if let Some(replay) = &mut self.replay {
                    replay.snapshot = None;
                }
            }
        }
    }
}

/// Bytes `changes` inserts and deletes: what merging it adds to an undo
/// group's change sets.
pub(crate) fn edit_bytes(changes: &ChangeSet) -> usize {
    changes
        .ops()
        .iter()
        .map(|op| match op {
            Op::Retain(_) => 0,
            Op::Delete(n) => *n,
            Op::Insert(s) => s.len(),
        })
        .sum()
}
