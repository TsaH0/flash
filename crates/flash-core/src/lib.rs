//! Flash editing core.
//!
//! Text storage, the change set algebra, selections and transactions,
//! documents with branching history, and the headless editor. This crate is
//! independent of any terminal, GUI, or plugin runtime.

#![forbid(unsafe_code)]

pub mod changeset;
pub mod display;
pub mod document;
pub mod editor;
pub mod file;
pub mod fsjob;
pub mod grant;
pub mod increment;
pub mod indent;
pub mod layout;
pub mod lsp;
pub mod marker;
pub mod motion;
pub mod multibuffer;
pub mod netjob;
pub mod picker;
pub mod procjob;
pub mod run;
pub mod search;
pub mod service;
pub mod selection;
pub mod semantic;
pub mod syntax;
pub mod term;
pub mod text;
pub mod textobject;
pub mod theme;
pub mod themes;
pub mod trace;
pub mod transaction;
pub mod ui;
pub mod width;

#[cfg(test)]
mod strategies;

#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;

#[cfg(feature = "internals")]
pub mod internals;

pub use changeset::{Assoc, ChangeSet, ChangeSetBuilder, ChangeSetError, Op};
pub use document::{
    Anchor, AnchorRange, CommitError, Document, History, LineEnding, MapError, Node, NodeId,
    NonOverlapError, Record, Revision, RevisionLog, Timestamp, UndoGroupId,
};
pub use editor::{
    Action, Bind, BindError, Capability, ClipboardReader, CmdlineBorder, 
    CommandError, CommandId, CommandInfo, CommandSuggestion, Commands, ConfigError,
    Context, Continuation, CursorShape, DisplayApiError, DEFAULT_CONFIG, MINIMAL_CONFIG, DIR_LIST_MAX, DockLayout, DockSide,
    DocumentId, Editor, EditorError, EditorEvent, Effects, Event, EventKinds, ExcerptId,
    ExcerptSource, FloatLayout, FsOp, MAX_EXCERPTS, MULTIBUFFER_NAMESPACE, MultiBufferError,
    MultiBufferId,
    Geometry, GrantDir, GrantSet, Gutter, HookFilter, HookId, InlineDiagnosticsMode,
    InlineDiagnosticsPrefix, IoAnswer, KeyCode, KeyError, KeyEvent, KeySeq, Keymap, Label, LineCol,
    LineDiagnostic, LineNumbers, LocalTarget, MAX_PANES, MAX_PICK_ITEMS, MAX_PLUGIN_EVENTS,
    MAX_PLUGIN_TIMERS, MAX_SEGMENT_CELLS, MAX_SEGMENTS, MAX_TOAST_BYTES, MAX_TOAST_HISTORY,
    MAX_TOASTS, MAX_VIEW_KEYS, MIN_TEXT_WIDTH, MarkerApiError, ModeError, ModeFlags, ModeId,
    ModeInfo, Modes, Modifiers, NotificationMode, OpenTarget, OptionError, OptionId, OptionInfo,
    OptionKind, OptionValue, Options, Owner, OwnerError, PaneSpec, PanelId, PanelKind, PanelShown,
    PanelSpec, PendingKeys, PickSpec, Place, PluginIoOp, PluginLsp, PluginOp, Prompt, PromptKind,
    ProposeError, ProposalMode, DocProposal, BatchProposeError, GroupStepError, Rect, RegistrySlots, RenderWhitespace, Request, Resolved, SEARCH_INLINE_MAX,
    SIGN_WIDTH, SUGGESTIONS_MAX, SaveSnapshot, Scope, ScratchSpec, SearchDone, SearchJob,
    SecretSource, SecretValue, CmdlineAppearance, CmdlineFn, ColorSpec, MAX_STATUS_SPANS, SegmentError, SegmentFn,
    StatusSpan, StatuslineContext, StatuslineFn, StatuslineLayout, Separator, ShellAction, ShowAt, SignColumn,
    Size, StatuslineSeparator, Step, SurfaceSpec, UI_EVENT, SuggestionKind, TOAST_DEFAULT, TOAST_MAX, Toast, ToastBorder,
    ToastError, ToastHistoryEntry, ToastIcons, ToastLevel, ToastPosition, View, ViewId,
    ViewOptions, ViewStateError, WordOccurrence, bundled_source, file_lines, key_name, layout_docks, layout_float,
    parse_key, parse_sequence, valid_secret_name,
};
pub use layout::{Layout, LayoutConfig, Location, Row};
pub use motion::{Columns, Motion, Movement, NoColumns};
pub use run::{
    CompileJob, ERROR_SCAN_MAX, ErrorPlace, FILTER_OUTPUT_CAP, FilterDone, FilterError,
    FilterInput, FilterJob, FilterOutput, FilterUse, RUN_OUTPUT_CAP, RUN_TAKE_MAX, RunEnd, RunExit,
    RunId, RunUpdate, STOP_GRACE, format_elapsed, parse_error_line,
};
pub use selection::{Range, Selection, SelectionError};
pub use text::{ByteChunks, Direction, Text, TextBuilder, TextError, TextSlice};
pub use themes::{BUILTIN_THEMES, ThemePreset, builtin_theme, builtin_theme_presets};
pub use transaction::{Transaction, TransactionError};
