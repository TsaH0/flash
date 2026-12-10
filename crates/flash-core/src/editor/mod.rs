//! The headless editor: documents and views behind generational IDs.
//!
//! [`Editor`] owns every open [`Document`] and [`View`]. Frontends feed it
//! raw input through [`Editor::handle`], which returns the [`Effects`] the
//! frontend must act on (redraw, quit); everything else is read through
//! accessors. Text changes only through [`Document::commit`] (via
//! [`Editor::commit`] or the key map), so every view of a document stays
//! valid (DECISIONS 014).
//!
//! The layout is the skeleton's, and temporary: each view fills the
//! screen except its last row, which the frontend uses for a status line.
//! Only the focused view is shown and scrolled.
//!
//! Time is an input ([`Editor::handle_at`]): the editor never reads a
//! clock for state, so replaying a trace with its recorded times groups
//! undo steps exactly as the session did. Typing keys commit as one undo
//! group until a pause, a motion, a paste, or an undo (PLAN Stage 5).
//!
//! The editor performs no I/O. Saving, opening, the system clipboard, and
//! suspending are [`Request`]s the frontend carries out (Stage 6); a
//! one-line [`Prompt`] asks for file names and confirmations.

use std::convert::Infallible;
use std::fmt;
use std::num::{NonZeroU8, NonZeroUsize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use slotmap::SlotMap;

use crate::document::{
    CommitError, Document, History, LineEnding, NodeId, Record, Revision, Timestamp,
};
use crate::layout::{Layout, LayoutConfig, Location};
use crate::motion::{Motion, Movement};
use crate::selection::{Range, Selection};
use crate::text::{Direction, Text, TextError};
use crate::transaction::{Transaction, TransactionError};

mod auto_completion;
mod builtin;
mod clients;
pub use clients::{ClientError, ClientId, ClientMode};
mod cmdline;
mod command;
mod commands;
mod comments;
mod compile;
mod config;
mod display;
mod event;
mod filter;
mod find;
mod hooks;
mod ids;
mod indent;
mod jumps;
mod keymap;
mod labels;
mod language;
mod lsp;
mod macros;
mod markers;
mod multibuffer;
pub use multibuffer::{
    ExcerptId, ExcerptSource, MAX_EXCERPTS, MULTIBUFFER_NAMESPACE, MultiBufferError, MultiBufferId,
};
pub(crate) mod mode;
mod occurrence;
pub use occurrence::WordOccurrence;
mod scratch;
pub use scratch::ScratchSpec;
mod panels;
mod plugin_io;
pub use panels::{
    DockLayout, DockSide, FloatLayout, MAX_PANES, PaneSpec, PanelId, PanelKind, PanelShown,
    PanelSpec, Size, layout_docks, layout_float,
};
pub use plugin_io::{IoAnswer, MAX_PLUGIN_TIMERS, SecretValue};
mod surfaces;
pub use surfaces::{SurfaceSpec, UI_EVENT};
mod options;
mod owner;
mod pending_input;
mod pending_keys;
mod picker;
pub use pending_keys::{Continuation, PendingKeys};
mod plugin_data;
pub use plugin_data::PluginLsp;
mod plugin_pick;
mod plugin_state;
mod prompt;
mod propose;
mod registers;
mod reload;
pub use plugin_pick::{MAX_PICK_ITEMS, PickSpec};
mod segments;
mod ui_providers;
mod select;
pub(crate) mod slots;
mod syntax;
pub use segments::{MAX_SEGMENT_CELLS, MAX_SEGMENTS, SegmentError, SegmentFn};
pub use ui_providers::{
    CmdlineAppearance, CmdlineFn, ColorSpec, MAX_STATUS_SPANS, StatusSpan, StatuslineContext,
    StatuslineFn, StatuslineLayout,
};
mod terminal;
pub use terminal::ShowAt;
mod tiles;
mod toasts;
mod workdir;
pub use toasts::{
    MAX_TOAST_BYTES, MAX_TOAST_HISTORY, MAX_TOASTS, TOAST_DEFAULT, TOAST_MAX, TOAST_SCOPE, Toast,
    ToastError, ToastHistoryEntry, ToastLevel,
};
pub use workdir::DIR_LIST_MAX;

pub use cmdline::SUGGESTIONS_MAX;
pub use command::{BindError, CommandError, CommandFn, CommandId, CommandInfo, Commands, Context};
pub use commands::{LineCol, OpenTarget, Place, PluginIoOp, PluginOp, Request, SaveSnapshot};
pub use config::{ConfigError, DEFAULT_CONFIG, MINIMAL_CONFIG};
pub use event::{Event, KeyCode, KeyEvent, Modifiers};
pub use find::{INLINE_MAX as SEARCH_INLINE_MAX, SearchDone, SearchJob};
pub use gutter::{
    Geometry, Gutter, Label, LineNumbers, MIN_TEXT_WIDTH, SIGN_WIDTH, SignColumn, file_lines,
};
pub use hooks::{
    EditorEvent, EventKinds, HookFilter, HookFn, HookId, MAX_PLUGIN_EVENTS, MAX_ROUNDS,
};
pub use ids::{DocumentId, ViewId};
pub use keymap::{
    Action, Bind, KeyError, KeySeq, Keymap, LocalTarget, Resolved, Step, key_name, normalize,
    parse_key, parse_sequence,
};
pub use labels::{FIND_LABEL_ALPHABET, JUMP_LABEL_ALPHABET, JumpLabels};
pub use language::{LanguageError, PluginSpan, REFRESH_DELAY};
pub use lsp::{LSP_NAMESPACE, LineDiagnostic};
pub use display::DisplayApiError;
pub use markers::{MARK_NAMESPACE, MARK_SCOPE, MarkerApiError};
pub use mode::{CursorShape, ModeError, ModeFlags, ModeId, ModeInfo, Modes};
pub use options::{
    CmdlineBorder, InlineDiagnosticsMode, InlineDiagnosticsPrefix,
    NotificationMode, OptionError, OptionId, OptionInfo, OptionKind, OptionValue, Options,
    RenderWhitespace, Scope, StatuslineSeparator, ToastBorder, ToastIcons, ToastPosition,
    ViewOptions,
};
pub use owner::{Owner, OwnerError, RegistrySlots};
pub use plugin_state::{
    Capability, FsOp, GrantDir, GrantSet, MAX_VIEW_KEYS, SecretSource, ViewStateError,
    bundled_source, valid_secret_name,
};
pub use prompt::{CommandSuggestion, Prompt, PromptKind, ShellAction, SuggestionKind};
pub use propose::{BatchProposeError, DocProposal, GroupStepError, ProposalMode, ProposeError};
pub use registers::{ClipboardReader, DEFAULT_REGISTER, RegisterError, Registers};
pub use select::RegexAction;
pub use tiles::{Rect, Separator};

#[cfg(test)]
mod auto_completion_tests;
#[cfg(test)]
mod backlog_tests;
#[cfg(test)]
mod cmdline_tests;
#[cfg(test)]
mod commands_tests;
#[cfg(test)]
mod comments_tests;
#[cfg(test)]
mod clients_tests;
#[cfg(test)]
mod compile_tests;
#[cfg(test)]
mod diagnostics_tests;
#[cfg(test)]
mod display_tests;
#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod filter_tests;
#[cfg(test)]
mod focus_tests;
#[cfg(test)]
mod geometry_tests;
#[cfg(test)]
mod goto_tests;
mod gutter;
#[cfg(test)]
mod indent_tests;
#[cfg(test)]
mod jumps_tests;
#[cfg(test)]
mod labels_tests;
#[cfg(test)]
mod line_keys_tests;
#[cfg(test)]
mod local_keys_tests;
#[cfg(test)]
mod lsp_calls_tests;
#[cfg(test)]
mod language_tests;
#[cfg(test)]
mod lsp_tests;
#[cfg(test)]
mod macros_tests;
#[cfg(test)]
mod markers_tests;
#[cfg(test)]
mod multibuffer_tests;
#[cfg(test)]
mod objects_tests;
#[cfg(test)]
mod occurrence_tests;
#[cfg(test)]
mod override_tests;
#[cfg(test)]
mod owner_tests;
#[cfg(test)]
mod panels_tests;
#[cfg(test)]
mod surfaces_tests;
#[cfg(test)]
mod parity_tests;
#[cfg(test)]
mod pending_input_tests;
#[cfg(test)]
mod pending_keys_tests;
#[cfg(test)]
mod picker_tests;
#[cfg(test)]
mod plugin_io_tests;
#[cfg(test)]
mod plugin_state_tests;
#[cfg(test)]
mod propose_tests;
#[cfg(test)]
pub(crate) mod proptests;
#[cfg(test)]
mod registers_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod sandbox_tests;
#[cfg(test)]
mod scratch_tests;
#[cfg(test)]
mod segments_tests;
#[cfg(test)]
mod selections_tests;
#[cfg(test)]
mod substitute_tests;
#[cfg(test)]
mod surround_tests;
#[cfg(test)]
mod syntax_tests;
#[cfg(test)]
mod test_keys;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod toasts_tests;
#[cfg(test)]
mod windows_tests;
#[cfg(test)]
mod word_keys_tests;
#[cfg(test)]
mod workdir_tests;

/// A window onto one document. Its selection lives in the document
/// (DECISIONS 014).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    doc: DocumentId,
    /// First visible line, and with soft wrap its first visible row.
    top: usize,
    top_row: usize,
    /// First visible display column (horizontal scroll; 0 with soft wrap).
    left: usize,
    /// Where lines are drawn (the display-line cache).
    layout: Layout,
    /// Where the primary cursor was at the last scroll.
    cursor: Option<Location>,
    /// Text area in cells (the screen minus the status row).
    width: u16,
    height: u16,
    /// The view's resolved built-in options.
    options: ViewOptions,
    mode: ModeId,
}

impl View {
    pub fn doc(&self) -> DocumentId {
        self.doc
    }

    /// The first visible line.
    pub fn top(&self) -> usize {
        self.top
    }

    /// The first visible display column.
    pub fn left(&self) -> usize {
        self.left
    }

    /// With soft wrap, the first visible row of the [`top`](Self::top)
    /// line (0 without).
    pub fn top_row(&self) -> usize {
        self.top_row
    }

    /// The view's display-line cache.
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Where the primary cursor was at the last scroll: current while the
    /// layout's revision is the document's and the offset is the cursor's
    /// ([`Editor::cursor_position`]).
    pub fn cursor(&self) -> Option<&Location> {
        self.cursor.as_ref()
    }

    /// The text area, `(width, height)` in cells.
    pub fn size(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    /// The view's built-in options, resolved (PLAN 2.11: a field read).
    pub fn options(&self) -> &ViewOptions {
        &self.options
    }

    /// The view's mode.
    pub fn mode(&self) -> ModeId {
        self.mode
    }
}

/// What handling one event changed, so the frontend knows what to do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Effects {
    /// The focused view's document text changed.
    pub text: bool,
    /// The focused view's selection changed.
    pub selection: bool,
    /// The focused view scrolled.
    pub scroll: bool,
    /// The screen size changed.
    pub resize: bool,
    /// The status message changed.
    pub message: bool,
    /// The prompt opened, changed, or closed.
    pub prompt: bool,
    /// Requests are waiting ([`Editor::take_requests`]).
    pub requests: bool,
    /// The editor should exit.
    pub quit: bool,
    /// The focused view's mode changed.
    pub mode: bool,
    /// A key sequence or a count is pending (shown on the status line).
    pub pending: bool,
    /// Markers were added or removed (decorations may change).
    pub markers: bool,
    /// Syntax highlights changed (a parse result, or the language).
    pub syntax: bool,
    /// The popup opened, changed, or closed (Stage 10).
    pub popup: bool,
    /// The picker opened, changed, or closed (Stage 11c-2).
    pub picker: bool,
    /// A temporary highlight of yanked text appeared or expired.
    pub yank_flash: bool,
    /// The cursor word's occurrences appeared (`cursor-word`).
    pub cursor_word: bool,
}

impl Effects {
    /// Both sets of changes.
    pub fn or(self, other: Effects) -> Effects {
        Effects {
            text: self.text || other.text,
            selection: self.selection || other.selection,
            scroll: self.scroll || other.scroll,
            resize: self.resize || other.resize,
            message: self.message || other.message,
            prompt: self.prompt || other.prompt,
            requests: self.requests || other.requests,
            quit: self.quit || other.quit,
            mode: self.mode || other.mode,
            pending: self.pending || other.pending,
            markers: self.markers || other.markers,
            syntax: self.syntax || other.syntax,
            popup: self.popup || other.popup,
            picker: self.picker || other.picker,
            yank_flash: self.yank_flash || other.yank_flash,
            cursor_word: self.cursor_word || other.cursor_word,
        }
    }

    /// Whether anything visible changed.
    pub fn needs_redraw(&self) -> bool {
        self.text
            || self.selection
            || self.scroll
            || self.resize
            || self.message
            || self.prompt
            || self.mode
            || self.pending
            || self.markers
            || self.syntax
            || self.popup
            || self.picker
            || self.yank_flash
            || self.cursor_word
    }
}

/// All editing state: open documents, views, focus, screen size.
#[derive(Debug, Clone)]
pub struct Editor {
    documents: SlotMap<DocumentId, Document>,
    views: SlotMap<ViewId, View>,
    focus: Option<ViewId>,
    screen: (u16, u16),
    message: String,
    /// Bumped whenever `message` changes, so a caller can tell a change
    /// it was not told of (owner audit 2026-11-29).
    message_serial: u64,
    quit: bool,
    /// The time of the event being handled (the last one given).
    now: Timestamp,
    prompt: Option<Prompt>,
    /// Registers (Stage 11b-1): `"`, named, and the special ones.
    registers: registers::Registers,
    /// The register `"x` selected for the next command.
    selected_register: Option<char>,
    /// The register the running command uses (taken from
    /// `selected_register` when it starts; [`Editor::take_register`]).
    command_register: Option<char>,
    requests: Vec<Request>,
    options: Options,
    commands: Commands,
    hooks: hooks::Hooks,
    modes: Modes,
    /// Allocated owners and which are retired (DECISIONS 122).
    owners: owner::Owners,
    /// Plugin view state, the acting owner, owned work (DECISIONS 126–127).
    plugins: plugin_state::PluginState,
    /// Typed services between plugins and the core (ADR-019).
    pub(crate) services: crate::service::ServiceRegistry,
    keymap: Keymap,
    /// A count typed before a command.
    count: Option<std::num::NonZeroUsize>,
    /// `:wq`: quit once the pending save succeeds.
    quit_after: Option<commands::QuitAfter>,
    /// Each document's saves requested and not yet reported (a frontend
    /// reports one document's saves in the order asked).
    saves_owed: slotmap::SecondaryMap<DocumentId, usize>,
    /// Search state: the pattern, highlighting, an incremental search.
    search: find::Search,
    /// Styles for drawing, from the config's `[theme]` layers.
    theme: crate::theme::Theme,
    /// The views on screen and where (their sizes follow).
    tiling: tiles::Tiling,
    tiles: Vec<(ViewId, Rect)>,
    separators: Vec<Separator>,
    config_errors: Vec<ConfigError>,
    /// The user's config as last loaded (its source and text), applied
    /// again when plugins register what it names (owner review of 12c).
    user_config: Option<(String, Option<String>)>,
    /// Wall time of the last commit, for instrumentation only.
    last_commit_ns: u64,
    /// Marker namespaces (a removed one's slot is reused, DECISIONS 123).
    namespaces: slots::Slots<markers::NamespaceEntry>,
    /// Interned theme scopes for decorations, by [`ScopeId`].
    scopes: Vec<String>,
    /// Scopes first interned for a plugin ([`Editor::plugin_scope`]):
    /// never removed, so capped (owner review of 12c).
    plugin_scope_count: usize,
    /// Registered languages (a removed one's slot is reused).
    languages: slots::Slots<syntax::LanguageEntry>,
    /// Live languages in registration order: detection's precedence.
    language_order: Vec<crate::syntax::LanguageId>,
    /// Languages set with `set_language` instead of detected.
    chosen_language: slotmap::SecondaryMap<DocumentId, Option<crate::syntax::LanguageId>>,
    /// Per highlighted document, a hash of what decided its last syntax
    /// windows ([`Editor::queue_syntax_jobs`]): unchanged, it is skipped.
    syntax_keys: slotmap::SecondaryMap<DocumentId, u64>,
    /// `[language-server.<name>]` and `[languages.<name>]`, per config
    /// layer: 0 the defaults, 1 the user's (Stage 10).
    lsp_servers: [std::collections::BTreeMap<String, crate::lsp::ServerConfig>; 2],
    lsp_languages: [std::collections::BTreeMap<String, Vec<String>>; 2],
    /// `[languages.<name>] comment-token`: the defaults', the user's
    /// (Stage 11b-2).
    comment_tokens: [std::collections::BTreeMap<String, String>; 2],
    /// The number of the next syntax job (editor-wide, from 1).
    next_syntax_job: u64,
    /// Each language's capture scopes, by language name.
    capture_scopes: rustc_hash::FxHashMap<String, syntax::CaptureScopes>,
    /// The theme's style for each interned scope (prefix fallback), by
    /// [`ScopeId`]: rebuilt when the theme changes or a scope is added.
    scope_styles: Vec<crate::theme::Style>,
    /// LSP calls (Stage 10): the next call's number, the one outstanding
    /// (a new call replaces it), the popup, and a definition waiting for
    /// its file to load.
    next_lsp_call: u64,
    /// The next language-server attachment's number.
    next_lsp_attachment: u64,
    lsp_call: Option<lsp::PendingCall>,
    /// In-flight `completionItem/resolve` (for lazy auto-imports & details).
    lsp_resolve: Vec<lsp::PendingResolve>,
    /// Semantic tokens, folding and linked editing calls (ADR-021), when
    /// the next refresh is due, and the owner of folds made from folding
    /// ranges.
    lsp_background: Vec<language::PendingBackground>,
    language_due: Option<crate::document::Timestamp>,
    fold_ranges_owner: Option<Owner>,
    popup: Option<crate::lsp::Popup>,
    lsp_goto: Option<lsp::PendingGoto>,
    /// A command waiting for the next key (`f`, `r`; Stage 11b-1).
    pending_input: Option<pending_input::PendingInput>,
    /// The last repeatable motion, for `A-.`.
    last_motion: Option<pending_input::LastMotion>,
    /// The user's home directory, for `~` in file names (the frontend
    /// sets it; the core reads no environment).
    home_dir: Option<PathBuf>,
    /// Each document's place in opening order (`g n`/`g p`): slot keys
    /// are reused, so their order is not the opening order.
    opened: slotmap::SecondaryMap<DocumentId, u64>,
    next_opened: u64,
    /// Macro recording and replay (Stage 11b-1 T6).
    macros: macros::Macros,
    /// Each tile's jumplist, on the view the tile shows (Stage 11b-1 T6).
    jumps: slotmap::SecondaryMap<ViewId, jumps::Jumps>,
    /// The tree-sitter object request waiting for the worker, and the
    /// next request's number (Stage 11b-2).
    object_request: Option<builtin::objects::PendingObjects>,
    next_object_request: u64,
    /// Plugins' syntax node questions in flight (Stage 13c D8).
    node_asks: Vec<plugin_data::NodeAsk>,
    /// Plugins' language-server calls in flight (Stage 13c D8).
    lsp_asks: Vec<plugin_data::LspAsk>,
    /// Jump labels waiting for their letters (Stage 11b-2).
    labels: Option<labels::JumpLabels>,
    /// The completion `auto-completion` will ask for after a pause.
    auto_completion: Option<auto_completion::AutoCompletion>,
    yank_flash: Option<commands::YankFlash>,
    /// Toasts (Stage 13c D3).
    toasts: toasts::Toasts,
    /// Status-line segments (Stage 13c D4).
    segments: segments::Segments,
    ui_providers: ui_providers::UiProviders,
    /// The plugin picker open now (Stage 13c D5).
    plugin_pick: Option<plugin_pick::PluginPick>,
    /// The pending sequence last sent to hooks (Stage 13c D6).
    which_key: pending_keys::WhichKey,
    /// The cursor word's occurrences, pending or shown (`cursor-word`).
    occurrence: Option<occurrence::Occurrence>,
    /// Plugin answers and timers (Stage 13a-2).
    plugin_io: plugin_io::PluginIo,
    /// Scratch buffers' owners (Stage 13a-1).
    scratch: slotmap::SecondaryMap<DocumentId, scratch::ScratchEntry>,
    /// Panels (Stage 13a-1), in the order they opened; the panes on
    /// screen with their rectangles; and each panel's panes as drawn.
    panels: slots::Slots<panels::PanelEntry>,
    panel_order: Vec<PanelId>,
    panel_panes: Vec<(ViewId, Rect)>,
    /// The declarative surface that takes the keys (ADR-020).
    focused_surface: Option<PanelId>,
    /// Terminal buffers' screens (Stage 13d-2).
    terminals: slotmap::SecondaryMap<DocumentId, crate::term::TermScreen>,
    panel_shown: rustc_hash::FxHashMap<PanelId, Vec<(ViewId, Option<Rect>)>>,
    /// A completion was accepted during this event: it starts no pause.
    completion_accepted: bool,
    /// The last compile (Stage 11c-1), the directory a command runs in
    /// when the focused document has none, and the next run's number.
    compilation: Option<compile::Compilation>,
    working_dir: Option<PathBuf>,
    /// The tile before the focused one when that one closed: where
    /// [`refocus`](Self::refocus) puts the focus (DECISIONS 174).
    focus_after_close: Option<ViewId>,
    /// The working directory before the last `:cd` (`:cd -` goes back).
    previous_working_dir: Option<PathBuf>,
    /// The directory listing behind `:cd`'s suggestions.
    dir_listing: workdir::DirListing,
    next_run: u64,
    /// The view last focused that does not show `*compilation*`: where an
    /// error opens (decision 6 of Stage 11c-1).
    source_view: Option<ViewId>,
    /// The open picker, the last one closed (`space '`), and the next
    /// picker's id (Stage 11c-2).
    picker: Option<crate::picker::Picker>,
    last_picker: Option<crate::picker::Picker>,
    next_picker: u64,
    /// A file a picker's accept is loading (Stage 11c-2).
    picker_open: Option<picker::PickerOpen>,
    /// An accept pressed before the current query's match came back: it
    /// runs when that match arrives, and a query edit cancels it.
    /// An accept pressed before its rows came, and who pressed it (owner
    /// review of 12c: it opens with that authority).
    picker_accept_owed: Option<(crate::picker::PickerId, picker::Accept, super::Owner)>,
    /// The recovery key (`plugin-recovery-key`), parsed when options
    /// change (owner review of 12c).
    recovery_key: Option<KeyEvent>,
    /// A workspace symbol picker's query changed: asked of the server
    /// when the debounce ends (Stage 11c-2).
    picker_requery: Option<(crate::picker::PickerId, Timestamp)>,
    /// When each document was last focused, for the buffer picker
    /// (`focus_to` stamps it).
    focused_at: slotmap::SecondaryMap<DocumentId, u64>,
    focus_clock: u64,
    /// Counts the navigations that may load a file (error visits, new
    /// runs, language-server jumps): a load tagged with an older count is
    /// dropped, so a newer navigation always wins.
    navigation: u64,
    /// The selection filters running, at most one per document (Stage
    /// 11c-1 Task 5).
    filters: Vec<filter::FilterCapture>,
    /// The documents of the newest multi-document proposals, by group
    /// (ADR-016), and the next group's number.
    undo_groups: std::collections::VecDeque<(crate::document::UndoGroupId, Vec<DocumentId>)>,
    next_undo_group: u64,
    /// Buffers of excerpts of other documents (ADR-018).
    multibuffers: multibuffer::MultiBuffers,
    /// Session clients other than the active one (ADR-022); `None` until
    /// a second client attaches.
    clients: Option<Box<clients::Clients>>,
}

impl Editor {
    /// Columns per tab stop unless set otherwise (an option from Stage 7).
    pub const DEFAULT_TAB_WIDTH: NonZeroU8 = NonZeroU8::new(4).unwrap();

    /// An editor with no documents, for a `width` × `height` screen.
    pub fn new(width: u16, height: u16) -> Editor {
        let mut editor = Editor {
            documents: SlotMap::with_key(),
            views: SlotMap::with_key(),
            focus: None,
            screen: (width, height),
            message: String::new(),
            message_serial: 0,
            quit: false,
            now: Timestamp::ZERO,
            prompt: None,
            registers: registers::Registers::default(),
            selected_register: None,
            command_register: None,
            requests: Vec::new(),
            options: Options::with_builtins(),
            commands: Commands::default(),
            hooks: hooks::Hooks::default(),
            modes: Modes::default(),
            owners: owner::Owners::default(),
            plugins: plugin_state::PluginState::default(),
            services: crate::service::ServiceRegistry::default(),
            keymap: Keymap::default(),
            count: None,
            quit_after: None,
            saves_owed: slotmap::SecondaryMap::new(),
            search: find::Search::default(),
            theme: crate::theme::Theme::default(),
            tiling: tiles::Tiling::default(),
            tiles: Vec::new(),
            separators: Vec::new(),
            config_errors: Vec::new(),
            user_config: None,
            last_commit_ns: 0,
            namespaces: slots::Slots::default(),
            scopes: Vec::new(),
            plugin_scope_count: 0,
            languages: slots::Slots::default(),
            language_order: Vec::new(),
            chosen_language: slotmap::SecondaryMap::new(),
            syntax_keys: slotmap::SecondaryMap::new(),
            next_syntax_job: 1,
            lsp_servers: Default::default(),
            lsp_languages: Default::default(),
            comment_tokens: Default::default(),
            capture_scopes: rustc_hash::FxHashMap::default(),
            scope_styles: Vec::new(),
            next_lsp_call: 1,
            next_lsp_attachment: 1,
            lsp_call: None,
            lsp_resolve: Vec::new(),
            lsp_background: Vec::new(),
            language_due: None,
            fold_ranges_owner: None,
            popup: None,
            lsp_goto: None,
            pending_input: None,
            last_motion: None,
            home_dir: None,
            opened: slotmap::SecondaryMap::new(),
            next_opened: 0,
            macros: macros::Macros::default(),
            jumps: slotmap::SecondaryMap::new(),
            object_request: None,
            next_object_request: 1,
            node_asks: Vec::new(),
            lsp_asks: Vec::new(),
            labels: None,
            auto_completion: None,
            yank_flash: None,
            toasts: toasts::Toasts::default(),
            segments: segments::Segments::default(),
            ui_providers: ui_providers::UiProviders::default(),
            plugin_pick: None,
            which_key: pending_keys::WhichKey::default(),
            occurrence: None,
            plugin_io: plugin_io::PluginIo::default(),
            scratch: slotmap::SecondaryMap::new(),
            panels: slots::Slots::default(),
            panel_order: Vec::new(),
            panel_panes: Vec::new(),
            focused_surface: None,
            terminals: slotmap::SecondaryMap::new(),
            panel_shown: rustc_hash::FxHashMap::default(),
            completion_accepted: false,
            compilation: None,
            working_dir: None,
            focus_after_close: None,
            previous_working_dir: None,
            dir_listing: workdir::DirListing::default(),
            next_run: 1,
            source_view: None,
            picker: None,
            last_picker: None,
            next_picker: 1,
            picker_open: None,
            picker_accept_owed: None,
            recovery_key: None,
            picker_requery: None,
            focused_at: slotmap::SecondaryMap::new(),
            focus_clock: 0,
            navigation: 0,
            filters: Vec::new(),
            undo_groups: std::collections::VecDeque::new(),
            next_undo_group: 0,
            multibuffers: multibuffer::MultiBuffers::default(),
            clients: None,
        };
        builtin::register(&mut editor);
        crate::service::register_builtin(&mut editor);
        editor.register_builtin_modes();
        editor.keymap.set_expiring(ModeId::TERMINAL);
        // `mark`'s namespace is the built-ins' from the start, so no other
        // owner can take the name (Stage 8 review F4).
        let mark = editor.register_namespace(MARK_NAMESPACE, Owner::BUILTIN);
        debug_assert!(mark.is_ok());
        let lsp = editor.register_namespace(lsp::LSP_NAMESPACE, Owner::BUILTIN);
        debug_assert!(lsp.is_ok());
        let jumps = editor.register_namespace(jumps::JUMPS_NAMESPACE, Owner::BUILTIN);
        debug_assert!(jumps.is_ok());
        let compile = editor.register_namespace(compile::COMPILE_NAMESPACE, Owner::BUILTIN);
        debug_assert!(compile.is_ok());
        let excerpts = editor.register_namespace(MULTIBUFFER_NAMESPACE, Owner::BUILTIN);
        debug_assert!(excerpts.is_ok());
        // The native hook consumer: when a view closes, a key sequence or
        // count typed for it does not carry over to the next view.
        let hook = editor.subscribe(EventKinds::VIEW, Owner::BUILTIN, |ed, events| {
            if events
                .iter()
                .any(|e| matches!(e, EditorEvent::ViewClosed { .. }))
            {
                ed.keymap.cancel();
                ed.count = None;
                ed.cancel_input();
            }
            Effects::default()
        });
        debug_assert!(hook.is_ok(), "the built-in owner is never retired");
        let errors = editor.apply_config(Owner::DEFAULTS, "default config", DEFAULT_CONFIG);
        debug_assert!(errors.is_empty(), "default config: {errors:?}");
        editor
    }

    /// Creates a Flash microkernel editor with only minimal core bindings
    /// (insert-mode typing and low-level prompt/picker navigation). Modal
    /// keymaps, pickers, quickfix, statusline, and command-line styling are
    /// supplied by WebAssembly (and Luau) plugins loaded on top of this core.
    pub fn new_minimal(width: u16, height: u16) -> Editor {
        let mut editor = Editor::new(width, height);
        editor.apply_minimal_keys();
        editor
    }

    /// The theme (the default config's `[theme]` and the user's).
    pub fn theme(&self) -> &crate::theme::Theme {
        &self.theme
    }

    /// The key bindings.
    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    /// The count typed so far for the next command, if any.
    pub fn count(&self) -> Option<std::num::NonZeroUsize> {
        self.count
    }

    /// Opens `text` as a new document with no views. A text without a
    /// line break gets the `default-line-ending` option's line ending.
    pub fn open(&mut self, text: Text, path: Option<PathBuf>) -> DocumentId {
        let document = if text.line_count() > 1 {
            Document::new(text, path)
        } else {
            Document::with_line_ending(text, path, self.default_line_ending())
        };
        self.insert_document(document)
    }

    /// A new empty document, at `path` if given (a file that does not
    /// exist yet), with the `default-line-ending` option's line ending:
    /// the one factory for every new document (a scratch document, a
    /// missing file named on the command line or opened later; Stage 7c
    /// review R4). Not inserted: see [`open_document`](Self::open_document).
    pub fn new_document(&self, path: Option<PathBuf>) -> Document {
        Document::with_line_ending(Text::default(), path, self.default_line_ending())
    }

    /// Adds `document`, applying the document-scoped options.
    pub(crate) fn insert_document(&mut self, mut document: Document) -> DocumentId {
        document.set_group_pause(self.group_pause(None));
        document.set_group_max_bytes(self.group_max_bytes(None));
        let doc = self.documents.insert(document);
        self.opened.insert(doc, self.next_opened);
        self.next_opened += 1;
        self.join_replay(doc);
        self.apply_language(doc);
        self.emit(EditorEvent::BufferOpened { doc });
        doc
    }

    /// The open documents in the order they were opened.
    pub(crate) fn documents_in_open_order(&self) -> Vec<DocumentId> {
        let mut docs: Vec<DocumentId> = self.documents.keys().collect();
        docs.sort_by_key(|&d| self.opened.get(d).copied().unwrap_or(u64::MAX));
        docs
    }

    fn default_line_ending(&self) -> LineEnding {
        match self.options.get(OptionId::DEFAULT_LINE_ENDING, None, None) {
            Some(OptionValue::Choice(1)) => LineEnding::Crlf,
            _ => LineEnding::Lf,
        }
    }

    fn group_pause(&self, doc: Option<DocumentId>) -> Duration {
        match self.options.get(OptionId::UNDO_GROUP_PAUSE_MS, None, doc) {
            Some(OptionValue::Int(ms)) => Duration::from_millis(u64::try_from(ms).unwrap_or(0)),
            _ => History::DEFAULT_GROUP_PAUSE,
        }
    }

    fn group_max_bytes(&self, doc: Option<DocumentId>) -> usize {
        match self.options.get(OptionId::UNDO_GROUP_MAX_BYTES, None, doc) {
            Some(OptionValue::Int(n)) => usize::try_from(n).unwrap_or(0),
            _ => History::DEFAULT_GROUP_MAX_BYTES,
        }
    }

    /// Opens a view of `doc` with a cursor at 0 and focuses it.
    pub fn open_view(&mut self, doc: DocumentId) -> Result<ViewId, EditorError> {
        let view = self.new_view(doc)?;
        self.show(view);
        self.focus_to(Some(view));
        self.relayout();
        self.emit(EditorEvent::ViewOpened { view });
        self.enforce_min(view);
        Ok(view)
    }

    /// A new view of `doc`, cursor at 0, not shown or focused yet.
    pub(crate) fn new_view(&mut self, doc: DocumentId) -> Result<ViewId, EditorError> {
        let (width, height) = self.view_area();
        let document = self
            .documents
            .get_mut(doc)
            .ok_or(EditorError::NoSuchDocument(doc))?;
        let options = self.options.resolve(None, Some(doc));
        let view = self.views.insert(View {
            doc,
            top: 0,
            top_row: 0,
            left: 0,
            layout: Layout::new(LayoutConfig {
                tab_width: options.tab_width,
                wrap: None,
            }),
            cursor: None,
            width,
            height,
            options,
            mode: ModeId::NORMAL,
        });
        document.add_view(view);
        Ok(view)
    }

    /// Closes `view`. If it was focused, focus moves to another view, or to
    /// none. Its document stays open.
    pub fn close_view(&mut self, view: ViewId) -> Result<(), EditorError> {
        let removed = self
            .views
            .remove(view)
            .ok_or(EditorError::NoSuchView(view))?;
        self.note_focus_after_close(view);
        self.tiling.remove(view);
        self.drop_jumps(view);
        if let Some(doc) = self.documents.get_mut(removed.doc) {
            doc.remove_view(view);
        }
        // A batch held while it was inserting is shown (the close redraws).
        let _ = self.release_held_diagnostics(removed.doc);
        self.options.forget_view(view);
        self.forget_view_state(view);
        self.keymap.drop_local_target(LocalTarget::View(view));
        self.emit(EditorEvent::ViewClosed { view });
        self.refocus();
        Ok(())
    }

    /// Closes `doc` and every view of it, and stops its running filter
    /// ([`Request::StopRun`]).
    pub fn close_document(&mut self, doc: DocumentId) -> Result<(), EditorError> {
        let removed = self
            .documents
            .remove(doc)
            .ok_or(EditorError::NoSuchDocument(doc))?;
        if removed.is_highlighted() {
            self.requests.push(Request::SyntaxClose(doc));
        }
        if removed.lsp_server().is_some() {
            self.requests.push(Request::LspDetach { doc });
        }
        // Its running filter has nothing left to apply to (Stage 11c-1).
        if let Some(filter) = self.take_filter(doc) {
            self.requests.push(Request::StopRun(filter.id()));
        }
        // A `:wq` waiting on its save can no longer be answered, and its
        // owed saves will not report (owner audit).
        if matches!(
            self.quit_after,
            Some(commands::QuitAfter::Save { doc: d, .. } | commands::QuitAfter::Asking(d)) if d == doc
        ) {
            self.quit_after = None;
        }
        self.saves_owed.remove(doc);
        self.forget_save_claim(doc);
        self.scratch.remove(doc);
        self.forget_terminal(doc);
        self.keymap.drop_local_target(LocalTarget::Doc(doc));
        for view in removed.views() {
            self.keymap.drop_local_target(LocalTarget::View(view));
            self.views.remove(view);
            self.note_focus_after_close(view);
            self.tiling.remove(view);
            self.drop_jumps(view);
            self.options.forget_view(view);
            self.forget_view_state(view);
            self.emit(EditorEvent::ViewClosed { view });
        }
        self.forget_jumps_in(doc);
        self.options.forget_document(doc);
        self.chosen_language.remove(doc);
        self.emit(EditorEvent::BufferClosed { doc });
        self.refocus();
        Ok(())
    }

    /// Focuses `view` and scrolls it to its primary cursor.
    pub fn set_focus(&mut self, view: ViewId) -> Result<(), EditorError> {
        if !self.views.contains_key(view) {
            return Err(EditorError::NoSuchView(view));
        }
        self.show(view);
        self.focus_to(Some(view));
        self.relayout();
        self.scroll(view);
        Ok(())
    }

    /// The views on screen and their text areas (the focused view among
    /// them), in tiling order.
    pub fn tiles(&self) -> &[(ViewId, Rect)] {
        &self.tiles
    }

    /// The lines between split views.
    pub fn separators(&self) -> &[Separator] {
        &self.separators
    }

    /// Shows `view`: in the focused view's tile if it is not on screen.
    fn show(&mut self, view: ViewId) {
        // A panel's pane is shown by its panel, never as a tile.
        if self.tiling.contains(view) || self.is_panel_view(view) {
            return;
        }
        // The tile's jumplist goes with it to the view it shows now.
        // From a panel's pane: the tile the panel took the focus from.
        let replaced = self
            .tile_focus()
            .filter(|&f| f != view && self.tiling.replace(f, view));
        match (replaced, self.tiling.leaves().first().copied()) {
            (Some(f), _) => self.move_jumps(f, view),
            (None, Some(first)) => {
                if self.tiling.replace(first, view) {
                    self.move_jumps(first, view);
                }
            }
            (None, None) => self.tiling.set_only(view),
        }
    }

    /// Splits the focused view: a new view of its document (same selection
    /// and scroll) below it, or beside it with `vertical`, focused.
    pub(crate) fn split(&mut self, vertical: bool) -> Effects {
        // Only a tile splits: a panel's pane does not (Stage 13a-1).
        let Some(focus) = self.focus.filter(|&f| self.tiling.contains(f)) else {
            return Effects::default();
        };
        let Some(old) = self.views.get(focus).cloned() else {
            return Effects::default();
        };
        let Some(selection) = self.selection(focus).cloned() else {
            return Effects::default();
        };
        let new = self.views.insert(View {
            cursor: None,
            ..old
        });
        if let Some(doc) = self.documents.get_mut(old.doc) {
            doc.add_view(new);
            let _ = doc.set_selection(new, selection);
        }
        // Its own copy of the view-scoped values, so its registry agrees
        // with the options it was copied with.
        self.options.copy_view(focus, new);
        if let Some(v) = self.views.get_mut(new) {
            v.options = self.options.resolve(Some(new), Some(old.doc));
        }
        self.tiling.split(focus, new, vertical);
        self.copy_jumps(focus, new);
        self.focus_to(Some(new));
        self.relayout();
        self.emit(EditorEvent::ViewOpened { view: new });
        Effects {
            resize: true,
            ..Effects::default()
        }
    }

    /// Shows only the focused view.
    pub(crate) fn only(&mut self) -> Effects {
        // A panel's pane never becomes a tile (Stage 13a-1).
        let Some(focus) = self.focus.filter(|&f| self.tiling.contains(f)) else {
            return Effects::default();
        };
        self.tiling.set_only(focus);
        self.relayout();
        Effects {
            resize: true,
            ..Effects::default()
        }
    }

    /// Focuses the next (or previous) view on screen.
    pub(crate) fn cycle_tile(&mut self, forward: bool) -> Effects {
        let shown = self.tiling.leaves();
        let Some(i) = self.focus.and_then(|f| shown.iter().position(|&v| v == f)) else {
            return Effects::default();
        };
        if shown.len() < 2 {
            return Effects::default();
        }
        let next = if forward {
            (i + 1) % shown.len()
        } else {
            (i + shown.len() - 1) % shown.len()
        };
        let _ = self.set_focus(shown[next]);
        Effects {
            selection: true,
            ..Effects::default()
        }
    }

    /// Places the views on screen and sizes them to their tiles, then
    /// scrolls each to its cursor.
    pub(crate) fn relayout(&mut self) {
        let (width, height) = self.view_area();
        let area = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        // Docks take their share first; floats lie over the whole area.
        let area = self.layout_panels(area);
        self.tiling
            .layout(area, &mut self.tiles, &mut self.separators);
        let tiles = std::mem::take(&mut self.tiles);
        for &(view, rect) in &tiles {
            if let Some(v) = self.views.get_mut(view) {
                (v.width, v.height) = (rect.width, rect.height);
            }
        }
        self.tiles = tiles;
        for i in 0..self.tiles.len() {
            let view = self.tiles[i].0;
            self.scroll(view);
        }
        for i in 0..self.panel_panes.len() {
            let view = self.panel_panes[i].0;
            self.scroll(view);
        }
    }

    pub fn focus(&self) -> Option<ViewId> {
        self.focus
    }

    pub fn document(&self, doc: DocumentId) -> Option<&Document> {
        self.documents.get(doc)
    }

    pub fn documents(&self) -> impl Iterator<Item = (DocumentId, &Document)> {
        self.documents.iter()
    }

    pub fn view(&self, view: ViewId) -> Option<&View> {
        self.views.get(view)
    }

    pub fn views(&self) -> impl Iterator<Item = (ViewId, &View)> {
        self.views.iter()
    }

    /// `view` and the document it shows.
    pub fn view_document(&self, view: ViewId) -> Option<(&View, &Document)> {
        let v = self.views.get(view)?;
        Some((v, self.documents.get(v.doc)?))
    }

    /// The selection of `view`.
    pub fn selection(&self, view: ViewId) -> Option<&Selection> {
        self.view_document(view)?.1.selection(view)
    }

    /// Replaces the selection of `view` if it is valid for its text.
    pub fn set_selection(&mut self, view: ViewId, selection: Selection) -> Result<(), EditorError> {
        self.document_of_mut(view)?
            .set_selection(view, selection)
            .map_err(EditorError::Commit)?;
        self.emit(EditorEvent::SelectionChanged { view });
        self.scroll(view);
        Ok(())
    }

    /// Commits `txn` to the document of `view`, on its behalf, as its own
    /// undo step at the current time ([`Document::commit_with`]). Returns
    /// the document's revision afterwards.
    pub fn commit(&mut self, view: ViewId, txn: Transaction) -> Result<Revision, EditorError> {
        let record = Record::step(self.now);
        let doc = self.document_of_mut(view)?;
        let before = doc.revision();
        let revision = doc
            .commit_with(view, txn, record)
            .map_err(EditorError::Commit)?;
        self.emit_document(view, before, true);
        self.scroll_focus();
        Ok(revision)
    }

    /// Undoes the last change to `view`'s document, on its behalf
    /// ([`Document::undo`]). `None` if there is nothing to undo.
    pub fn undo(&mut self, view: ViewId) -> Result<Option<Revision>, EditorError> {
        let doc = self.document_of_mut(view)?;
        let before = doc.revision();
        let result = doc.undo(view);
        self.emit_document(view, before, result.as_ref().is_ok_and(Option::is_some));
        self.scroll_focus();
        result.map_err(EditorError::Commit)
    }

    /// Redoes the change last undone in `view`'s document
    /// ([`Document::redo`]). `None` if there is nothing to redo.
    pub fn redo(&mut self, view: ViewId) -> Result<Option<Revision>, EditorError> {
        let doc = self.document_of_mut(view)?;
        let before = doc.revision();
        let result = doc.redo(view);
        self.emit_document(view, before, result.as_ref().is_ok_and(Option::is_some));
        self.scroll_focus();
        result.map_err(EditorError::Commit)
    }

    /// Moves `view`'s document to history node `node` ([`Document::goto`]).
    pub fn goto(&mut self, view: ViewId, node: NodeId) -> Result<Option<Revision>, EditorError> {
        let doc = self.document_of_mut(view)?;
        let before = doc.revision();
        let result = doc.goto(view, node);
        self.emit_document(view, before, result.as_ref().is_ok_and(Option::is_some));
        self.scroll_focus();
        result.map_err(EditorError::Commit)
    }

    /// Ends the open undo group of `view`'s document.
    pub fn checkpoint(&mut self, view: ViewId) -> Result<(), EditorError> {
        self.document_of_mut(view)?.checkpoint();
        Ok(())
    }

    /// Sets the home directory that `~` stands for at the start of a file
    /// name (`g f`; `None`: `~` is literal).
    pub fn set_home_dir(&mut self, home: Option<PathBuf>) {
        self.home_dir = home;
    }

    /// The time of the event being handled: the last one given to
    /// [`handle_at`](Self::handle_at).
    pub fn now(&self) -> Timestamp {
        self.now
    }

    /// The open prompt, if any.
    pub fn prompt(&self) -> Option<&Prompt> {
        self.prompt.as_ref()
    }

    /// The global tab width (a view may override it: see
    /// [`View::options`]).
    pub fn tab_width(&self) -> NonZeroU8 {
        self.options.resolve(None, None).tab_width
    }

    /// Sets the global `tab-width` option.
    pub fn set_tab_width(&mut self, width: NonZeroU8) {
        let _ = self.set_option(
            Scope::Global,
            OptionId::TAB_WIDTH,
            OptionValue::Int(i64::from(width.get())),
        );
    }

    /// The option registry and every scope's values.
    pub fn options(&self) -> &Options {
        &self.options
    }

    /// Registers an option (see [`Options::register`]). A removed owner
    /// registers nothing.
    pub fn register_option(
        &mut self,
        name: &str,
        owner: Owner,
        doc: &str,
        kind: OptionKind,
        default: OptionValue,
    ) -> Result<OptionId, OptionError> {
        self.owners
            .check(owner)
            .map_err(|_| OptionError::Retired(owner))?;
        self.options.register(name, owner, doc, kind, default)
    }

    /// Sets option `id` at `scope` and re-resolves every view's options.
    pub fn set_option(
        &mut self,
        scope: Scope,
        id: OptionId,
        value: OptionValue,
    ) -> Result<(), OptionError> {
        self.check_user_only(id)?;
        self.check_scope(scope)?;
        self.options.set(scope, id, value)?;
        self.refresh_options();
        Ok(())
    }

    /// Parses `value` for the option named `name` and sets it at `scope`.
    pub fn set_option_text(
        &mut self,
        scope: Scope,
        name: &str,
        value: &str,
    ) -> Result<(), OptionError> {
        let id = self
            .options
            .id(name)
            .ok_or_else(|| OptionError::Unknown(name.to_owned()))?;
        let value = self.options.parse(id, value)?;
        self.set_option(scope, id, value)
    }

    /// Removes the value of option `id` at `scope`.
    pub fn unset_option(&mut self, scope: Scope, id: OptionId) -> Result<(), OptionError> {
        self.check_user_only(id)?;
        self.check_scope(scope)?;
        self.options.unset(scope, id)?;
        self.refresh_options();
        Ok(())
    }

    /// `Err(UserOnly)` for a plugin setting a user-only option.
    fn check_user_only(&self, id: OptionId) -> Result<(), OptionError> {
        if self.plugin_acting().is_some() && OptionId::USER_ONLY.contains(&id) {
            let name = self.options.info(id).map_or("?", |i| i.name).to_owned();
            return Err(OptionError::UserOnly(name));
        }
        Ok(())
    }

    /// The value of option `id` as seen by `view` (view, document, global,
    /// default), or the global value without a view.
    pub fn option(&self, id: OptionId, view: Option<ViewId>) -> Option<OptionValue> {
        let doc = view.and_then(|v| self.views.get(v)).map(|v| v.doc);
        self.options.get(id, view, doc)
    }

    fn check_scope(&self, scope: Scope) -> Result<(), OptionError> {
        let exists = match scope {
            Scope::Global => true,
            Scope::View(v) => self.views.contains_key(v),
            Scope::Document(d) => self.documents.contains_key(d),
        };
        if exists {
            Ok(())
        } else {
            Err(OptionError::NoSuchScope)
        }
    }

    /// Re-resolves every view's options and every document's undo-group
    /// pause and size bound, then re-scrolls every view on screen (its
    /// layout follows the tab width and wrapping). A view off screen is
    /// re-scrolled when shown.
    pub(crate) fn refresh_options(&mut self) {
        let theme_name = match self.options.get(OptionId::THEME, None, None) {
            Some(OptionValue::Choice(i)) => crate::themes::BUILTIN_THEMES
                .get(usize::from(i))
                .copied()
                .unwrap_or("default"),
            _ => "default",
        };
        if self.theme.preset_name() != theme_name
            && let Some(styles) = crate::themes::builtin_theme(theme_name)
        {
            self.theme.set_preset(theme_name, styles);
            self.refresh_scope_styles();
        }
        self.recovery_key = match self.options.get(OptionId::PLUGIN_RECOVERY_KEY, None, None) {
            Some(OptionValue::Str(key)) => parse_key(&key).ok().map(keymap::normalize),
            _ => None,
        };
        for (id, view) in &mut self.views {
            view.options = self.options.resolve(Some(id), Some(view.doc));
        }
        let groups: Vec<(DocumentId, Duration, usize)> = self
            .documents
            .keys()
            .map(|d| (d, self.group_pause(Some(d)), self.group_max_bytes(Some(d))))
            .collect();
        for (d, pause, max_bytes) in groups {
            if let Some(doc) = self.documents.get_mut(d) {
                doc.set_group_pause(pause);
                doc.set_group_max_bytes(max_bytes);
            }
        }
        // The `syntax` options turn parsing off and on, `lsp` the servers;
        // no option changes a document's language.
        self.apply_options_to_documents();
        for i in 0..self.tiles.len() {
            let view = self.tiles[i].0;
            self.scroll(view);
        }
        if let Some(view) = self.focus.filter(|f| !self.tiling.contains(*f)) {
            self.scroll(view);
        }
    }

    /// Minimum severity for inline diagnostics on the cursor line (`inline-diagnostics-severity`).
    pub fn inline_diagnostics_severity(&self) -> crate::lsp::Severity {
        match self.option(OptionId::INLINE_DIAGNOSTICS_SEVERITY, self.focus) {
            Some(OptionValue::Choice(1)) => crate::lsp::Severity::Info,
            Some(OptionValue::Choice(2)) => crate::lsp::Severity::Warning,
            Some(OptionValue::Choice(3)) => crate::lsp::Severity::Error,
            _ => crate::lsp::Severity::Hint,
        }
    }

    /// Minimum severity for inline diagnostics on non-cursor lines (`inline-diagnostics-other-lines`).
    /// `None` when disabled.
    pub fn inline_diagnostics_other_lines(&self) -> Option<crate::lsp::Severity> {
        match self.option(OptionId::INLINE_DIAGNOSTICS_OTHER_LINES, self.focus) {
            Some(OptionValue::Choice(0)) => None,
            Some(OptionValue::Choice(1)) => Some(crate::lsp::Severity::Error),
            Some(OptionValue::Choice(3)) => Some(crate::lsp::Severity::Info),
            Some(OptionValue::Choice(4)) => Some(crate::lsp::Severity::Hint),
            _ => Some(crate::lsp::Severity::Warning),
        }
    }

    /// Maximum display columns for an inline diagnostic message (`inline-diagnostics-max-len`).
    pub fn inline_diagnostics_max_len(&self) -> usize {
        match self.option(OptionId::INLINE_DIAGNOSTICS_MAX_LEN, self.focus) {
            Some(OptionValue::Int(n)) if n >= 20 => n as usize,
            _ => 80,
        }
    }

    /// Prefix decoration style for inline diagnostics (`inline-diagnostics-prefix`).
    pub fn inline_diagnostics_prefix(&self) -> InlineDiagnosticsPrefix {
        match self.option(OptionId::INLINE_DIAGNOSTICS_PREFIX, self.focus) {
            Some(OptionValue::Choice(1)) => InlineDiagnosticsPrefix::Icons,
            Some(OptionValue::Choice(2)) => InlineDiagnosticsPrefix::Minimal,
            Some(OptionValue::Choice(3)) => InlineDiagnosticsPrefix::Ascii,
            _ => InlineDiagnosticsPrefix::Helix,
        }
    }

    /// Hover and completion popup border style (`popup-border`).
    pub fn popup_border(&self) -> CmdlineBorder {
        match self.option(OptionId::POPUP_BORDER, None) {
            Some(OptionValue::Choice(1)) => CmdlineBorder::Single,
            Some(OptionValue::Choice(2)) => CmdlineBorder::Double,
            Some(OptionValue::Choice(3)) => CmdlineBorder::Heavy,
            Some(OptionValue::Choice(4)) => CmdlineBorder::None,
            _ => CmdlineBorder::Rounded,
        }
    }

    /// Whether to show compact LSP error/warning counts on the status line (`statusline-diagnostics`).
    pub fn statusline_diagnostics(&self) -> bool {
        self.option(OptionId::STATUSLINE_DIAGNOSTICS, None) != Some(OptionValue::Bool(false))
    }

    /// Separator between statusline segments (`statusline-separator`).
    pub fn statusline_separator(&self) -> StatuslineSeparator {
        match self.option(OptionId::STATUSLINE_SEPARATOR, None) {
            Some(OptionValue::Choice(1)) => StatuslineSeparator::Pipe,
            Some(OptionValue::Choice(2)) => StatuslineSeparator::Dot,
            Some(OptionValue::Choice(3)) => StatuslineSeparator::Arrow,
            _ => StatuslineSeparator::Plain,
        }
    }

    /// Whether Neovide-style smooth cursor animation is enabled (`gui-cursor-animation`).
    pub fn gui_cursor_animation(&self) -> bool {
        self.option(OptionId::GUI_CURSOR_ANIMATION, None) != Some(OptionValue::Bool(false))
    }

    /// Cycles to the next (`forward = true`) or previous built-in theme preset.
    pub fn cycle_theme(&mut self, forward: bool) -> Effects {
        let themes = crate::themes::BUILTIN_THEMES;
        let current = self.theme.preset_name();
        let idx = themes.iter().position(|&n| n == current).unwrap_or(0);
        let next = if forward {
            (idx + 1) % themes.len()
        } else {
            (idx + themes.len() - 1) % themes.len()
        };
        let name = themes[next];
        let _ = self.set_option(
            Scope::Global,
            OptionId::THEME,
            OptionValue::Choice(next as u16),
        );
        self.notify_toast(
            ToastLevel::Info,
            Some("Theme"),
            format!("Switched to {name}"),
        )
        .or(Effects {
            markers: true,
            syntax: true,
            ..Effects::default()
        })
    }

    /// Sets the active built-in theme preset by name, or reports available themes if `None`.
    pub fn theme_command(&mut self, name: Option<&str>) -> Effects {
        let Some(name) = name.map(str::trim).filter(|s| !s.is_empty()) else {
            let current = self.theme.preset_name().to_owned();
            let list = crate::themes::BUILTIN_THEMES.join(", ");
            return self.notify_toast(
                ToastLevel::Info,
                Some("Theme"),
                format!("Active: {current} ({list})"),
            );
        };
        match self.set_option_text(Scope::Global, "theme", name) {
            Ok(()) => self
                .notify_toast(
                    ToastLevel::Success,
                    Some("Theme"),
                    format!("Applied {name}"),
                )
                .or(Effects {
                    markers: true,
                    syntax: true,
                    ..Effects::default()
                }),
            Err(e) => self.notify_toast(ToastLevel::Error, Some("Theme"), e),
        }
    }

    /// Toggles Helix-style inline diagnostics (`all` <-> `off`).
    pub fn toggle_inline_diagnostics(&mut self) -> Effects {
        let scope = self.focus.map_or(Scope::Global, Scope::View);
        let current = self.option(OptionId::INLINE_DIAGNOSTICS, self.focus);
        let (next, label) = if current == Some(OptionValue::Choice(0)) {
            (OptionValue::Choice(2), "Inline diagnostics: all")
        } else {
            (OptionValue::Choice(0), "Inline diagnostics: off")
        };
        let _ = self.set_option(scope, OptionId::INLINE_DIAGNOSTICS, next);
        self.notify_toast(ToastLevel::Info, Some("Diagnostics"), label)
            .or(Effects {
                markers: true,
                ..Effects::default()
            })
    }

    /// Runs `:notify [info|success|warn|error] <message>`.
    pub fn notify_command(&mut self, arg: Option<&str>) -> Effects {
        let raw = arg.unwrap_or("").trim();
        if raw.is_empty() {
            return self.notify("usage: notify [info|success|warn|error] <message>");
        }
        let (level, text) = match raw.split_once(char::is_whitespace) {
            Some((first, rest)) => match ToastLevel::from_name(first) {
                Some(lvl) => (lvl, rest.trim()),
                None => (ToastLevel::Info, raw),
            },
            None => (ToastLevel::Info, raw),
        };
        if text.is_empty() {
            return self.notify("usage: notify [info|success|warn|error] <message>");
        }
        match self.toast_level(Owner::BUILTIN, level, Some(level.label()), text, None, None) {
            Ok((_, fx)) => fx,
            Err(e) => self.notify(e),
        }
    }

    /// Shows a summary of recent notifications.
    pub fn notifications_command(&mut self) -> Effects {
        let count = self.toasts.history.len();
        if count == 0 {
            return self.notify_toast(
                ToastLevel::Info,
                Some("Notifications"),
                "No recent notifications",
            );
        }
        let last = &self.toasts.history[count - 1];
        let prefix = last
            .title
            .as_deref()
            .map_or_else(String::new, |t| format!("{t}: "));
        self.notify_toast(
            last.level,
            Some("History"),
            format!("[{count}] {prefix}{}", last.text),
        )
    }

    /// Nanoseconds the last key-driven commit took (instrumentation; not
    /// editor state, and not reproduced by replay).
    pub fn last_commit_ns(&self) -> u64 {
        self.last_commit_ns
    }

    /// The status message: the last command's error, or empty.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Shows `message` on the status line (the frontend reporting on a
    /// request, e.g. a copy too large for the system clipboard).
    pub fn notify(&mut self, message: impl fmt::Display) -> Effects {
        Effects {
            message: self.report(Some(message)),
            ..Effects::default()
        }
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    /// The screen size, `(width, height)`.
    pub fn screen(&self) -> (u16, u16) {
        self.screen
    }

    /// [`handle`](Self::handle)s `event` as happening at `now` (nanoseconds
    /// since an epoch the frontend chooses; a trace's `t_ns`). Undo groups
    /// end when typing pauses for longer than the document's group pause.
    ///
    /// Anything due by `now` ([`deadline`](Self::deadline)) happens first,
    /// as if [`tick_at`](Self::tick_at) had been called at its time: a
    /// replay of the same events at the same times makes the same
    /// requests, whether or not the frontend ticked.
    pub fn handle_at(&mut self, event: &Event, now: Timestamp) -> Effects {
        let fx = self.fire_due(now);
        self.now = now;
        fx.or(self.handle(event))
    }

    /// Applies one input event to the focused view (resizes and Ctrl+Q also
    /// without one) and scrolls the focused view so its primary cursor's
    /// line is visible. Never panics; a failed command changes nothing and
    /// sets the message. The event happens at the last time given to
    /// [`handle_at`](Self::handle_at).
    pub fn handle(&mut self, event: &Event) -> Effects {
        self.delivering(|ed| ed.handle_inner(event))
    }

    fn handle_inner(&mut self, event: &Event) -> Effects {
        // A macro records what the user sends, before it is handled.
        let note = self.record_event(event);
        let mut fx = match event {
            Event::Resize { width, height } => {
                self.screen = (*width, *height);
                // Labels were laid out for the old size (Stage 11b-2).
                if self.labels.take().is_some() {
                    self.cancel_input();
                }
                // Views not on screen take the whole area, as they would
                // when shown alone.
                let (w, h) = self.view_area();
                for view in self.views.values_mut() {
                    (view.width, view.height) = (w, h);
                }
                self.relayout();
                self.emit(EditorEvent::Resized {
                    width: *width,
                    height: *height,
                });
                Effects {
                    resize: true,
                    ..Effects::default()
                }
            }
            // The terminal's focus (Stage 13a-2): an event for hooks only.
            Event::Focus { gained } => {
                self.emit(if *gained {
                    EditorEvent::FocusGained
                } else {
                    EditorEvent::FocusLost
                });
                Effects::default()
            }
            // A paste is one transaction and its own undo step (PLAN 2.9);
            // into the prompt, its text (not into a yes/no question).
            Event::Paste { text } if self.input_mode() == ModeId::PICKER => self.picker_type(text),
            // Into a terminal taking keys, its program's (Stage 13d-2).
            Event::Paste { text }
                if self.prompt.is_none() && self.input_mode() == ModeId::TERMINAL =>
            {
                self.terminal_paste(text).unwrap_or_default()
            }
            Event::Paste { text } => match self.prompt.as_mut() {
                Some(p) if !p.kind().is_question() => match prompt_paste(p.kind(), text) {
                    Ok(text) => {
                        p.insert(text);
                        Effects {
                            prompt: true,
                            ..Effects::default()
                        }
                    }
                    Err(lines) => self.notify(format_args!(
                        "a shell command is one line; the paste has {lines}, nothing pasted"
                    )),
                },
                Some(_) => Effects::default(),
                None => match self.focus {
                    Some(view) => {
                        self.edit(view, false, |t, sel, _| Transaction::insert(t, sel, text))
                    }
                    None => Effects::default(),
                },
            },
            Event::Key(key) => self.key(*key),
        };
        if let Some(note) = note {
            fx = fx.or(self.notify(note));
        }
        // Jump labels the event made stale (a paste, a reply) stop
        // waiting (Stage 11b-2 review).
        fx.pending |= self.drop_stale_labels();
        // The search prompt's input changed: search again.
        fx = fx.or(self.search_incremental());
        // A `cd` line's directory changed: list it for the suggestions.
        self.request_dir_listing();
        if let Some(view) = self.focus {
            if self.prompt.is_none() {
                fx = fx.or(self.enforce_min(view));
            }
            fx.scroll |= self.scroll(view);
        }
        fx.scroll |= self.sync_visible();
        // Live-filter an open completion popup as the user continues typing
        // or backspacing within the same word (zero-latency Helix feel).
        fx.popup |= self.update_completion_popup();
        // A popup whose cursor, text, or view changed is gone.
        fx.popup |= self.drop_stale_popup();
        // A key awaited since an earlier event, whose document or
        // selection changed, is no longer awaited; one asked for now is
        // stamped with what this event left.
        fx.pending |= self.settle_input();
        // Typing in insert mode (re)starts auto-completion's pause; any
        // other key or a paste ends it.
        self.note_auto_completion(event, fx.text);
        // Typing in a linked range asks for the ranges to mirror it to.
        self.note_linked_editing(event, fx.text);
        // A move, an edit or a mode change hides the cursor word's
        // occurrences and starts their pause again.
        if fx.selection || fx.mode || fx.text || fx.prompt || fx.picker {
            self.schedule_occurrences();
        }
        fx.requests = !self.requests.is_empty();
        fx
    }

    /// Resolves `key` in the input mode's keymap and runs what it is bound
    /// to; an unbound printable key is typed in a mode that inserts
    /// unbound keys. No key is handled anywhere else (PLAN 2.11).
    fn key(&mut self, key: KeyEvent) -> Effects {
        // The recovery key, before anything a plugin could have bound or
        // be waiting on (owner review of 12c).
        if self.is_recovery_key(key) {
            self.keymap.cancel();
            return self.recover_plugins();
        }
        // A command waiting for the next key takes it first (Stage 11b-1).
        if let Some(fx) = self.feed_input(key) {
            return fx;
        }
        // The keys so far, to label an argument this key may ask for.
        let mut keys: KeySeq = self.keymap.pending().iter().copied().collect();
        keys.push(normalize(key));
        let timeout_ns = self.sequence_timeout_ns();
        let mut fx = Effects::default();
        // Hover text is dismissed by the next key, which then acts as
        // usual (Stage 10).
        if self.hover_open() {
            fx.popup = self.close_popup();
        }
        // The completion list's layer resolves first; a key it does not
        // bind closes the list and acts as usual. With a sequence pending
        // in the view's mode the list just closes (the sequence goes on).
        // A chord the key does not continue runs its prefix's own binding
        // first, as in every mode; if that closes the list, the key starts
        // over in the view's mode.
        if self.completion_open() {
            if matches!(self.keymap.pending_mode(), None | Some(ModeId::COMPLETION)) {
                let resolved = self
                    .keymap
                    .feed(ModeId::COMPLETION, key, self.now, timeout_ns);
                if let Some(action) = resolved.first {
                    fx = fx.or(self.run_action(&action));
                }
                if self.completion_open() {
                    match resolved.step {
                        Step::Run(action) => return fx.or(self.run_action(&action)),
                        Step::Pending | Step::Cancelled => {
                            fx.pending = true;
                            return fx;
                        }
                        Step::Unbound => {}
                    }
                } else {
                    self.keymap.cancel();
                }
            }
            let keep_for_live_filter = match key.code {
                KeyCode::Char(c) if !key.modifiers.ctrl && !key.modifiers.alt => {
                    c.is_alphanumeric() || c == '_'
                }
                KeyCode::Backspace if !key.modifiers.ctrl && !key.modifiers.alt => true,
                _ => false,
            };
            if !keep_for_live_filter {
                fx.popup |= self.close_popup();
            }
        }
        // The output pane's layer (Stage 11c-1) resolves before normal
        // mode, as the completion list's does; a key it does not bind acts
        // as usual. A sequence pending in normal mode goes on there.
        if self.compilation_layer()
            && matches!(self.keymap.pending_mode(), None | Some(ModeId::COMPILATION))
        {
            let resolved = self
                .keymap
                .feed(ModeId::COMPILATION, key, self.now, timeout_ns);
            if let Some(action) = resolved.first {
                fx = fx.or(self.run_action(&action));
            }
            match resolved.step {
                Step::Run(action) => return fx.or(self.run_action(&action)),
                Step::Pending | Step::Cancelled => {
                    fx.pending = true;
                    return fx;
                }
                Step::Unbound => {}
            }
        }
        // Read after the completion layer, whose prefix may change it.
        let mut mode = self.input_mode();
        let focus = self.focus;
        // The focused pane's and its buffer's local layers (Stage 13a-1).
        let local = self
            .focus
            .and_then(|v| self.views.get(v).map(|view| (v, view.doc)));
        let mut resolved = self.keymap.feed_in(mode, local, key, self.now, timeout_ns);
        // A sequence abandoned unbound in a terminal pane: its keys go to
        // the program first, in order (Stage 13d-2 D7: `esc` then `x`
        // beside an `esc esc` binding).
        let dropped = self.keymap.take_dropped();
        if self.modes.flags(mode).terminal_unbound && !dropped.is_empty() {
            fx = fx.or(self.terminal_keys(&dropped));
        }
        if let Some(action) = resolved.first.take() {
            fx = fx.or(self.run_action(&action));
            // The prefix's action waits for an argument (`f` beside an
            // `f z` chord): the key is that argument (backlog B15).
            if let Some(arg) = self.feed_input(key) {
                self.keymap.cancel();
                return fx.or(arg);
            }
            // The prefix's action changed the mode (or opened a prompt) or
            // the focus: the key was resolved for the old pane and mode; it
            // starts over in the new ones, with the new pane's timeout
            // (Stage 11a).
            let now_mode = self.input_mode();
            if now_mode != mode || self.focus != focus {
                self.keymap.cancel();
                mode = now_mode;
                let local = self
                    .focus
                    .and_then(|v| self.views.get(v).map(|view| (v, view.doc)));
                let timeout_ns = self.sequence_timeout_ns();
                resolved = self.keymap.feed_in(mode, local, key, self.now, timeout_ns);
            }
        }
        match resolved.step {
            Step::Run(action) => fx = fx.or(self.run_action(&action)),
            Step::Pending => fx.pending = true,
            // An abandoned sequence drops the prefixes typed for it
            // (Helix clears the register once no keys are pending).
            Step::Cancelled => {
                self.count = None;
                self.selected_register = None;
                fx.pending = true;
            }
            Step::Unbound => fx = fx.or(self.unbound(mode, key)),
        }
        self.label_input(keys);
        fx
    }

    fn run_action(&mut self, action: &Action) -> Effects {
        let count = self.count.take();
        // `"x` selected a register for this command, whatever it is
        // (Helix's `selected_register`).
        self.command_register = self.selected_register.take();
        let cx = Context {
            view: None,
            count,
            arg: action.arg.as_deref(),
        };
        let fx = match action.acting {
            Some(plugin) => self.acting_as(plugin, |ed| ed.run(action.command, &cx)),
            None => self.run(action.command, &cx),
        };
        self.command_register = None;
        if self.count.is_some() {
            Effects {
                pending: true,
                ..fx
            }
        } else {
            fx
        }
    }

    fn unbound(&mut self, mode: ModeId, key: KeyEvent) -> Effects {
        self.count = None;
        self.selected_register = None;
        // A terminal pane's program takes every unbound key (Stage 13d-2).
        if self.modes.flags(mode).terminal_unbound {
            return self.terminal_keys(&[key]);
        }
        // A plugin's mode that leaves `esc` unbound still has a way out
        // (owner audit 2026-11-29; a 12c deferred minor): back to normal.
        if key == KeyEvent::plain(KeyCode::Esc)
            && self
                .modes
                .info(mode)
                .is_some_and(|m| owner::is_plugin(m.owner))
            && let Some(view) = self.focus
            && self.view(view).is_some_and(|v| v.mode() == mode)
        {
            return self.set_mode(view, ModeId::NORMAL);
        }
        let printable = match key.code {
            KeyCode::Char(c) if !key.modifiers.ctrl && !key.modifiers.alt => Some(c),
            _ => None,
        };
        if mode == ModeId::SURFACE {
            return self.surface_key(key);
        }
        match printable {
            Some(c) if mode == ModeId::PICKER => {
                let mut buf = [0; 4];
                self.picker_type(c.encode_utf8(&mut buf))
            }
            Some(c) if self.modes.flags(mode).insert_unbound => {
                let mut buf = [0; 4];
                let s: &str = c.encode_utf8(&mut buf);
                match (self.prompt.as_mut(), self.focus) {
                    (Some(p), _) => {
                        p.insert(s);
                        Effects {
                            prompt: true,
                            ..Effects::default()
                        }
                    }
                    (None, Some(view)) => {
                        let pairs = self.auto_pairs_enabled(view);
                        if matches!(c, ')' | ']' | '}')
                            && self.view(view).is_some_and(|v| v.mode() == ModeId::INSERT)
                            && let Some(fx) = self.type_closer(view, c, pairs)
                        {
                            return fx;
                        }
                        if matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '\'' | '"' | '`')
                            && pairs
                        {
                            return self.edit(view, true, |t, sel, _| {
                                Transaction::type_delimiter(t, sel, c)
                            });
                        }
                        self.edit(view, true, |t, sel, _| Transaction::insert(t, sel, s))
                    }
                    (None, None) => Effects::default(),
                }
            }
            // Where unbound keys are typed, other unbound keys are quiet.
            _ if self.modes.flags(mode).insert_unbound => Effects::default(),
            _ => self.notify(format_args!("{} is not bound", key_name(key))),
        }
    }

    // ---- commands used by the key map ----

    fn auto_pairs_enabled(&self, view: ViewId) -> bool {
        self.view(view).is_some_and(|v| v.mode() == ModeId::INSERT)
            && self.option(OptionId::AUTO_PAIRS, Some(view)) == Some(OptionValue::Bool(true))
    }

    /// Builds a transaction for `view` with `make` and commits it at the
    /// current time; `group`: as typing, which may join the open undo group.
    pub(crate) fn edit(
        &mut self,
        view: ViewId,
        group: bool,
        make: impl FnOnce(&Text, &Selection, LineEnding) -> Result<Transaction, TransactionError>,
    ) -> Effects {
        let record = Record {
            time: self.now,
            group,
        };
        let Ok(doc) = self.document_of_mut(view) else {
            return Effects::default();
        };
        let before = doc.revision();
        let version = doc.selection_version(view);
        let mut commit_ns = None;
        let result = match doc.selection(view) {
            Some(sel) => make(doc.text(), sel, doc.line_ending())
                .map_err(CommitError::from)
                .and_then(|txn| {
                    let start = Instant::now();
                    let r = doc.commit_with(view, txn, record);
                    commit_ns = Some(u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX));
                    r
                }),
            None => Err(CommitError::NoSuchView(view)),
        };
        let moved = version != doc.selection_version(view);
        if let Some(ns) = commit_ns {
            self.last_commit_ns = ns;
        }
        let changed = result.as_ref().is_ok_and(|&after| after != before);
        if changed {
            self.emit_document(view, before, true);
        } else if moved {
            self.emit(EditorEvent::SelectionChanged { view });
        }
        let error = result.err().map(|e| self.commit_error_text(view, &e));
        Effects {
            text: changed,
            selection: changed || moved,
            message: self.report(error),
            ..Effects::default()
        }
    }

    /// Applies `motion` to every range of `view`'s selection, with the
    /// view's layout answering column questions on long lines.
    pub(crate) fn motion(&mut self, view: ViewId, motion: Motion, movement: Movement) -> Effects {
        self.with_layout(view, |ed, layout| {
            ed.reselect(view, |text, sel| {
                motion.apply_with(text, sel, movement, layout)
            })
        })
    }

    /// Runs `f` with `view`'s layout brought up to date with its document
    /// (taken out of the view meanwhile, so `f` may use the editor).
    pub(crate) fn with_layout<R>(
        &mut self,
        view: ViewId,
        f: impl FnOnce(&mut Editor, &mut Layout) -> R,
    ) -> R {
        let mut layout = match self.views.get_mut(view) {
            Some(v) => {
                let doc = self.documents.get(v.doc);
                let config = doc.map_or_else(|| v.layout.config(), |doc| v.layout_config(doc));
                let mut layout = std::mem::replace(&mut v.layout, Layout::new(config));
                layout.set_config(config);
                if let Some(doc) = doc {
                    layout.sync(doc);
                }
                layout
            }
            None => Layout::new(LayoutConfig {
                tab_width: Self::DEFAULT_TAB_WIDTH,
                wrap: None,
            }),
        };
        let result = f(self, &mut layout);
        if let Some(v) = self.views.get_mut(view) {
            v.layout = layout;
        }
        result
    }

    /// Adds a cursor one line below the last range (or above the first), at
    /// its goal column, as the new primary.
    pub(crate) fn add_cursor(&mut self, view: ViewId, direction: Direction) -> Effects {
        let tab_width = self
            .views
            .get(view)
            .map_or(Self::DEFAULT_TAB_WIDTH, |v| v.options.tab_width);
        let block = self.block_cursor(view);
        self.with_layout(view, |ed, layout| {
            ed.reselect(view, |text, sel| {
                let ranges = sel.ranges();
                let from = match direction {
                    Direction::Forward => ranges[ranges.len() - 1],
                    Direction::Backward => ranges[0],
                };
                let motion = Motion::Vertical {
                    count: 1,
                    direction,
                    tab_width,
                };
                let at = if block {
                    mode::cursor_grapheme(text, from)?
                } else {
                    from.head()
                };
                let start = Range::point(at).with_goal_column(from.goal_column());
                let range = motion.apply_range_with(text, start, Movement::Move, layout)?;
                Ok::<_, TextError>(sel.with_range(range))
            })
        })
    }

    /// Keeps only the primary selection.
    pub(crate) fn collapse_to_primary(&mut self, view: ViewId) -> Effects {
        self.reselect(view, |_, sel| Ok::<_, Infallible>(sel.primary_only()))
    }

    /// Undo (`redo` false) or redo for the key map: reports a change, or
    /// that there is nothing to do, in the message.
    pub(crate) fn history_step(&mut self, view: ViewId, redo: bool) -> Effects {
        let Ok(doc) = self.document_of_mut(view) else {
            return Effects::default();
        };
        let before = doc.revision();
        let result = if redo { doc.redo(view) } else { doc.undo(view) };
        let (moved, changed) = match result {
            Ok(Some(after)) => (true, after != before),
            _ => (false, false),
        };
        self.emit_document(view, before, moved);
        let message = match result {
            Ok(Some(_)) => None,
            Ok(None) if redo => Some("already at the newest change".to_owned()),
            Ok(None) => Some("already at the oldest change".to_owned()),
            Err(e) => Some(self.commit_error_text(view, &e)),
        };
        Effects {
            text: changed,
            selection: moved,
            message: self.report(message),
            ..Effects::default()
        }
    }

    /// Replaces `view`'s selection with `make`'s result, validated. Ends
    /// the open undo group even if the selection does not change: a motion
    /// is a boundary.
    fn reselect<E: fmt::Display>(
        &mut self,
        view: ViewId,
        make: impl FnOnce(&Text, &Selection) -> Result<Selection, E>,
    ) -> Effects {
        let Ok(doc) = self.document_of_mut(view) else {
            return Effects::default();
        };
        doc.checkpoint();
        let Some(current) = doc.selection(view) else {
            return Effects::default();
        };
        let result = match make(doc.text(), current) {
            Ok(next) if next == *current => Ok(false),
            Ok(next) => doc
                .set_selection(view, next)
                .map(|()| true)
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        let changed = result.as_ref().is_ok_and(|&c| c);
        if changed {
            self.emit(EditorEvent::SelectionChanged { view });
        }
        Effects {
            selection: changed,
            message: self.report(result.err()),
            ..Effects::default()
        }
    }

    /// Queues the events of a change to `view`'s document since revision
    /// `before` (see [`Editor::emit_change`]).
    fn emit_document(&mut self, view: ViewId, before: Revision, selection: bool) {
        if let Some(doc) = self.views.get(view).map(|v| v.doc) {
            let after = self.documents.get(doc).map_or(before, Document::revision);
            self.emit_change(view, doc, before, after, selection);
        }
    }

    /// Sets the message to `error`, or clears it. Returns whether it changed.
    fn report(&mut self, error: Option<impl fmt::Display>) -> bool {
        let next = error.map(|e| e.to_string()).unwrap_or_default();
        if !next.is_empty() && self.replaying() {
            self.macros.last_message = Some(next.clone());
        }
        let changed = next != self.message;
        self.message = next;
        self.message_serial += u64::from(changed);
        changed
    }

    /// A count of status-message changes: equal before and after a call
    /// if the call left the message as it was.
    pub fn message_serial(&self) -> u64 {
        self.message_serial
    }

    // ---- internals ----

    fn document_of_mut(&mut self, view: ViewId) -> Result<&mut Document, EditorError> {
        let doc = self
            .views
            .get(view)
            .ok_or(EditorError::NoSuchView(view))?
            .doc;
        self.documents
            .get_mut(doc)
            .ok_or(EditorError::NoSuchDocument(doc))
    }

    /// The text area of a view on the current screen: all but the status row.
    fn view_area(&self) -> (u16, u16) {
        (self.screen.0, self.screen.1.saturating_sub(1))
    }

    /// Scrolls the focused view, then brings every other view on screen
    /// up to date with its document ([`sync_visible`](Self::sync_visible)).
    fn scroll_focus(&mut self) {
        if let Some(focus) = self.focus {
            self.scroll(focus);
        }
        self.sync_visible();
    }

    /// Re-scrolls every view on screen whose layout is behind its
    /// document's revision: another view's edit, undo or redo moved its
    /// selection and may have removed the lines it showed. Afterwards each
    /// visible view has a current layout, a top line inside the text, and
    /// its cursor's location (Stage 7c review R2). Views off screen are
    /// synchronized when shown. Returns whether any view scrolled. O(views
    /// on screen) when nothing changed.
    fn sync_visible(&mut self) -> bool {
        let mut scrolled = false;
        // Tiles, then panel panes, by index: no list made per event.
        let (tiles, panes) = (self.tiles.len(), self.panel_panes.len());
        for i in 0..tiles + panes {
            let view = if i < tiles {
                self.tiles[i].0
            } else {
                self.panel_panes[i - tiles].0
            };
            let stale = self.views.get(view).is_some_and(|v| {
                self.documents
                    .get(v.doc)
                    .is_some_and(|d| v.layout.revision() != d.revision())
            });
            if stale {
                scrolled |= self.scroll(view);
            }
        }
        scrolled
    }

    /// The focused view's sequence timeout, in nanoseconds: its
    /// `terminal-esc-timeout-ms` for a pending `esc` in the terminal mode
    /// (a lone `esc` goes to the program soon), else its
    /// `sequence-timeout-ms` (DECISIONS 174: a two-key prefix there needs
    /// a person's time).
    fn sequence_timeout_ns(&self) -> u64 {
        let options = self
            .focus
            .and_then(|v| self.views.get(v))
            .map_or_else(ViewOptions::default, |v| v.options);
        let esc_in_terminal = self.keymap.pending_mode() == Some(ModeId::TERMINAL)
            && self
                .keymap
                .pending()
                .first()
                .is_some_and(|k| *k == KeyEvent::plain(KeyCode::Esc));
        let ms = if esc_in_terminal {
            options.terminal_esc_timeout_ms
        } else {
            options.sequence_timeout_ms
        };
        ms.saturating_mul(1_000_000)
    }

    /// The only writer of `self.focus` (Stage 11a). A real change of focus,
    /// to another view or to none, drops a pending key sequence, the
    /// count and a selected register: they were typed for the pane that
    /// had focus. A view that does not show `*compilation*` becomes the
    /// source pane, where errors open (Stage 11c-1).
    fn focus_to(&mut self, view: Option<ViewId>) {
        let moved = self.focus != view;
        if moved {
            // A view taking the focus takes the keys from a surface.
            self.focused_surface = None;
            self.keymap.cancel();
            self.count = None;
            self.selected_register = None;
            self.cancel_input();
            self.note_panel_focus(self.focus, view);
        }
        self.focus = view;
        if moved && let Some(v) = view {
            self.emit(EditorEvent::ViewFocused { view: v });
        }
        self.stamp_focus();
        if let Some(v) = view
            && self
                .views
                .get(v)
                .is_some_and(|shown| !self.is_compilation(shown.doc))
        {
            self.source_view = Some(v);
        }
    }

    /// Focus a remaining view if the focused one is gone: one on screen if
    /// any, else any view, shown.
    fn refocus(&mut self) {
        let before = self
            .focus_after_close
            .take()
            .filter(|&v| self.tiling.contains(v));
        if let Some(gone) = self.focus.filter(|&v| !self.views.contains_key(v)) {
            // A pane closed: back where its panel took the focus from.
            // Else the tile before the closed one (Helix), else a tile,
            // else a hidden view that can be a tile (a panel's pane
            // cannot).
            let next = self
                .focus_after_pane(gone)
                .or(before)
                .or_else(|| self.tiling.leaves().first().copied())
                .or_else(|| self.hidden_tile_view())
                .or_else(|| self.views.keys().next());
            self.focus_to(next);
            if let Some(view) = self.focus {
                self.show(view);
            }
        }
        // The last tile closed while a panel had the focus (a terminal
        // tab's program ended under the dock): a hidden view fills the
        // screen again, the focus staying in the panel (DECISIONS 174).
        if self.tiling.leaves().is_empty()
            && let Some(view) = self.hidden_tile_view()
        {
            self.tiling.set_only(view);
        }
        self.relayout();
    }

    /// `view`'s tile is about to close: if it has the focus, the tile
    /// before it takes it (Helix's `Tree::prev`), unless an earlier one
    /// of the same close already chose (the views of a closed document).
    fn note_focus_after_close(&mut self, view: ViewId) {
        if self.focus == Some(view) || self.focus_after_close == Some(view) {
            self.focus_after_close = self.tiling.before(view);
        }
    }

    /// A view not on screen that is not a panel's pane, if any.
    fn hidden_tile_view(&self) -> Option<ViewId> {
        self.views.keys().find(|&v| {
            !self.tiling.contains(v) && !self.is_panel_view(v) && !self.shown_to_other_client(v)
        })
    }

    /// Scrolls `view` by the least amount that shows its primary cursor
    /// (its row, and without wrapping its column), after bringing the
    /// view's [`Layout`] up to date; records where the cursor is
    /// ([`View::cursor`]). Returns whether the view scrolled. O(log n +
    /// view size), plus walks from the layout's nearest marks (see
    /// [`crate::layout`]).
    fn scroll(&mut self, view: ViewId) -> bool {
        // The primary cursor: the block's grapheme in normal mode.
        let Some(head) = self.cursor_position(view) else {
            return false;
        };
        // A cursor on a hidden line opens the folds hiding it (ADR-015).
        if let Some(doc) = self
            .views
            .get(view)
            .and_then(|v| self.documents.get_mut(v.doc))
            && !doc.display().lines().hidden().is_empty()
        {
            let (layers, text) = doc.display_mut();
            if let Ok(line) = text.line_of_offset(head) {
                layers.reveal_line(text, line);
            }
        }
        let Some(v) = self.views.get_mut(view) else {
            return false;
        };
        let Some(doc) = self.documents.get(v.doc) else {
            return false;
        };
        let text = doc.text();
        v.layout.set_config(v.layout_config(doc));
        v.layout.sync(doc);
        let Some(loc) = v.layout.locate(text, head) else {
            return false;
        };
        let plain = v.layout.is_plain();
        // The text area: the gutter takes the columns left of it.
        let width = usize::from(v.geometry(doc).text_width);
        let height = usize::from(v.height);
        let (old_top, old_row, old_left) = (v.top, v.top_row, v.left);
        if !plain {
            // Folds or blocks: scroll by display rows, wrapped or not.
            if v.options.soft_wrap {
                v.left = 0;
            }
            let margin = usize::from(v.options.scrolloff).min(height.saturating_sub(1) / 2);
            let row = v.layout.display_row(loc.line, loc.row);
            v.scroll_display(text, (loc.line, row), height, margin);
        }
        if v.options.soft_wrap {
            if plain {
                v.left = 0;
                let margin = usize::from(v.options.scrolloff).min(height.saturating_sub(1) / 2);
                v.scroll_rows(text, (loc.line, loc.row), height, margin);
            }
        } else {
            if plain {
                v.top_row = 0;
            }
            let column = loc.column;
            // The whole cursor grapheme, not just its first column: a
            // grapheme cut by the edge is drawn as blanks (a review on
            // `stage-11b`: `日` at the last text column showed as a blank).
            let cells = cursor_cells(text, head, column, v.options.tab_width);
            if width > 0 {
                if column < v.left {
                    v.left = column;
                } else if column + cells > v.left + width {
                    // Wider than the text area: its start stays visible.
                    v.left = (column + cells - width).min(column);
                }
            }
            if height > 0 && plain {
                let margin = usize::from(v.options.scrolloff).min(height.saturating_sub(1) / 2);
                if loc.line < v.top + margin {
                    v.top = loc.line.saturating_sub(margin);
                } else if loc.line + margin >= v.top + height {
                    let max_top = text.line_count().saturating_sub(height);
                    v.top = (loc.line + margin + 1).saturating_sub(height).min(max_top);
                }
            }
            // Visible long lines get marks up to the left column, so a
            // renderer starts drawing them near it.
            v.layout.extend_visible(text, v.top, height, v.left);
        }
        v.cursor = Some(loc);
        (v.top, v.top_row, v.left) != (old_top, old_row, old_left)
    }
}

/// The cells horizontal scrolling keeps visible for a cursor at `head`
/// (display column `column`): the grapheme's width, at least 1. A tab, a
/// line break and the end of the text count as 1: a tab cut by the edge
/// keeps its visible cells, and a line end is drawn as one cell.
/// Allocation-free unless the grapheme spans two rope chunks.
fn cursor_cells(text: &Text, head: usize, column: usize, tab_width: NonZeroU8) -> usize {
    let Some(g) = text
        .graphemes(head, Direction::Forward)
        .ok()
        .and_then(|mut g| g.next())
    else {
        return 1;
    };
    if g == "\t" || g.starts_with(['\n', '\r']) {
        return 1;
    }
    crate::width::grapheme_width(&g, column, tab_width).max(1)
}

impl View {
    /// The layout this view's options and text width ask for, showing
    /// `doc` (wrapping at the text width, the gutter's left of it).
    pub(crate) fn layout_config(&self, doc: &Document) -> LayoutConfig {
        LayoutConfig {
            tab_width: self.options.tab_width,
            wrap: if self.options.soft_wrap {
                NonZeroUsize::new(usize::from(self.geometry(doc).text_width).max(1))
            } else {
                None
            },
        }
    }

    /// With folds or blocks (ADR-015): scrolls by display rows so display
    /// row `cursor` (line, row) is one of the `height` rows from `(top,
    /// top_row)`, with `margin` rows around it where the text has them.
    fn scroll_display(
        &mut self,
        text: &Text,
        cursor: (usize, usize),
        height: usize,
        margin: usize,
    ) {
        if height == 0 {
            return;
        }
        let lines = text.line_count();
        let display = Arc::clone(self.layout.display());
        self.top = display.shown_at_or_before(self.top.min(lines.saturating_sub(1)));
        let rows = self.layout.display_rows(text, self.top).unwrap_or(1).max(1);
        self.top_row = self.top_row.min(rows - 1);
        let above = self.layout.step_display(text, cursor, -(margin as isize));
        if above < (self.top, self.top_row) {
            (self.top, self.top_row) = above;
            return;
        }
        let below = self.layout.step_display(text, cursor, margin as isize);
        let mut at = (self.top, self.top_row);
        for _ in 0..height {
            if at >= below {
                return;
            }
            let next = self.layout.step_display(text, at, 1);
            if next == at {
                return;
            }
            at = next;
        }
        (self.top, self.top_row) = self
            .layout
            .step_display(text, below, -(height as isize - 1));
    }

    /// Wrapped: scrolls by whole rows so row `cursor` (line, row) is one of
    /// the `height` rows from `(top, top_row)`.
    fn scroll_rows(&mut self, text: &Text, cursor: (usize, usize), height: usize, margin: usize) {
        if height == 0 {
            return;
        }
        // Rows may have gone (an edit shortened the top line).
        self.top = self.top.min(text.line_count().saturating_sub(1));
        // Laid out only as far as the top row or the screen's height, not
        // to a long line's end (owner audit).
        self.top_row = self
            .layout
            .row_at(text, self.top, self.top_row)
            .map_or(0, |r| r.index);
        // `scrolloff`: the rows `margin` above and below the cursor stay
        // on screen too (cut at the document's ends).
        let above = self.rows_back(text, cursor, margin);
        if above < (self.top, self.top_row) {
            (self.top, self.top_row) = above;
            return;
        }
        let cursor = self.rows_forward(text, cursor, margin);
        // Rows from the top to the cursor, if fewer than `height`.
        let mut rows = 0;
        let mut visible = true;
        for line in self.top..=cursor.0 {
            if rows >= height || line - self.top >= height {
                visible = false;
                break;
            }
            let first = if line == self.top { self.top_row } else { 0 };
            if line == cursor.0 {
                rows += cursor.1 - first;
            } else {
                let at_most = self
                    .layout
                    .rows_at_most(text, line, first + (height - rows));
                rows += at_most.unwrap_or(1).max(first + 1) - first;
            }
        }
        if visible && rows < height {
            return;
        }
        // The cursor's row becomes the last visible one.
        (self.top, self.top_row) = self.rows_back(text, cursor, height - 1);
    }

    /// The row `n` rows before `(line, row)`, or the document's first.
    /// O(n) rows laid out.
    fn rows_back(
        &mut self,
        text: &Text,
        (mut line, mut row): (usize, usize),
        n: usize,
    ) -> (usize, usize) {
        let mut back = n;
        while back > 0 {
            if row > 0 {
                let step = row.min(back);
                row -= step;
                back -= step;
            } else if line > 0 {
                line -= 1;
                row = self.layout.row_count(text, line).unwrap_or(1) - 1;
                back -= 1;
            } else {
                break;
            }
        }
        (line, row)
    }

    /// The row `n` rows after `(line, row)`, or the document's last.
    /// O(n) rows laid out.
    fn rows_forward(
        &mut self,
        text: &Text,
        (mut line, mut row): (usize, usize),
        n: usize,
    ) -> (usize, usize) {
        let last_line = text.line_count().saturating_sub(1);
        for _ in 0..n {
            if self
                .layout
                .rows_at_most(text, line, row + 2)
                .is_some_and(|rows| row + 1 < rows)
            {
                row += 1;
            } else if line < last_line {
                line += 1;
                row = 0;
            } else {
                break;
            }
        }
        (line, row)
    }
}

/// Error returned by [`Editor`] methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EditorError {
    /// No open document has this ID (it was closed, or never existed).
    NoSuchDocument(DocumentId),
    /// No open view has this ID.
    NoSuchView(ViewId),
    /// The commit or selection change was rejected.
    Commit(CommitError),
    /// A panel call was refused (Stage 13a-1).
    Panel(&'static str),
    /// A plugin timer or ask was refused (Stage 13a-2).
    Plugin(&'static str),
}

impl fmt::Display for EditorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchDocument(d) => write!(f, "no such document: {d:?}"),
            Self::NoSuchView(v) => write!(f, "no such view: {v:?}"),
            Self::Commit(e) => e.fmt(f),
            Self::Panel(why) | Self::Plugin(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for EditorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Commit(e) => Some(e),
            _ => None,
        }
    }
}

/// What a paste puts in a prompt of `kind`: its text, whose line breaks
/// the prompt drops. A shell prompt (Stage 11c-1) would run the lines
/// together, so it drops one final line break (a copied line's) and
/// refuses a paste of more lines (`Err` with their count).
fn prompt_paste<'a>(kind: &PromptKind, text: &'a str) -> Result<&'a str, usize> {
    if !matches!(kind, PromptKind::Shell(_)) {
        return Ok(text);
    }
    let one = text
        .strip_suffix('\n')
        .map_or(text, |t| t.strip_suffix('\r').unwrap_or(t));
    if one.contains(['\n', '\r']) {
        Err(one.lines().count())
    } else {
        Ok(one)
    }
}
