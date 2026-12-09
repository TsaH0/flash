//! Event hooks (PLAN Stage 7): owned subscriptions to what happens in the
//! editor, delivered in batches.
//!
//! The editor queues events as documents, selections, modes, and views
//! change, and delivers them when the outermost [`Editor::handle`] or
//! [`Editor::run`] returns (or on [`Editor::flush_events`] after direct
//! API calls). Each subscriber gets the whole batch, once, if it holds any
//! kind it asked for. Only kinds some subscriber wants are queued at all,
//! so an edit costs nothing here while nobody listens for edits. Events
//! raised by subscribers are delivered in
//! further rounds, at most [`MAX_ROUNDS`]; the rest are dropped and the
//! message says so, so hooks cannot recurse without bound.
//!
//! Subscribers are called in subscription order. A batch goes to the
//! subscribers live when it starts: one unsubscribed during it gets
//! nothing more, one subscribed during it waits for the next batch, and
//! delivery scans live subscribers only, however many came and went
//! (DECISIONS 123).
//!
//! Text changes report the document (`DocumentChanged`); every view of it
//! had its selection mapped. `SelectionChanged` names the view whose
//! selection a command set.

use std::fmt;
use std::sync::Arc;

use super::owner::{Owner, OwnerError};
use super::slots::{SlotKey, Slots};
use super::{DocumentId, Editor, Effects, ViewId};
use crate::document::Revision;

#[cfg(test)]
mod tests;

/// Rounds of delivery per outermost call.
pub const MAX_ROUNDS: usize = 8;

/// Something that happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EditorEvent {
    /// `doc`'s text went from revision `from` to `to`.
    DocumentChanged {
        doc: DocumentId,
        from: Revision,
        to: Revision,
    },
    /// A command set `view`'s selection.
    SelectionChanged {
        view: ViewId,
    },
    /// `view` changed mode (mode IDs as in [`super::ModeId`]).
    ModeChanged {
        view: ViewId,
        from: super::ModeId,
        to: super::ModeId,
    },
    ViewOpened {
        view: ViewId,
    },
    ViewClosed {
        view: ViewId,
    },
    /// A document was opened or closed (Stage 13a-2).
    BufferOpened {
        doc: DocumentId,
    },
    BufferClosed {
        doc: DocumentId,
    },
    /// A document was saved to its path.
    Saved {
        doc: DocumentId,
    },
    /// The terminal gained or lost the focus.
    FocusGained,
    FocusLost,
    /// The screen's new size.
    Resized {
        width: u16,
        height: u16,
    },
    /// `view` shows lines `first..=last` (at most; the last may be cut)
    /// of its document, newly scrolled, resized or edited (Stage 13c).
    Visible {
        view: ViewId,
        first: usize,
        last: usize,
    },
    /// A key sequence has been pending for `which-key-ms` (`active`), was
    /// extended while shown (`active`), or ended (not `active`; Stage
    /// 13c). `Editor::pending_keys` says what it is.
    Pending {
        active: bool,
    },
    /// A plugin's event (`ed:emit`, Stage 13c): its name and data are
    /// [`Editor::plugin_event`]'s, kept until the operation ends.
    Plugin {
        id: u64,
    },
    /// `doc`'s diagnostics changed: a server's batch replaced them, or
    /// they were cleared (Stage 13e review).
    DiagnosticsChanged {
        doc: DocumentId,
    },
    /// The focus moved to `view` (DECISIONS 174): a pane chosen, shown
    /// from the buffer picker, opened, or focused again after a close.
    ViewFocused {
        view: ViewId,
    },
}

impl EditorEvent {
    pub fn kind(&self) -> EventKinds {
        match self {
            EditorEvent::DocumentChanged { .. } => EventKinds::DOCUMENT,
            EditorEvent::SelectionChanged { .. } => EventKinds::SELECTION,
            EditorEvent::ModeChanged { .. } => EventKinds::MODE,
            EditorEvent::ViewOpened { .. } | EditorEvent::ViewClosed { .. } => EventKinds::VIEW,
            EditorEvent::BufferOpened { .. } | EditorEvent::BufferClosed { .. } => {
                EventKinds::BUFFER
            }
            EditorEvent::Saved { .. } => EventKinds::SAVE,
            EditorEvent::FocusGained | EditorEvent::FocusLost => EventKinds::FOCUS,
            EditorEvent::Resized { .. } => EventKinds::RESIZE,
            EditorEvent::Visible { .. } => EventKinds::VISIBLE,
            EditorEvent::Pending { .. } => EventKinds::PENDING,
            EditorEvent::Plugin { .. } => EventKinds::PLUGIN,
            EditorEvent::DiagnosticsChanged { .. } => EventKinds::DIAGNOSTICS,
            EditorEvent::ViewFocused { .. } => EventKinds::VIEW_FOCUS,
        }
    }
}

/// Plugin events one operation may send, at most.
pub const MAX_PLUGIN_EVENTS: usize = 1024;

/// A set of event kinds a subscriber wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EventKinds(u16);

impl EventKinds {
    pub const DOCUMENT: EventKinds = EventKinds(1);
    pub const SELECTION: EventKinds = EventKinds(2);
    pub const MODE: EventKinds = EventKinds(4);
    pub const VIEW: EventKinds = EventKinds(8);
    /// Documents opened and closed (Stage 13a-2).
    pub const BUFFER: EventKinds = EventKinds(16);
    pub const SAVE: EventKinds = EventKinds(32);
    pub const FOCUS: EventKinds = EventKinds(64);
    pub const RESIZE: EventKinds = EventKinds(128);
    /// A view's lines on screen or its document's revision changed
    /// (Stage 13c): for decorating what is shown. Not in [`ALL`]: asked
    /// for by name only, being frequent and only for decorating.
    ///
    /// [`ALL`]: EventKinds::ALL
    pub const VISIBLE: EventKinds = EventKinds(256);
    /// A pending key sequence to show, or its end (Stage 13c). Not in
    /// [`ALL`](EventKinds::ALL): asked for by name.
    pub const PENDING: EventKinds = EventKinds(512);
    /// Plugins' own events (Stage 13c). Not in [`ALL`](EventKinds::ALL).
    pub const PLUGIN: EventKinds = EventKinds(1024);
    /// A document's diagnostics changed (Stage 13e review). Not in
    /// [`ALL`](EventKinds::ALL): asked for by name.
    pub const DIAGNOSTICS: EventKinds = EventKinds(2048);
    /// The focus moved to another view (DECISIONS 174). Not in
    /// [`ALL`](EventKinds::ALL): asked for by name.
    pub const VIEW_FOCUS: EventKinds = EventKinds(4096);
    /// Every kind but [`VISIBLE`](EventKinds::VISIBLE).
    pub const ALL: EventKinds = EventKinds(255);
    pub const NONE: EventKinds = EventKinds(0);

    pub fn contains(self, other: EventKinds) -> bool {
        self.0 & other.0 == other.0
    }

    pub(crate) fn intersects(self, other: EventKinds) -> bool {
        self.0 & other.0 != 0
    }
}

impl std::ops::BitOr for EventKinds {
    type Output = EventKinds;
    fn bitor(self, rhs: EventKinds) -> EventKinds {
        EventKinds(self.0 | rhs.0)
    }
}

/// A subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HookId(pub(crate) SlotKey);

/// A subscriber's body: the batch, and what it changed.
pub type HookFn = dyn Fn(&mut Editor, &[EditorEvent]) -> Effects;

/// Which events a subscriber gets, matched in Rust before it is called
/// (Stage 13a-1): every field set must match; none set matches all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookFilter {
    /// The event's document: its own, or its view's.
    pub doc: Option<DocumentId>,
    /// The event's view (a document change has none, and never matches).
    pub view: Option<ViewId>,
    /// The mode of the event's view (else of the focused view) at
    /// delivery.
    pub mode: Option<super::ModeId>,
    /// The language of the event's document at delivery.
    pub language: Option<String>,
    /// A plugin event's name (Stage 13c): only those events match.
    pub name: Option<String>,
}

impl HookFilter {
    fn is_all(&self) -> bool {
        *self == HookFilter::default()
    }
}

#[derive(Clone)]
struct Sub {
    owner: Owner,
    kinds: EventKinds,
    filter: HookFilter,
    run: Arc<HookFn>,
}

/// The subscriptions, the queued events, and the delivery depth.
#[derive(Clone, Default)]
pub(crate) struct Hooks {
    subs: Slots<Sub>,
    /// Live subscriptions in subscription order.
    order: Vec<HookId>,
    /// `order` as a batch started: reused, so delivery does not allocate.
    scratch: Vec<HookId>,
    /// Subscriptions looked at by the last batch (tests: bounded by the
    /// live count).
    pub(crate) scanned: usize,
    pub(crate) queue: Vec<EditorEvent>,
    /// Nesting of `handle`/`run`; delivery happens when it returns to 0.
    pub(crate) depth: u32,
    /// The kinds some live subscriber wants: only these are queued.
    wanted: EventKinds,
    /// Outermost deliveries so far, and whether one is under way: hooks
    /// share one budget per dispatch (owner review of 12c).
    dispatches: u64,
    dispatching: bool,
    /// Plugin events' names and data, by ID, until the operation ends.
    payloads: Vec<(u64, Arc<str>, Arc<serde_json::Value>)>,
    /// Plugin events for one owner's hooks only (ADR-020), by ID.
    scoped: Vec<(u64, Owner)>,
    next_payload: u64,
    /// Delivery rounds so far: a round's subscribers see the same batch.
    rounds: u64,
    /// What each view showed when its last `Visible` was sent (Stage 13c).
    visible: rustc_hash::FxHashMap<ViewId, (usize, usize, crate::document::Revision)>,
}

impl fmt::Debug for Hooks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hooks")
            .field("subscribers", &self.subs.len())
            .field("queued", &self.queue.len())
            .finish()
    }
}

impl Hooks {
    pub(crate) fn remove_owner(&mut self, owner: Owner) {
        let subs = &mut self.subs;
        self.order.retain(|&id| {
            let theirs = subs.get(id.0).is_some_and(|s| s.owner == owner);
            if theirs {
                subs.remove(id.0);
            }
            !theirs
        });
        self.recompute_wanted();
    }

    fn recompute_wanted(&mut self) {
        self.wanted = self
            .subs
            .iter()
            .fold(EventKinds::NONE, |k, (_, s)| k | s.kinds);
    }

    /// Live subscriptions.
    #[cfg(test)]
    pub(crate) fn live(&self) -> usize {
        self.subs.len()
    }

    /// Slots in use or free (bounded by the most subscriptions live at
    /// once).
    pub(crate) fn capacity(&self) -> usize {
        self.subs.capacity()
    }
}

impl Editor {
    /// Whether some hook wants events of `kinds`.
    pub(crate) fn hooks_want(&self, kinds: EventKinds) -> bool {
        self.hooks.wanted.intersects(kinds)
    }

    /// Subscribes `run` to batches holding any of `kinds`, after every
    /// live subscriber. A removed owner subscribes nothing.
    pub fn subscribe(
        &mut self,
        kinds: EventKinds,
        owner: Owner,
        run: impl Fn(&mut Editor, &[EditorEvent]) -> Effects + 'static,
    ) -> Result<HookId, OwnerError> {
        self.subscribe_filtered(kinds, HookFilter::default(), owner, run)
    }

    /// [`subscribe`](Self::subscribe) to the events `filter` matches: a
    /// batch with none is not delivered, and one with some is delivered
    /// with only those (Stage 13a-1).
    pub fn subscribe_filtered(
        &mut self,
        kinds: EventKinds,
        filter: HookFilter,
        owner: Owner,
        run: impl Fn(&mut Editor, &[EditorEvent]) -> Effects + 'static,
    ) -> Result<HookId, OwnerError> {
        self.owners.check(owner)?;
        let id = HookId(
            self.hooks
                .subs
                .insert(Sub {
                    owner,
                    kinds,
                    filter,
                    run: Arc::new(run),
                })
                .ok_or(OwnerError::Exhausted)?,
        );
        self.hooks.order.push(id);
        self.hooks.wanted = self.hooks.wanted | kinds;
        // A new `visible` subscriber is told what every view shows at the
        // next delivery, not only views that move after it subscribed
        // (review of 13e: a plugin loaded after another one wanting the
        // kind saw nothing until a scroll).
        if kinds.contains(EventKinds::VISIBLE) {
            self.hooks.visible.clear();
        }
        Ok(id)
    }

    /// [`unsubscribe`](Self::unsubscribe) if `owner` subscribed `id`
    /// (Stage 14: a plugin's `ed:off`, Emacs's `remove-hook`).
    pub fn unsubscribe_as(&mut self, owner: Owner, id: HookId) -> bool {
        if self.hooks.subs.get(id.0).is_none_or(|s| s.owner != owner) {
            return false;
        }
        self.unsubscribe(id)
    }

    /// Ends a subscription. `false` if it was not live. O(live).
    pub fn unsubscribe(&mut self, id: HookId) -> bool {
        if self.hooks.subs.remove(id.0).is_none() {
            return false;
        }
        self.hooks.order.retain(|&h| h != id);
        self.hooks.recompute_wanted();
        true
    }

    /// Queues `event` if some subscriber wants its kind. O(1).
    pub(crate) fn emit(&mut self, event: EditorEvent) {
        if self.hooks.wanted.intersects(event.kind()) {
            self.hooks.queue.push(event);
        }
    }

    /// Queues the events of a text change of `doc` (if its revision moved)
    /// made through `view`, whose selection was set.
    pub(crate) fn emit_change(
        &mut self,
        view: ViewId,
        doc: DocumentId,
        from: Revision,
        to: Revision,
        selection: bool,
    ) {
        if from != to {
            // A first line that names a language (a shebang) is detected
            // as it is typed (Stage 10b).
            self.redetect_after(doc, from, to);
            self.emit(EditorEvent::DocumentChanged { doc, from, to });
        }
        if selection || from != to {
            self.emit(EditorEvent::SelectionChanged { view });
        }
    }

    /// Delivers the queued events now (after direct API calls; `handle`
    /// and `run` deliver on their own), then brings every view on screen
    /// up to date with its document: this is the outermost boundary of
    /// every operation, after anything a subscriber edited (Stage 7c
    /// follow-up review F1). Returns what subscribers changed.
    pub fn flush_events(&mut self) -> Effects {
        // A shown key sequence extended or ended (Stage 13c).
        self.note_pending_keys();
        // Multibuffers and their sources in step (ADR-018), before and
        // after subscribers, who may edit either.
        let excerpts = self.sync_multibuffers();
        let mut fx = self.deliver_queued();
        if self.sync_multibuffers() {
            fx = fx.or(self.deliver_queued());
            fx.text = true;
        }
        fx.text |= excerpts;
        fx.scroll |= self.sync_visible();
        // What is on screen, for hooks that decorate it (Stage 13c): one
        // more round, only if some hook wants it and a view changed.
        if self.hooks.wanted.intersects(EventKinds::VISIBLE) && self.note_visible() {
            fx = fx.or(self.deliver_queued());
            fx.scroll |= self.sync_visible();
        }
        // Status-line segments whose view, revision or mode moved (13c).
        fx.message |= self.refresh_segments();
        // Plugin events are delivered: their data goes.
        if self.hooks.queue.is_empty() && !self.hooks.dispatching {
            self.hooks.payloads.clear();
            self.hooks.scoped.clear();
        }
        fx
    }

    /// Sends plugin event `name` with `data` to the hooks that want it
    /// (Stage 13c), delivered at the end of the operation; `false` past
    /// [`MAX_PLUGIN_EVENTS`] in one operation (none is sent).
    pub fn emit_plugin_event(&mut self, name: &str, data: serde_json::Value) -> bool {
        if !self.hooks.wanted.intersects(EventKinds::PLUGIN) {
            return true;
        }
        if self.hooks.payloads.len() >= MAX_PLUGIN_EVENTS {
            return false;
        }
        self.hooks.next_payload += 1;
        let id = self.hooks.next_payload;
        self.hooks.payloads.push((id, name.into(), Arc::new(data)));
        self.emit(EditorEvent::Plugin { id });
        true
    }

    /// Sends plugin event `name` with `data` to `owner`'s hooks only
    /// (ADR-020: a surface's events are its owner's); as
    /// [`emit_plugin_event`](Self::emit_plugin_event) otherwise.
    pub fn emit_plugin_event_to(
        &mut self,
        owner: Owner,
        name: &str,
        data: serde_json::Value,
    ) -> bool {
        if !self.hooks.wanted.intersects(EventKinds::PLUGIN) {
            return true;
        }
        if self.hooks.payloads.len() >= MAX_PLUGIN_EVENTS {
            return false;
        }
        self.hooks.next_payload += 1;
        let id = self.hooks.next_payload;
        self.hooks.payloads.push((id, name.into(), Arc::new(data)));
        self.hooks.scoped.push((id, owner));
        self.emit(EditorEvent::Plugin { id });
        true
    }

    /// Whether `owner`'s hooks get `event`: all but another owner's
    /// scoped plugin events.
    fn delivered_to(&self, event: &EditorEvent, owner: Owner) -> bool {
        match event {
            EditorEvent::Plugin { id } => self
                .hooks
                .scoped
                .iter()
                .find(|(i, _)| i == id)
                .is_none_or(|(_, o)| *o == owner),
            _ => true,
        }
    }

    /// Plugin event `id`'s name and data, while its operation lasts.
    pub fn plugin_event(&self, id: u64) -> Option<(&str, &serde_json::Value)> {
        let i = self
            .hooks
            .payloads
            .binary_search_by_key(&id, |(i, _, _)| *i)
            .ok()?;
        let (_, name, data) = &self.hooks.payloads[i];
        Some((name, data))
    }

    /// Queues a `Visible` event for each view on screen whose lines or
    /// document revision changed since its last; whether it queued any.
    /// O(views on screen).
    fn note_visible(&mut self) -> bool {
        let shown: Vec<ViewId> = self
            .tiles()
            .iter()
            .map(|&(v, _)| v)
            .chain(self.panel_panes().iter().map(|&(v, _)| v))
            .collect();
        let mut any = false;
        for view in shown {
            let Some((v, doc)) = self.view_document(view) else {
                continue;
            };
            let lines = doc.text().line_count();
            let first = v.top().min(lines.saturating_sub(1));
            let last = (v.top() + usize::from(v.size().1).max(1))
                .min(lines)
                .saturating_sub(1)
                .max(first);
            let now = (first, last, doc.revision());
            if self.hooks.visible.get(&view) != Some(&now) {
                self.hooks.visible.insert(view, now);
                self.emit(EditorEvent::Visible { view, first, last });
                any = true;
            }
        }
        // Closed views' entries go once they pile up.
        if self.hooks.visible.len() > 2 * self.views.len() + 16 {
            let views = &self.views;
            self.hooks.visible.retain(|v, _| views.contains_key(*v));
        }
        any
    }

    /// The bounded delivery rounds of [`flush_events`](Self::flush_events).
    fn deliver_queued(&mut self) -> Effects {
        if self.hooks.queue.is_empty() {
            return Effects::default();
        }
        // A subscriber's own flush is part of the dispatch it runs in.
        if self.hooks.dispatching {
            return self.deliver_rounds();
        }
        self.hooks.dispatching = true;
        self.hooks.dispatches += 1;
        let fx = self.deliver_rounds();
        self.hooks.dispatching = false;
        fx
    }

    /// Whether `event` is one `filter` matches, now.
    fn event_matches(&self, event: &EditorEvent, filter: &HookFilter) -> bool {
        let view = match *event {
            EditorEvent::SelectionChanged { view }
            | EditorEvent::ModeChanged { view, .. }
            | EditorEvent::ViewOpened { view }
            | EditorEvent::ViewClosed { view }
            | EditorEvent::ViewFocused { view }
            | EditorEvent::Visible { view, .. } => Some(view),
            _ => None,
        };
        let doc = match *event {
            EditorEvent::DocumentChanged { doc, .. }
            | EditorEvent::BufferOpened { doc }
            | EditorEvent::BufferClosed { doc }
            | EditorEvent::Saved { doc }
            | EditorEvent::DiagnosticsChanged { doc } => Some(doc),
            _ => view.and_then(|v| self.views.get(v)).map(|v| v.doc),
        };
        if let Some(name) = &filter.name {
            let EditorEvent::Plugin { id } = *event else {
                return false;
            };
            if self
                .plugin_event(id)
                .is_none_or(|(n, _)| n != name.as_str())
            {
                return false;
            }
        }
        if filter.view.is_some() && filter.view != view {
            return false;
        }
        if filter.doc.is_some() && filter.doc != doc {
            return false;
        }
        if let Some(mode) = filter.mode {
            let shown = view.or(self.focus).and_then(|v| self.views.get(v));
            if shown.is_none_or(|v| v.mode != mode) {
                return false;
            }
        }
        if let Some(language) = &filter.language
            && doc.and_then(|d| self.language_name(d)) != Some(language.as_str())
        {
            return false;
        }
        true
    }

    /// The delivery round under way, or the last one: hooks of one round
    /// are given the same events (filtered per hook), so a frontend may
    /// build what it hands them once per round (Stage 13a-1).
    pub fn delivery_round(&self) -> u64 {
        self.hooks.rounds
    }

    /// The dispatch under way, or the last one: which delivery a hook is
    /// called for, so hooks on one event share one budget.
    pub fn dispatch_id(&self) -> u64 {
        self.hooks.dispatches
    }

    fn deliver_rounds(&mut self) -> Effects {
        let mut fx = Effects::default();
        for _ in 0..MAX_ROUNDS {
            if self.hooks.queue.is_empty() {
                return fx;
            }
            let batch = std::mem::take(&mut self.hooks.queue);
            self.hooks.rounds += 1;
            let kinds = batch.iter().fold(EventKinds::NONE, |k, e| k | e.kind());
            // The subscribers live now, in order; a nested delivery (a
            // subscriber calling `flush_events`) gets its own list.
            let mut subscribers = std::mem::take(&mut self.hooks.scratch);
            subscribers.clear();
            subscribers.extend_from_slice(&self.hooks.order);
            self.hooks.scanned = subscribers.len();
            for &id in &subscribers {
                // Unsubscribed by an earlier subscriber: its key is stale.
                let (body, filter, owner) = match self.hooks.subs.get(id.0) {
                    Some(s) if s.kinds.intersects(kinds) => {
                        let filter = (!s.filter.is_all()).then(|| s.filter.clone());
                        (Arc::clone(&s.run), filter, s.owner)
                    }
                    _ => continue,
                };
                let scoped = !self.hooks.scoped.is_empty();
                let matched: Vec<EditorEvent>;
                let events: &[EditorEvent] = match &filter {
                    None if !scoped => &batch,
                    _ => {
                        matched = batch
                            .iter()
                            .filter(|e| {
                                (!scoped || self.delivered_to(e, owner))
                                    && filter.as_ref().is_none_or(|f| self.event_matches(e, f))
                            })
                            .copied()
                            .collect();
                        if matched.is_empty() {
                            continue;
                        }
                        &matched
                    }
                };
                // Nested `handle`/`run` calls from a subscriber queue
                // their events for the next round instead of delivering.
                self.hooks.depth += 1;
                fx = fx.or(body(self, events));
                self.hooks.depth -= 1;
            }
            self.hooks.scratch = subscribers;
            // Reuse the batch's storage when nothing new was queued.
            if self.hooks.queue.is_empty() {
                let mut batch = batch;
                batch.clear();
                self.hooks.queue = batch;
            }
        }
        if !self.hooks.queue.is_empty() {
            let dropped = self.hooks.queue.len();
            self.hooks.queue.clear();
            fx = fx.or(self.notify(format_args!(
                "hooks: {dropped} events dropped after {MAX_ROUNDS} rounds"
            )));
        }
        fx
    }

    /// Runs `f` as an outermost-or-nested call: events are delivered when
    /// the outermost one returns.
    pub(crate) fn delivering(&mut self, f: impl FnOnce(&mut Editor) -> Effects) -> Effects {
        self.hooks.depth += 1;
        let fx = f(self);
        self.hooks.depth -= 1;
        if self.hooks.depth == 0 {
            fx.or(self.flush_events())
        } else {
            fx
        }
    }
}
