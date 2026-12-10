//! Session clients (ADR-022): several frontends attached to one editor.
//!
//! An editor starts with one client and no client table: every accessor
//! reads the editor's own fields and [`Editor::acting_client`] is
//! [`ClientId::HOME`]. The first [`Editor::attach_client`] makes the
//! table. From then on the editor's client-scoped fields (focus, screen
//! size, prompt, popup, pickers, the key sequence being typed, the count,
//! jump labels, …) are the *active* client's, and every other client's
//! are held in the table. [`Editor::switch_client`] exchanges them, so
//! the rest of the core reads and writes plain fields: the cost of
//! clients is paid on a switch, never per access.
//!
//! A [`ClientMode::Following`] client shares the session's tile layout
//! (splits, which view each tile shows). A [`ClientMode::Independent`]
//! client has a tiling of its own, made at attach of new views of the
//! same documents: its scrolling, cursors and splits are its own, while
//! the text, undo history, markers and folds are the documents', shared.
//! Floats opened while a client acts are that client's (a picker or a
//! float on one client is not drawn on another); docks are shared.

use std::mem;
use std::num::NonZeroUsize;

use serde::{Deserialize, Serialize};

use super::keymap::KeyState;
use super::tiles::Tiling;
use super::{
    Editor, EditorEvent, PanelId, PanelKind, ViewId, auto_completion, labels, occurrence,
    pending_input, pending_keys, picker, plugin_pick,
};

/// A session client's id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ClientId(pub u64);

impl ClientId {
    /// The client an editor starts with: a single-client editor's only
    /// one, and a session's own (the one no frontend is attached to).
    pub const HOME: ClientId = ClientId(0);
}

/// How a client lays out the session's views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientMode {
    /// The session's tiles: a split on one following client is a split
    /// on every one.
    #[default]
    Following,
    /// Tiles of its own, over views of its own.
    Independent,
}

/// The client-scoped part of the editor, for a client not active now.
#[derive(Debug, Clone, Default)]
struct ClientState {
    focus: Option<ViewId>,
    screen: (u16, u16),
    prompt: Option<super::Prompt>,
    popup: Option<crate::lsp::Popup>,
    picker: Option<crate::picker::Picker>,
    last_picker: Option<crate::picker::Picker>,
    picker_accept_owed: Option<(crate::picker::PickerId, picker::Accept, super::Owner)>,
    plugin_pick: Option<plugin_pick::PluginPick>,
    count: Option<NonZeroUsize>,
    selected_register: Option<char>,
    pending_input: Option<pending_input::PendingInput>,
    labels: Option<labels::JumpLabels>,
    auto_completion: Option<auto_completion::AutoCompletion>,
    which_key: pending_keys::WhichKey,
    occurrence: Option<occurrence::Occurrence>,
    focused_surface: Option<PanelId>,
    focus_after_close: Option<ViewId>,
    keys: KeyState,
    /// An independent client's tiles (a following one's are the
    /// session's).
    tiling: Tiling,
}

#[derive(Debug, Clone)]
struct Client {
    id: ClientId,
    mode: ClientMode,
    state: ClientState,
}

/// The client table (present once a client attached).
#[derive(Debug, Clone)]
pub(crate) struct Clients {
    active: ClientId,
    active_mode: ClientMode,
    next: u64,
    /// The clients not active now.
    parked: Vec<Client>,
    /// The session's tiling while an independent client is active (else
    /// the editor's own field holds it, and this is empty).
    session_tiling: Tiling,
}

/// Why a client could not be attached, switched to or detached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientError {
    /// No client has this id.
    NoSuchClient(ClientId),
    /// The home client stays as long as the editor.
    Home,
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::NoSuchClient(id) => write!(f, "no client {}", id.0),
            ClientError::Home => f.write_str("the home client cannot detach"),
        }
    }
}

impl std::error::Error for ClientError {}

impl Editor {
    /// The client whose input or command is being handled: the active
    /// client ([`ClientId::HOME`] in a single-client editor).
    pub fn acting_client(&self) -> ClientId {
        self.clients.as_ref().map_or(ClientId::HOME, |c| c.active)
    }

    /// The active client's mode.
    pub fn client_mode(&self) -> ClientMode {
        self.clients
            .as_ref()
            .map_or(ClientMode::Following, |c| c.active_mode)
    }

    /// Every client, the active one first.
    pub fn client_ids(&self) -> Vec<ClientId> {
        match &self.clients {
            None => vec![ClientId::HOME],
            Some(c) => std::iter::once(c.active)
                .chain(c.parked.iter().map(|p| p.id))
                .collect(),
        }
    }

    /// Whether client `id` is attached (the home client always is).
    pub fn has_client(&self, id: ClientId) -> bool {
        id == ClientId::HOME
            || self
                .clients
                .as_ref()
                .is_some_and(|c| c.active == id || c.parked.iter().any(|p| p.id == id))
    }

    /// The client a picker belongs to: its matches and accepts are routed
    /// to it ([`switch_client`](Self::switch_client) first).
    pub fn client_of_picker(&self, id: crate::picker::PickerId) -> Option<ClientId> {
        let has = |p: &Option<crate::picker::Picker>| p.as_ref().is_some_and(|p| p.id() == id);
        let clients = self.clients.as_ref()?;
        if has(&self.picker) {
            return Some(clients.active);
        }
        clients
            .parked
            .iter()
            .find(|c| has(&c.state.picker))
            .map(|c| c.id)
    }

    /// Attaches a client with a `width` × `height` screen. A following
    /// client focuses the session's focused tile; an independent one gets
    /// a copy of the session's tiles over new views of the same documents
    /// (each with the original's selections and scroll). The active
    /// client stays active.
    pub fn attach_client(&mut self, mode: ClientMode, width: u16, height: u16) -> ClientId {
        let clients = self.clients.get_or_insert_with(|| {
            Box::new(Clients {
                active: ClientId::HOME,
                active_mode: ClientMode::Following,
                next: 1,
                parked: Vec::new(),
                session_tiling: Tiling::default(),
            })
        });
        let id = ClientId(clients.next);
        clients.next += 1;
        let session = match clients.active_mode {
            ClientMode::Following => self.tiling.clone(),
            ClientMode::Independent => clients.session_tiling.clone(),
        };
        let mut state = ClientState {
            screen: (width, height),
            ..ClientState::default()
        };
        // The session's focus, if the active client follows it.
        let follows = self.client_mode() == ClientMode::Following;
        state.focus = self
            .focus
            .filter(|&f| follows && session.contains(f))
            .or_else(|| session.leaves().first().copied());
        if mode == ClientMode::Independent {
            let mut tiling = session;
            for leaf in tiling.leaves() {
                if let Some(copy) = self.copy_view(leaf) {
                    tiling.replace(leaf, copy);
                    if state.focus == Some(leaf) {
                        state.focus = Some(copy);
                    }
                }
            }
            state.tiling = tiling;
        }
        if let Some(clients) = self.clients.as_deref_mut() {
            clients.parked.push(Client { id, mode, state });
        }
        id
    }

    /// A new view of `view`'s document with its selection, scroll and
    /// mode, not shown.
    fn copy_view(&mut self, view: ViewId) -> Option<ViewId> {
        let from = self.views.get(view)?.clone();
        let selection = self.documents.get(from.doc)?.selection(view)?.clone();
        let copy = self.new_view(from.doc).ok()?;
        if let Some(doc) = self.documents.get_mut(from.doc) {
            let _ = doc.set_selection(copy, selection);
        }
        if let Some(v) = self.views.get_mut(copy) {
            v.top = from.top;
            v.top_row = from.top_row;
            v.left = from.left;
            v.mode = from.mode;
        }
        self.emit(EditorEvent::ViewOpened { view: copy });
        Some(copy)
    }

    /// Makes client `id` the active one: its focus, screen, prompt,
    /// pickers, pending keys (and an independent client's tiles) are the
    /// editor's until the next switch. Views another client closed since
    /// it was active leave its tiles and focus; the layout is redone for
    /// its screen.
    pub fn switch_client(&mut self, id: ClientId) -> Result<(), ClientError> {
        let Some(clients) = self.clients.as_deref_mut() else {
            return if id == ClientId::HOME {
                Ok(())
            } else {
                Err(ClientError::NoSuchClient(id))
            };
        };
        if clients.active == id {
            return Ok(());
        }
        let at = clients
            .parked
            .iter()
            .position(|c| c.id == id)
            .ok_or(ClientError::NoSuchClient(id))?;
        let mut incoming = clients.parked.swap_remove(at);
        let mut outgoing = Client {
            id: clients.active,
            mode: clients.active_mode,
            state: ClientState::default(),
        };
        // The session's tiling goes where a following client's is kept.
        let tiling = mem::take(&mut self.tiling);
        match outgoing.mode {
            ClientMode::Following => clients.session_tiling = tiling,
            ClientMode::Independent => outgoing.state.tiling = tiling,
        }
        self.tiling = match incoming.mode {
            ClientMode::Following => mem::take(&mut clients.session_tiling),
            ClientMode::Independent => mem::take(&mut incoming.state.tiling),
        };
        clients.active = incoming.id;
        clients.active_mode = incoming.mode;
        self.exchange_client_state(&mut outgoing.state);
        self.exchange_client_state(&mut incoming.state);
        if let Some(clients) = self.clients.as_deref_mut() {
            clients.parked.push(outgoing);
        }
        self.settle_client();
        Ok(())
    }

    /// Runs `f` as client `id` (switching to it), then switches back to
    /// the client active before.
    pub fn with_client<T>(
        &mut self,
        id: ClientId,
        f: impl FnOnce(&mut Editor) -> T,
    ) -> Result<T, ClientError> {
        let before = self.acting_client();
        self.switch_client(id)?;
        let out = f(self);
        // `f` may have detached `before`; then `id` stays active.
        let _ = self.switch_client(before);
        Ok(out)
    }

    /// Detaches client `id`: its floats close, and an independent
    /// client's views that no other client shows. Documents, their undo
    /// histories, markers and folds stay. The home client is active
    /// after detaching the active client.
    pub fn detach_client(&mut self, id: ClientId) -> Result<(), ClientError> {
        if id == ClientId::HOME {
            return Err(ClientError::Home);
        }
        if !self.has_client(id) {
            return Err(ClientError::NoSuchClient(id));
        }
        if self.acting_client() == id {
            self.switch_client(ClientId::HOME)?;
        }
        let Some(clients) = self.clients.as_deref_mut() else {
            return Err(ClientError::NoSuchClient(id));
        };
        let at = clients
            .parked
            .iter()
            .position(|c| c.id == id)
            .ok_or(ClientError::NoSuchClient(id))?;
        let gone = clients.parked.swap_remove(at);
        let floats: Vec<PanelId> = self
            .panel_order
            .iter()
            .copied()
            .filter(|p| self.panels.get(p.0).is_some_and(|e| e.client == Some(id)))
            .collect();
        for p in floats {
            self.drop_panel(p);
        }
        for view in gone.state.tiling.leaves() {
            if self.views.contains_key(view)
                && !self.tiling.contains(view)
                && !self.shown_to_other_client(view)
                && !self.is_panel_view(view)
            {
                let _ = self.close_view(view);
            }
        }
        self.relayout();
        Ok(())
    }

    /// Whether a client not active now shows `view` in its tiles.
    pub(super) fn shown_to_other_client(&self, view: ViewId) -> bool {
        self.clients.as_deref().is_some_and(|c| {
            c.session_tiling.contains(view)
                || c.parked.iter().any(|p| p.state.tiling.contains(view))
        })
    }

    /// The client a new panel of `kind` belongs to: a float, the acting
    /// client's once clients attached; a dock, every client's.
    pub(super) fn panel_client(&self, kind: PanelKind) -> Option<super::ClientId> {
        match kind {
            PanelKind::Float { .. } => self.clients.as_ref().map(|c| c.active),
            PanelKind::Dock { .. } => None,
        }
    }

    /// Whether the active client draws a panel of client `owner`.
    pub(super) fn panel_is_shown_to_active(&self, owner: Option<ClientId>) -> bool {
        owner.is_none_or(|c| Some(c) == self.clients.as_ref().map(|t| t.active))
    }

    /// Swaps the client-scoped fields with `state`.
    fn exchange_client_state(&mut self, state: &mut ClientState) {
        mem::swap(&mut self.focus, &mut state.focus);
        mem::swap(&mut self.screen, &mut state.screen);
        mem::swap(&mut self.prompt, &mut state.prompt);
        mem::swap(&mut self.popup, &mut state.popup);
        mem::swap(&mut self.picker, &mut state.picker);
        mem::swap(&mut self.last_picker, &mut state.last_picker);
        mem::swap(&mut self.picker_accept_owed, &mut state.picker_accept_owed);
        mem::swap(&mut self.plugin_pick, &mut state.plugin_pick);
        mem::swap(&mut self.count, &mut state.count);
        mem::swap(&mut self.selected_register, &mut state.selected_register);
        mem::swap(&mut self.pending_input, &mut state.pending_input);
        mem::swap(&mut self.labels, &mut state.labels);
        mem::swap(&mut self.auto_completion, &mut state.auto_completion);
        mem::swap(&mut self.which_key, &mut state.which_key);
        mem::swap(&mut self.occurrence, &mut state.occurrence);
        mem::swap(&mut self.focused_surface, &mut state.focused_surface);
        mem::swap(&mut self.focus_after_close, &mut state.focus_after_close);
        self.keymap.swap_key_state(&mut state.keys);
    }

    /// After a switch: drops tiles of closed views, gives the client a
    /// focus if it has none (or a closed one), and lays out its screen.
    fn settle_client(&mut self) {
        for leaf in self.tiling.leaves() {
            if !self.views.contains_key(leaf) {
                self.tiling.remove(leaf);
            }
        }
        if self
            .focused_surface
            .is_some_and(|s| self.panels.get(s.0).is_none())
        {
            self.focused_surface = None;
        }
        let hidden = self.focus.is_some_and(|f| {
            self.views.contains_key(f) && !self.tiling.contains(f) && !self.is_panel_view(f)
        });
        if self.focus.is_none() || hidden {
            let first = self.tiling.leaves().first().copied();
            self.focus_to(first);
        }
        // A closed focus moves as it would have on the close; this also
        // fills an emptied tiling and lays out the client's screen.
        self.refocus();
    }
}
