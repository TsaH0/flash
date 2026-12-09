//! The language servers: one manager thread, and per server process a
//! writer and a reader thread (PLAN Stage 10).
//!
//! The main thread only queues requests ([`Lsp::handle`]: a bounded
//! queue, never blocking for a sync or a call) and takes results. The
//! manager owns every server's state: it resolves workspace roots,
//! starts processes, converts positions (UTF-16 per line, from the
//! snapshots it keeps), and matches replies. Diagnostics go through a
//! latest-wins slot per document, so a server flooding them fills no
//! queue: the main loop is woken once and takes the newest batch.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use flash_core::lsp::{
    Call, CallKind, CompletionItem, Diagnostic, Diagnostics, Location, LocationEnd,
    MAX_DIAGNOSTICS, Reply, ReplyBody, ServerConfig, ServerFeatures, Severity, Symbol, Sync,
};
use flash_core::{DocumentId, Request, Revision, Text};
use serde_json::{Value, json};

use crate::encoding::{Encoding, from_position, to_position};
use crate::framing::{MAX_MESSAGE, read_message, write_message};
use crate::semantic;
use crate::sync::{content_changes, full_change};

/// What the main loop is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspEvent {
    /// `doc` is open on server session `session` (a start or a restart:
    /// replies and diagnostics from other sessions are stale).
    Attached {
        doc: DocumentId,
        session: u64,
    },
    /// Completion capabilities negotiated during `initialize` for `doc`'s
    /// server session (`triggerCharacters` and `resolveProvider`).
    Capabilities {
        doc: DocumentId,
        session: u64,
        trigger_characters: Vec<String>,
        resolve_provider: bool,
    },
    /// What `doc`'s server session offers besides completion (ADR-021):
    /// semantic tokens with their legend, folding ranges, linked editing.
    /// Sent after [`LspEvent::Attached`], only when it offers any.
    Features {
        doc: DocumentId,
        session: u64,
        features: ServerFeatures,
    },
    /// Diagnostics are waiting ([`Lsp::take_diagnostics`]).
    DiagnosticsReady,
    Reply(Reply),
    /// Session `session` ended for `doc` (the server crashed, timed out
    /// starting, or stopped): its replies and diagnostics are stale from
    /// now on ([`flash_core::Editor::lsp_stopped`]).
    Stopped {
        doc: DocumentId,
        session: u64,
    },
    /// Something for the status line (a server started, crashed, gave up).
    Status(String),
    /// `doc`'s server has given up for good (it could not start, crashed
    /// too often, or refused `initialize`): it is not started again for
    /// this configuration ([`flash_core::Editor::lsp_failed`]). `why` does
    /// not name the server; the same news comes as a [`LspEvent::Status`].
    Failed {
        doc: DocumentId,
        why: String,
    },
}

/// Timings, adjustable for tests.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// A call not answered in this time fails.
    pub timeout: Duration,
    /// After `shutdown` and `exit`, a server still running is killed.
    pub kill_after: Duration,
    /// Restart delays: from `backoff_start`, doubling, at most `backoff_max`.
    pub backoff_start: Duration,
    pub backoff_max: Duration,
    /// More crashes than this within `crash_window`: give up.
    pub crash_limit: usize,
    pub crash_window: Duration,
    /// Messages queued for one server's writer, at most.
    pub outbound: usize,
    /// A server that has not answered `initialize` in this time is
    /// stopped and restarted (as a crash).
    pub start_timeout: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            timeout: Duration::from_secs(10),
            kill_after: Duration::from_secs(1),
            backoff_start: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
            crash_limit: 5,
            crash_window: Duration::from_secs(180),
            outbound: OUTBOUND,
            start_timeout: Duration::from_secs(30),
        }
    }
}

/// Messages from the reader threads queued for the manager, at most; and
/// attach, detach and call requests waiting in its inbox, at most (only
/// calls are refused past it).
const QUEUE: usize = 1024;
/// How soon a document that did not fit its server's writer is tried
/// again.
const RETRY: Duration = Duration::from_millis(5);
/// Messages queued for one server's writer, at most (by default).
const OUTBOUND: usize = 1024;
/// Text snapshots kept per document, to convert late positions.
const HISTORY: usize = 8;

/// The result of [`Lsp::handle`]. Never blocks: syncs merge into one
/// slot per document and are never refused; attach and detach always
/// queue.
#[derive(Debug)]
pub enum Handled {
    Queued,
    /// Not a language-server request: run it elsewhere.
    NotLsp(Request),
    /// Too many requests are waiting: this call was not queued.
    Busy {
        doc: DocumentId,
    },
}

/// A document's newest sync not yet taken by the manager: consecutive
/// incremental syncs merge, anything else (or more than
/// [`flash_core::lsp::MAX_PENDING_CHANGES`] commits) becomes whole text.
struct QueuedSync {
    sync: Sync,
    text: Text,
    /// The lone CRs in `text`, as the document counted them.
    lone_crs: usize,
    revision: Revision,
}

/// What the main thread hands the manager, under one lock.
#[derive(Default)]
struct Inbox {
    /// Attach, detach and calls, in order.
    queue: VecDeque<Request>,
    syncs: HashMap<DocumentId, QueuedSync>,
    shutdown: Option<Sender<()>>,
}

impl Inbox {
    fn merge_sync(
        &mut self,
        doc: DocumentId,
        sync: Sync,
        (text, lone_crs): (Text, usize),
        revision: Revision,
    ) {
        let sync = match (self.syncs.remove(&doc), sync) {
            (None, sync) => sync,
            (
                Some(QueuedSync {
                    sync: Sync::Incremental(mut first),
                    ..
                }),
                Sync::Incremental(next),
            ) if first
                .last()
                .zip(next.first())
                .is_some_and(|(a, b)| b.revision.get() == a.revision.get() + 1)
                && first.len() + next.len() <= flash_core::lsp::MAX_PENDING_CHANGES =>
            {
                first.extend(next);
                Sync::Incremental(first)
            }
            _ => Sync::Full,
        };
        self.syncs.insert(
            doc,
            QueuedSync {
                sync,
                text,
                lone_crs,
                revision,
            },
        );
    }
}

enum Input {
    /// The inbox has something (see [`Shared::inbox_waiting`]).
    Inbox,
    /// A test's question for `doc`'s server: its text (`""`), or the fake
    /// server's `flash/text` with this flag set (`"open"`, `"log"`).
    DebugText(DocumentId, &'static str, Sender<Option<String>>),
    /// Whether the manager's text of a document has a lone CR (tests).
    DebugLoneCr(DocumentId, Sender<Option<bool>>),
    /// From a reader thread.
    Message(u64, Value),
    Exited(u64),
    /// Raw diagnostics are waiting in `raw`.
    RawDiagnostics,
}

type Deliver = Box<dyn FnMut(LspEvent) -> bool + Send>;

/// Shared between the reader threads, the manager, and the main thread.
#[derive(Default)]
struct Shared {
    /// By session, then URI: the newest raw `publishDiagnostics` params.
    raw: Mutex<HashMap<u64, HashMap<String, Value>>>,
    raw_waiting: AtomicBool,
    /// Converted batches, newest per document.
    diagnostics: Mutex<HashMap<DocumentId, Diagnostics>>,
    ready_sent: AtomicBool,
    inbox: Mutex<Inbox>,
    /// Whole texts serialized for `didOpen` or a full `didChange` (tests).
    wasted_texts: AtomicUsize,
    /// Set when the inbox gets something; the manager clears it before
    /// taking the inbox, and takes it after every input it receives.
    inbox_waiting: AtomicBool,
}

/// The language servers. Dropping it stops the manager and its servers
/// without waiting for them (call [`Lsp::shutdown`] to wait).
pub struct Lsp {
    tx: SyncSender<Input>,
    shared: Arc<Shared>,
}

impl Lsp {
    /// Starts the manager; `deliver` gets each event (returning `false`
    /// stops it).
    pub fn spawn(
        deliver: impl FnMut(LspEvent) -> bool + Send + 'static,
        options: Options,
    ) -> io::Result<Lsp> {
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let shared = Arc::new(Shared::default());
        let mut manager = Manager {
            rx,
            tx: tx.clone(),
            deliver: Box::new(deliver),
            options,
            shared: Arc::clone(&shared),
            servers: HashMap::new(),
            docs: HashMap::new(),
            next_session: 1,
            retry_at: None,
            stopping: Vec::new(),
            refused: false,
            wire_next: 1,
        };
        thread::Builder::new()
            .name("flash-lsp".to_owned())
            .spawn(move || manager.run())?;
        Ok(Lsp { tx, shared })
    }

    /// Queues a language-server request; hands any other back. Never
    /// blocks (one short lock); a sync is never lost (it merges into the
    /// document's slot), attach and detach always queue, and only a call
    /// can be refused ([`Handled::Busy`]).
    pub fn handle(&self, request: Request) -> Handled {
        {
            let mut inbox = lock(&self.shared.inbox);
            match request {
                Request::LspSync {
                    doc,
                    sync,
                    text,
                    lone_crs,
                    revision,
                } => inbox.merge_sync(doc, sync, (text, lone_crs), revision),
                Request::LspCall(call) if inbox.queue.len() >= QUEUE => {
                    return Handled::Busy { doc: call.doc };
                }
                r @ (Request::LspAttach { .. }
                | Request::LspDetach { .. }
                | Request::LspCall(_)) => inbox.queue.push_back(r),
                other => return Handled::NotLsp(other),
            }
        }
        self.wake();
        Handled::Queued
    }

    /// Tells the manager the inbox has something. If its channel is full,
    /// it is busy with other input and takes the inbox after that.
    fn wake(&self) {
        if !self.shared.inbox_waiting.swap(true, Ordering::SeqCst) {
            let _ = self.tx.try_send(Input::Inbox);
        }
    }

    /// The newest diagnostics batch of each document since the last call.
    pub fn take_diagnostics(&self) -> Vec<Diagnostics> {
        self.shared.ready_sent.store(false, Ordering::SeqCst);
        let mut map = lock(&self.shared.diagnostics);
        map.drain().map(|(_, d)| d).collect()
    }

    /// Stops every server (`shutdown`, `exit`, then a kill after
    /// `kill_after`) and waits for that, at most `wait`.
    pub fn shutdown(&self, wait: Duration) {
        let (tx, rx) = mpsc::channel();
        lock(&self.shared.inbox).shutdown = Some(tx);
        self.wake();
        let _ = rx.recv_timeout(wait);
    }

    /// Asks the manager to stop its servers and end, without waiting (the
    /// manager keeps a sender of its own for the server threads, so the
    /// channel alone never tells it; Stage 10b).
    fn stop_without_waiting(&self) {
        lock(&self.shared.inbox)
            .shutdown
            .get_or_insert_with(|| mpsc::channel().0);
        self.wake();
    }

    /// Whole texts built to send so far (tests).
    #[doc(hidden)]
    pub fn debug_wasted_texts(&self) -> usize {
        self.shared.wasted_texts.load(Ordering::Relaxed)
    }

    /// The text `doc`'s server has (the fake server's `flash/text`; tests).
    #[doc(hidden)]
    pub fn debug_text(&self, doc: DocumentId, wait: Duration) -> Option<String> {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Input::DebugText(doc, "", tx)).ok()?;
        rx.recv_timeout(wait).ok().flatten()
    }

    /// The ids of the answers `doc`'s server got to its own requests, one
    /// per line (the fake server's `flash/text` with `answers`; tests).
    #[doc(hidden)]
    pub fn debug_answers(&self, doc: DocumentId, wait: Duration) -> Option<String> {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Input::DebugText(doc, "answers", tx)).ok()?;
        rx.recv_timeout(wait).ok().flatten()
    }

    /// The documents `doc`'s server has open, `<uri> <languageId>` each,
    /// sorted (the fake server's `flash/text` with `open`; tests).
    #[doc(hidden)]
    pub fn debug_open(&self, doc: DocumentId, wait: Duration) -> Option<Vec<String>> {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Input::DebugText(doc, "open", tx)).ok()?;
        let open = rx.recv_timeout(wait).ok().flatten()?;
        Some(open.lines().map(str::to_owned).collect())
    }

    /// Whether the manager's newest text of `doc` has a lone CR, so its
    /// positions are counted from the start (tests).
    #[doc(hidden)]
    pub fn debug_lone_cr(&self, doc: DocumentId, wait: Duration) -> Option<bool> {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Input::DebugLoneCr(doc, tx)).ok()?;
        rx.recv_timeout(wait).ok().flatten()
    }

    /// The document messages `doc`'s server has received, in order,
    /// `<method> <uri>` each (the fake server's `flash/text` with `log`;
    /// tests).
    #[doc(hidden)]
    pub fn debug_log(&self, doc: DocumentId, wait: Duration) -> Option<Vec<String>> {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Input::DebugText(doc, "log", tx)).ok()?;
        let log = rx.recv_timeout(wait).ok().flatten()?;
        Some(log.lines().map(str::to_owned).collect())
    }
}

/// Dropping stops the manager and its servers (in the background: nothing
/// waits for them; [`Lsp::shutdown`] waits).
impl Drop for Lsp {
    fn drop(&mut self) {
        self.stop_without_waiting();
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A server's process and threads.
struct Proc {
    child: Child,
    writer: SyncSender<Vec<u8>>,
    /// Bodies queued for the writer and not yet taken by it: counted up
    /// before a send and down once the writer has a body, so it is never
    /// below the queue's real length.
    queued: Arc<AtomicUsize>,
    /// The writer queue's capacity.
    capacity: usize,
    /// The `shutdown` answer [`stop_process`] waits for before `exit`.
    shutdown: Arc<ShutdownReply>,
}

/// Whether a stopping server has answered `shutdown` (owner review 5:
/// the protocol sends `exit` only after the answer). Set by the reader
/// thread, which also sets it when the server's output ends.
#[derive(Default)]
struct ShutdownReply {
    state: Mutex<ShutdownState>,
    changed: Condvar,
}

#[derive(Default)]
struct ShutdownState {
    /// The `shutdown` request's id, once it is about to be sent.
    id: Option<i64>,
    /// Answered, or the server's output ended.
    done: bool,
}

impl ShutdownReply {
    fn expect(&self, id: i64) {
        lock(&self.state).id = Some(id);
    }

    /// A message read from the server: the answer, if its id is the one
    /// expected.
    fn read(&self, m: &Value) {
        if m.get("method").is_some() {
            return;
        }
        let mut state = lock(&self.state);
        if state.id.is_some() && m["id"].as_i64() == state.id {
            state.done = true;
            self.changed.notify_all();
        }
    }

    fn ended(&self) {
        lock(&self.state).done = true;
        self.changed.notify_all();
    }

    /// Waits until answered or `deadline`.
    fn wait(&self, deadline: Instant) {
        let mut state = lock(&self.state);
        while !state.done {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            state = match self.changed.wait_timeout(state, left) {
                Ok((s, _)) => s,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
    }
}

impl Proc {
    /// Queues `body` for the writer; `false` if it is full or gone. Every
    /// send goes through here so that `queued` stays right.
    fn try_send(&self, body: Vec<u8>) -> bool {
        self.queued.fetch_add(1, Ordering::SeqCst);
        match self.writer.try_send(body) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.queued.fetch_sub(1, Ordering::SeqCst);
                false
            }
        }
    }

    /// Whether the writer can take another body now. Only the manager
    /// sends and the writer only makes room, so `true` holds until the
    /// manager's next send.
    fn has_room(&self) -> bool {
        self.queued.load(Ordering::SeqCst) < self.capacity
    }
}

enum State {
    /// Waiting for the `initialize` answer (request id `init`) until
    /// `deadline`.
    Starting {
        process: Proc,
        init: i64,
        deadline: Instant,
    },
    Running {
        process: Proc,
        encoding: Encoding,
        sync: SyncKind,
        /// Whether the server wants `didOpen` and `didClose`.
        open_close: bool,
        /// Server-advertised `completionProvider.triggerCharacters`.
        trigger_characters: Vec<String>,
        /// Server-advertised `completionProvider.resolveProvider`.
        resolve_provider: bool,
        /// Semantic tokens, folding and linked editing (ADR-021).
        features: ServerFeatures,
    },
    /// Crashed; restarts at `at`.
    Waiting { at: Instant },
    /// Crashed too often, could not start, or refused `initialize`.
    Failed,
}

/// How the server wants text changes (`textDocumentSync.change`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncKind {
    /// Not at all.
    None,
    /// The whole text each time.
    Full,
    /// Ranges.
    Incremental,
}

/// The sync kind and `openClose` a server asked for: a number is the
/// kind (with open and close, as before the object form); in the object
/// form a missing `change` is `None` and a missing `openClose` false; no
/// `textDocumentSync` at all is no sync.
fn sync_capability(v: &Value) -> (SyncKind, bool) {
    let kind = |n: Option<u64>| match n {
        Some(1) => SyncKind::Full,
        Some(2) => SyncKind::Incremental,
        _ => SyncKind::None,
    };
    match v {
        Value::Number(n) => (kind(n.as_u64()), true),
        Value::Object(o) => (
            kind(o.get("change").and_then(Value::as_u64)),
            o.get("openClose").and_then(Value::as_bool).unwrap_or(false),
        ),
        _ => (SyncKind::None, false),
    }
}

/// What a request id is waiting for.
enum Pending {
    Call { call: Call, deadline: Instant },
    Debug(Sender<Option<String>>),
}

/// A server for one workspace root.
struct Server {
    config: ServerConfig,
    root: PathBuf,
    session: u64,
    state: State,
    docs: HashSet<DocumentId>,
    next_id: i64,
    pending: HashMap<i64, Pending>,
    crashes: VecDeque<Instant>,
    backoff: Duration,
    /// Why it gave up for good, if it did: a document attached to it later
    /// is told so.
    gave_up: Option<String>,
    /// URIs this session has open whose `didClose` did not fit the writer
    /// yet, oldest first. Nothing else is sent for the server's documents
    /// (opens, changes, calls) until they are, so a close comes before any
    /// later traffic for them (Stage 10b owner review). Cancellations and
    /// answers to the server's own requests are not document traffic and
    /// are not held.
    closing: VecDeque<String>,
    /// Answers to the server's own requests that did not fit the writer,
    /// oldest first: kept and sent on retry, never dropped (a server may
    /// wait on one; owner audit).
    answers: VecDeque<Vec<u8>>,
}

impl Server {
    /// Owes `body` (an answer to the server) and sends what is owed;
    /// `false` if some does not fit yet.
    fn answer(&mut self, body: Vec<u8>) -> bool {
        self.answers.push_back(body);
        self.send_answers()
    }

    /// Sends the answers owed, oldest first; `false` if one does not fit.
    fn send_answers(&mut self) -> bool {
        while let Some(body) = self.answers.front() {
            if !send_body(self, body.clone()) {
                return false;
            }
            self.answers.pop_front();
        }
        true
    }

    /// Owes `uri`'s `didClose` and sends what is owed; `false` if some
    /// does not fit yet (retried with the documents).
    fn close_uri(&mut self, uri: String) -> bool {
        self.closing.push_back(uri);
        self.send_closes()
    }

    /// Sends the `didClose`s owed, oldest first; `false` if one does not
    /// fit.
    fn send_closes(&mut self) -> bool {
        while let Some(uri) = self.closing.front() {
            let params = json!({ "textDocument": { "uri": uri } });
            if !send_notification(self, "textDocument/didClose", params) {
                return false;
            }
            self.closing.pop_front();
        }
        true
    }
}

/// Where a document stands with its server's current session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Synced {
    /// Not open on this session: the server is not running yet, or the
    /// `didOpen` did not fit its writer (tried again).
    Closed,
    /// Open; the server has, or has queued, this revision.
    At(Revision),
    /// Open, but a change did not fit the writer: the whole text is sent
    /// next (tried again, without waiting for another edit).
    Behind,
}

/// What an [`Request::LspAttach`] says about the document.
struct Attach {
    path: PathBuf,
    language: String,
    text: Text,
    lone_crs: usize,
    revision: Revision,
    attachment: u64,
}

/// One attached document, as the manager knows it.
struct Doc {
    server: (String, PathBuf),
    uri: String,
    /// `uri`'s path: what a server's URI is compared with, decoded, since
    /// servers spell URIs differently (`c++` for `c%2B%2B`; Stage 10b).
    path: PathBuf,
    /// `path` with its links resolved, if it exists: a server may report
    /// that path instead (`/private/var` for `/var`; owner audit).
    canonical: Option<PathBuf>,
    language: String,
    /// The editor's number for this attachment ([`Diagnostics::attachment`]).
    attachment: u64,
    /// The `version` sent for revision `r` is `r + wire_offset`, and the
    /// first is at least `first_wire`: above every version the manager
    /// sent before this attachment, so a reopen of the same URI on the
    /// same server never repeats one, and a late publish from before it is
    /// told apart (owner review of 10b).
    wire_offset: i64,
    first_wire: i64,
    /// The editor's newest text and revision (whatever the server has),
    /// and a few before (for late positions).
    revision: Revision,
    text: Text,
    /// Each with whether it has a lone CR.
    history: VecDeque<(Revision, Text, bool)>,
    /// The lone CRs in `text`, as the document counted them (each attach
    /// and sync carries the count). A lone CR ends a line for the
    /// protocol, so positions in a text with one are counted from its
    /// start (owner review 5).
    lone_crs: usize,
    synced: Synced,
    /// The server's last semantic tokens for the document (ADR-021): the
    /// session they came from, their `resultId` (a delta is asked
    /// against it) and the raw array a delta edits.
    semantic: Option<SemanticState>,
}

/// A document's last semantic tokens answer, as the server sent it.
struct SemanticState {
    session: u64,
    result_id: Option<String>,
    data: Vec<u32>,
}

impl Doc {
    /// Whether `path` (from a server) names this document: as written, or
    /// once both have their links resolved (`resolved` caches `path`'s, so
    /// a lookup over many documents resolves it at most once).
    fn is_at(&self, path: &Path, resolved: &std::cell::OnceCell<Option<PathBuf>>) -> bool {
        self.path == path
            || self.canonical.as_ref().is_some_and(|mine| {
                resolved
                    .get_or_init(|| std::fs::canonicalize(path).ok())
                    .as_ref()
                    == Some(mine)
            })
    }

    /// The wire version of `revision`.
    fn wire(&self, revision: Revision) -> i64 {
        version(revision).saturating_add(self.wire_offset)
    }

    /// The revision of wire version `v`, if `v` is one of this attachment's.
    fn revision_of(&self, v: i64) -> Option<Revision> {
        if v < self.first_wire {
            return None;
        }
        u64::try_from(v - self.wire_offset)
            .ok()
            .map(Revision::from_raw)
    }

    /// Whether `text` has a lone CR.
    fn lone_cr(&self) -> bool {
        self.lone_crs > 0
    }

    /// The text at `revision`, and whether it has a lone CR.
    fn text_at(&self, revision: Revision) -> Option<(&Text, bool)> {
        if revision == self.revision {
            return Some((&self.text, self.lone_cr()));
        }
        self.history
            .iter()
            .find(|(r, ..)| *r == revision)
            .map(|(_, t, lone_cr)| (t, *lone_cr))
    }
}

struct Manager {
    rx: Receiver<Input>,
    tx: SyncSender<Input>,
    deliver: Deliver,
    options: Options,
    shared: Arc<Shared>,
    servers: HashMap<(String, PathBuf), Server>,
    docs: HashMap<DocumentId, Doc>,
    next_session: u64,
    /// When documents that did not fit a writer are tried again.
    retry_at: Option<Instant>,
    /// Servers being stopped (their last document closed), off this
    /// thread so they hold up no other server.
    stopping: Vec<thread::JoinHandle<()>>,
    /// `deliver` refused an event: stop.
    refused: bool,
    /// Above every wire version sent so far ([`Doc::wire`]).
    wire_next: i64,
}

impl Manager {
    fn run(&mut self) {
        loop {
            let wait = self.next_deadline().map_or(Duration::from_secs(3600), |d| {
                d.saturating_duration_since(Instant::now())
            });
            let input = self.rx.recv_timeout(wait);
            // The inbox first: a debug query or a server's answer is then
            // handled after the requests sent before it.
            if self.shared.inbox_waiting.swap(false, Ordering::SeqCst) && self.take_inbox() {
                return;
            }
            match input {
                Ok(Input::Inbox) => {}
                Ok(Input::DebugText(doc, open, tx)) => self.debug_text(doc, open, tx),
                Ok(Input::DebugLoneCr(doc, tx)) => {
                    let _ = tx.send(self.docs.get(&doc).map(Doc::lone_cr));
                }
                Ok(Input::Message(session, m)) => self.message(session, m),
                Ok(Input::Exited(session)) => self.exited(session),
                Ok(Input::RawDiagnostics) => self.raw_diagnostics(),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.timers();
            if self.refused {
                self.shutdown();
                return;
            }
        }
    }

    /// Handles the inbox: attach, detach and calls in order, a document's
    /// sync before a call for it, the other syncs after. Returns whether
    /// to stop (shutdown was asked; it is done).
    fn take_inbox(&mut self) -> bool {
        let Inbox {
            queue,
            mut syncs,
            shutdown,
        } = std::mem::take(&mut *lock(&self.shared.inbox));
        for request in queue {
            match request {
                Request::LspAttach {
                    doc,
                    server,
                    path,
                    language,
                    text,
                    lone_crs,
                    revision,
                    attachment,
                } => self.attach(
                    doc,
                    *server,
                    Attach {
                        path,
                        language,
                        text,
                        lone_crs,
                        revision,
                        attachment,
                    },
                ),
                Request::LspDetach { doc } => self.detach(doc),
                Request::LspCall(call) => {
                    if let Some(s) = syncs.remove(&call.doc) {
                        self.sync(call.doc, s);
                    }
                    self.call(call);
                }
                _ => {}
            }
        }
        for (doc, s) in syncs {
            self.sync(doc, s);
        }
        match shutdown {
            Some(done) => {
                self.shutdown();
                let _ = done.send(());
                true
            }
            None => false,
        }
    }

    /// Hands `event` over; a refusal (`deliver` returning false: nobody
    /// listens any more) stops the manager after the current input.
    fn emit(&mut self, event: LspEvent) {
        if !(self.deliver)(event) {
            self.refused = true;
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        let mut next: Option<Instant> = self.retry_at;
        let mut take = |t: Instant| next = Some(next.map_or(t, |n| n.min(t)));
        for s in self.servers.values() {
            match s.state {
                State::Waiting { at } => take(at),
                State::Starting { deadline, .. } => take(deadline),
                _ => {}
            }
            for p in s.pending.values() {
                if let Pending::Call { deadline, .. } = p {
                    take(*deadline);
                }
            }
        }
        next
    }

    /// Restarts that are due, starts that took too long, documents to
    /// try again, calls that timed out.
    fn timers(&mut self) {
        let now = Instant::now();
        let due: Vec<(String, PathBuf)> = self
            .servers
            .iter()
            .filter(|(_, s)| matches!(s.state, State::Waiting { at } if at <= now))
            .map(|(k, _)| k.clone())
            .collect();
        for key in due {
            self.start(&key);
        }
        let slow: Vec<(String, PathBuf)> = self
            .servers
            .iter()
            .filter(|(_, s)| matches!(s.state, State::Starting { deadline, .. } if deadline <= now))
            .map(|(k, _)| k.clone())
            .collect();
        for key in slow {
            self.crashed(&key, "did not start in time");
        }
        if self.retry_at.is_some_and(|t| t <= now) {
            self.retry_at = None;
            // Answers the servers wait on first: they are not held behind
            // document traffic.
            let mut owed = false;
            for server in self.servers.values_mut() {
                owed |= !server.send_answers();
            }
            if owed {
                self.retry_soon();
            }
            let docs: Vec<DocumentId> = self.docs.keys().copied().collect();
            for doc in docs {
                self.catch_up(doc, None);
            }
        }
        let mut failed = Vec::new();
        for s in self.servers.values_mut() {
            let expired: Vec<i64> = s
                .pending
                .iter()
                .filter(|(_, p)| matches!(p, Pending::Call { deadline, .. } if *deadline <= now))
                .map(|(id, _)| *id)
                .collect();
            for id in expired {
                if let Some(Pending::Call { call, .. }) = s.pending.remove(&id) {
                    send_notification(s, "$/cancelRequest", json!({ "id": id }));
                    failed.push((call, s.session));
                }
            }
        }
        for (call, session) in failed {
            self.reply(&call, session, ReplyBody::TimedOut);
        }
    }

    fn retry_soon(&mut self) {
        if self.retry_at.is_none() {
            self.retry_at = Some(Instant::now() + RETRY);
        }
    }

    fn reply(&mut self, call: &Call, session: u64, body: ReplyBody) {
        self.emit(LspEvent::Reply(Reply {
            id: call.id,
            session,
            doc: call.doc,
            revision: call.revision,
            body,
        }));
    }

    fn fail(&mut self, call: &Call, session: u64, why: &str) {
        self.reply(call, session, ReplyBody::Failed(why.to_owned()));
    }

    fn attach(&mut self, doc: DocumentId, config: ServerConfig, new: Attach) {
        let Attach {
            path,
            language,
            text,
            lone_crs,
            revision,
            attachment,
        } = new;
        let path = path.as_path();
        let root = workspace_root(path, &config.roots);
        let key = (server_key(&config), root.clone());
        // Moving on the same server (a save-as): closed and opened again
        // on it, not detached, which would stop a server with no other
        // document and start another (Stage 10b).
        if self.docs.get(&doc).is_some_and(|d| d.server == key) {
            self.close(doc);
        } else {
            self.detach(doc);
        }
        self.docs.insert(
            doc,
            Doc {
                server: key.clone(),
                uri: file_uri(path),
                path: uri_to_path(&file_uri(path)).unwrap_or_else(|| path.to_path_buf()),
                // Links resolved, so a server that reports the real path
                // is understood (owner audit); on the LSP thread.
                canonical: std::fs::canonicalize(path).ok(),
                language,
                attachment,
                wire_offset: self.wire_next - version(revision),
                first_wire: self.wire_next,
                revision,
                lone_crs,
                text,
                history: VecDeque::new(),
                synced: Synced::Closed,
                semantic: None,
            },
        );
        if !self.servers.contains_key(&key) {
            self.servers.insert(
                key.clone(),
                Server {
                    config,
                    root,
                    session: 0,
                    state: State::Failed,
                    docs: HashSet::new(),
                    next_id: 1,
                    pending: HashMap::new(),
                    crashes: VecDeque::new(),
                    backoff: self.options.backoff_start,
                    gave_up: None,
                    closing: VecDeque::new(),
                    answers: VecDeque::new(),
                },
            );
            self.servers
                .get_mut(&key)
                .expect("inserted")
                .docs
                .insert(doc);
            self.start(&key);
        } else {
            let server = self.servers.get_mut(&key).expect("present");
            server.docs.insert(doc);
            if let Some(why) = server.gave_up.clone() {
                return self.emit(LspEvent::Failed { doc, why });
            }
            self.catch_up(doc, None);
        }
    }

    /// Server `key` gives up for good: `why` (without the server's name)
    /// goes to the status line and to each of its documents.
    fn give_up(&mut self, key: &(String, PathBuf), why: String) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        server.state = State::Failed;
        server.gave_up = Some(why.clone());
        let docs: Vec<DocumentId> = server.docs.iter().copied().collect();
        let status = format!("{}: {why}", server.config.name);
        self.emit(LspEvent::Status(status));
        for doc in docs {
            self.emit(LspEvent::Failed {
                doc,
                why: why.clone(),
            });
        }
    }

    /// Sends `didClose` for `doc` if the server has it open, and forgets
    /// it, but keeps it among the server's documents (it is opened again
    /// right after). O(1).
    fn close(&mut self, doc: DocumentId) {
        let Some(d) = self.docs.remove(&doc) else {
            return;
        };
        let Some(server) = self.servers.get_mut(&d.server) else {
            return;
        };
        let open_close = matches!(
            server.state,
            State::Running {
                open_close: true,
                ..
            }
        );
        if d.synced != Synced::Closed && open_close && !server.close_uri(d.uri) {
            self.retry_soon();
        }
    }

    fn detach(&mut self, doc: DocumentId) {
        let Some(d) = self.docs.remove(&doc) else {
            return;
        };
        let Some(server) = self.servers.get_mut(&d.server) else {
            return;
        };
        server.docs.remove(&doc);
        let open_close = matches!(
            server.state,
            State::Running {
                open_close: true,
                ..
            }
        );
        // If it does not fit, it is sent before anything else for the
        // server's other documents; a server left with none is stopped.
        let owed = d.synced != Synced::Closed && open_close && !server.close_uri(d.uri);
        if server.docs.is_empty() {
            // Nothing open: stop it, off this thread.
            if let Some(server) = self.servers.remove(&d.server) {
                let kill_after = self.options.kill_after;
                self.stopping.retain(|h| !h.is_finished());
                self.stopping
                    .push(thread::spawn(move || stop(server, kill_after)));
            }
        } else if owed {
            self.retry_soon();
        }
    }

    /// Starts (or restarts) the server `key`: a new session.
    fn start(&mut self, key: &(String, PathBuf)) {
        let session = self.next_session;
        self.next_session += 1;
        let tx = self.tx.clone();
        let shared = Arc::clone(&self.shared);
        let outbound = self.options.outbound;
        let deadline = Instant::now() + self.options.start_timeout;
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        server.session = session;
        server.pending.clear();
        server.answers.clear();
        // A new session has nothing open.
        server.closing.clear();
        let spawned = spawn_process(&server.config, &server.root, session, outbound, tx, shared);
        let failed = match spawned {
            Ok(process) => {
                let init = server.next_id;
                server.next_id += 1;
                let params = initialize_params(&server.root);
                let body = request_body(init, "initialize", params);
                // An empty queue: it fits.
                let _ = process.try_send(body);
                server.state = State::Starting {
                    process,
                    init,
                    deadline,
                };
                None
            }
            Err(e) => Some(format!("could not start: {e}")),
        };
        let docs: Vec<DocumentId> = self.servers[key].docs.iter().copied().collect();
        for doc in docs {
            if let Some(d) = self.docs.get_mut(&doc) {
                d.synced = Synced::Closed;
            }
        }
        if let Some(why) = failed {
            self.give_up(key, why);
        }
    }

    /// Brings `doc`'s server up to the editor's newest revision, if it is
    /// running: opens it, or sends `changes` (the commits since what the
    /// server has, if they follow on from it), else the whole text. What
    /// does not fit the writer is tried again soon.
    /// `changes` come with whether each one's text before has a lone CR.
    fn catch_up(
        &mut self,
        doc: DocumentId,
        changes: Option<(&[flash_core::lsp::Change], &[bool])>,
    ) {
        let Some(d) = self.docs.get_mut(&doc) else {
            return;
        };
        let Some(server) = self.servers.get_mut(&d.server) else {
            return;
        };
        let State::Running {
            encoding,
            sync,
            open_close,
            ..
        } = server.state
        else {
            // Opened with the newest text once it runs.
            return;
        };
        // Closes owed first: an open or change after them must not
        // overtake them.
        if !server.send_closes() {
            return self.retry_soon();
        }
        let had = match d.synced {
            Synced::At(r) if r == d.revision => return,
            Synced::At(r) => Some(r),
            Synced::Behind => None,
            Synced::Closed => {
                if open_close && !has_room(server) {
                    return self.retry_soon();
                }
                let opened = !open_close || {
                    let text = d.text.to_string();
                    let wire = d.wire(d.revision);
                    self.wire_next = self.wire_next.max(wire.saturating_add(1));
                    send_notification(
                        server,
                        "textDocument/didOpen",
                        json!({ "textDocument": {
                            "uri": d.uri,
                            "languageId": d.language,
                            "version": wire,
                            "text": text,
                        }}),
                    )
                };
                if !opened {
                    // Built, then not queued (tests).
                    self.shared.wasted_texts.fetch_add(1, Ordering::Relaxed);
                    return self.retry_soon();
                }
                d.synced = Synced::At(d.revision);
                let session = server.session;
                // A server forgets its answers for a closed document: the
                // next semantic tokens are asked in full.
                d.semantic = None;
                let (trigger_characters, resolve_provider, features) = match &server.state {
                    State::Running {
                        trigger_characters,
                        resolve_provider,
                        features,
                        ..
                    } => (
                        trigger_characters.clone(),
                        *resolve_provider,
                        features.clone(),
                    ),
                    _ => (Vec::new(), false, ServerFeatures::default()),
                };
                self.emit(LspEvent::Attached { doc, session });
                if !trigger_characters.is_empty() || resolve_provider {
                    self.emit(LspEvent::Capabilities {
                        doc,
                        session,
                        trigger_characters,
                        resolve_provider,
                    });
                }
                if features.any() {
                    self.emit(LspEvent::Features {
                        doc,
                        session,
                        features,
                    });
                }
                return;
            }
        };
        if sync != SyncKind::None && !has_room(server) {
            // Nothing is built until it can be queued.
            d.synced = Synced::Behind;
            return self.retry_soon();
        }
        let messages: Vec<(Revision, Vec<Value>)> = match (sync, had, changes) {
            (SyncKind::None, _, _) => {
                d.synced = Synced::At(d.revision);
                return;
            }
            // The commits the server does not have, if they follow on
            // from what it has and reach the newest.
            (SyncKind::Incremental, Some(had), Some((changes, lone))) => {
                let new: Vec<(&flash_core::lsp::Change, bool)> = changes
                    .iter()
                    .zip(lone.iter().copied())
                    .filter(|(c, _)| c.revision > had)
                    .collect();
                let follows = new
                    .first()
                    .is_some_and(|(c, _)| c.revision.get() == had.get() + 1)
                    && new.last().is_some_and(|(c, _)| c.revision == d.revision);
                if follows {
                    // Few notifications, their changes in commit order: a
                    // server applies them in turn, as it would the
                    // commits' own (a writer slot per frame, not per
                    // commit), each frame within FRAME_BUDGET.
                    frames(
                        new.iter().map(|&(c, lone_cr)| {
                            (c.revision, content_changes(c, encoding, lone_cr))
                        }),
                        FRAME_BUDGET,
                    )
                } else {
                    vec![(d.revision, full_change(&d.text))]
                }
            }
            _ => vec![(d.revision, full_change(&d.text))],
        };
        let uri = d.uri.clone();
        for (revision, changes) in messages {
            let wire = d.wire(revision);
            self.wire_next = self.wire_next.max(wire.saturating_add(1));
            let sent = send_notification(
                server,
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri, "version": wire },
                    "contentChanges": changes,
                }),
            );
            if !sent {
                if changes.first().is_some_and(|c| c.get("range").is_none()) {
                    // A whole text built, then not queued (tests).
                    self.shared.wasted_texts.fetch_add(1, Ordering::Relaxed);
                }
                // The writer is full: the whole text, as soon as it fits.
                d.synced = Synced::Behind;
                return self.retry_soon();
            }
            d.synced = Synced::At(revision);
        }
    }

    /// The editor's newer text for `doc`; sent if the server can take it.
    fn sync(&mut self, doc: DocumentId, s: QueuedSync) {
        let Some(d) = self.docs.get_mut(&doc) else {
            return;
        };
        if s.revision <= d.revision {
            // Not newer than what was attached (or already taken).
            return;
        }
        // Each commit's text before has its count with it.
        let lone: Vec<bool> = match &s.sync {
            Sync::Incremental(c) => c.iter().map(|c| c.before_lone_crs > 0).collect(),
            Sync::Full => Vec::new(),
        };
        let old = std::mem::replace(&mut d.text, s.text);
        d.history.push_front((d.revision, old, d.lone_crs > 0));
        d.history.truncate(HISTORY);
        d.revision = s.revision;
        d.lone_crs = s.lone_crs;
        let changes = match &s.sync {
            Sync::Incremental(c) => Some((c.as_slice(), lone.as_slice())),
            Sync::Full => None,
        };
        self.catch_up(doc, changes);
    }

    /// Sends `call` if the server has its revision, cancelling the calls
    /// it replaces (the editor waits for one at a time).
    fn call(&mut self, call: Call) {
        let Some(d) = self.docs.get(&call.doc) else {
            return self.fail(&call, 0, "the document is not open on a language server");
        };
        let key = d.server.clone();
        let Some(server) = self.servers.get(&key) else {
            return self.fail(&call, 0, "no language server");
        };
        let session = server.session;
        let State::Running { encoding, .. } = server.state else {
            return self.fail(&call, session, "the language server is not running");
        };
        // A delta against the server's last answer, if it offers deltas
        // and gave that answer an ID in this session.
        let previous = match (&server.state, &d.semantic) {
            (
                State::Running { features, .. },
                Some(SemanticState {
                    session: s,
                    result_id: Some(id),
                    ..
                }),
            ) if features.semantic_delta && *s == session => Some(id.clone()),
            _ => None,
        };
        if !call.kind.is_resolve() {
            if d.revision != call.revision {
                return self.fail(&call, session, "stale request");
            }
            if d.synced != Synced::At(call.revision) {
                return self.fail(&call, session, "the language server is catching up");
            }
        }
        // Nothing for this server's documents overtakes a didClose it
        // owes, calls included (owner review of 10b).
        if !self.servers.get_mut(&key).is_some_and(Server::send_closes) {
            self.retry_soon();
            return self.fail(&call, session, "the language server is catching up");
        }
        let d = &self.docs[&call.doc];
        let (line, character) = to_position(&d.text, call.offset, encoding, d.lone_cr());
        let position = json!({
            "textDocument": { "uri": d.uri },
            "position": { "line": line, "character": character },
        });
        let document = json!({ "textDocument": { "uri": d.uri } });
        let (method, params) = match &call.kind {
            CallKind::Definition => ("textDocument/definition", position),
            CallKind::Hover => ("textDocument/hover", position),
            CallKind::Completion => ("textDocument/completion", position),
            CallKind::CompletionResolve { item } => ("completionItem/resolve", (**item).clone()),
            // The declaration included, as Helix's default
            // (`goto-reference-include-declaration`).
            CallKind::References => {
                let mut params = position;
                params["context"] = json!({ "includeDeclaration": true });
                ("textDocument/references", params)
            }
            CallKind::DocumentSymbols => (
                "textDocument/documentSymbol",
                json!({ "textDocument": { "uri": d.uri } }),
            ),
            CallKind::WorkspaceSymbols { query } => ("workspace/symbol", json!({ "query": query })),
            CallKind::PluginSymbols => (
                "textDocument/documentSymbol",
                json!({ "textDocument": { "uri": d.uri } }),
            ),
            // A plugin's own request (Stage 13c): its document and, if
            // asked, the call's position filled in.
            CallKind::PluginRequest {
                method,
                params,
                position: with_position,
            } => {
                let mut params = params.clone();
                if let Some(map) = params.as_object_mut() {
                    map.entry("textDocument")
                        .or_insert_with(|| json!({ "uri": d.uri }));
                    if *with_position {
                        map.insert(
                            "position".into(),
                            json!({ "line": line, "character": character }),
                        );
                    }
                }
                (method.as_str(), params)
            }
            CallKind::SemanticTokens => match previous {
                Some(id) => {
                    let mut params = document;
                    params["previousResultId"] = json!(id);
                    ("textDocument/semanticTokens/full/delta", params)
                }
                None => ("textDocument/semanticTokens/full", document),
            },
            CallKind::FoldingRanges => ("textDocument/foldingRange", document),
            CallKind::LinkedEditing => ("textDocument/linkedEditingRange", position),
        };
        // The calls this one replaces: cancelled on their servers, never
        // answered. A plugin's call replaces none, and none replaces it
        // (Stage 13c); nor a completion item's resolve: an accepted item's
        // auto-import waits on its answer, and the editor drops answers it
        // no longer wants.
        // A background call (ADR-021) replaces only its own kind's call
        // for its document, and nothing else replaces one.
        let keeps_others = call.kind.is_plugin() || call.kind.is_resolve();
        let background = call.kind.is_background();
        for s in self.servers.values_mut().filter(|_| !keeps_others) {
            let replaced: Vec<i64> = s
                .pending
                .iter()
                .filter(|(_, p)| match p {
                    Pending::Call { call: prev, .. } if background => {
                        prev.doc == call.doc && prev.kind == call.kind
                    }
                    Pending::Call { call: prev, .. } => {
                        !prev.kind.is_plugin()
                            && !prev.kind.is_resolve()
                            && !prev.kind.is_background()
                    }
                    Pending::Debug(_) => false,
                })
                .map(|(id, _)| *id)
                .collect();
            for id in replaced {
                s.pending.remove(&id);
                send_notification(s, "$/cancelRequest", json!({ "id": id }));
            }
        }
        let server = self.servers.get_mut(&key).expect("present");
        let id = server.next_id;
        server.next_id += 1;
        let deadline = Instant::now() + self.options.timeout;
        // Behind its document's sync in the same writer queue.
        let sent = send_body(server, request_body(id, method, params));
        if sent {
            server.pending.insert(id, Pending::Call { call, deadline });
        } else {
            self.fail(&call, session, "the language server's queue is full");
        }
    }

    fn debug_text(&mut self, doc: DocumentId, flag: &str, reply: Sender<Option<String>>) {
        let Some(d) = self.docs.get(&doc) else {
            let _ = reply.send(None);
            return;
        };
        let uri = d.uri.clone();
        let Some(server) = self.servers.get_mut(&d.server) else {
            let _ = reply.send(None);
            return;
        };
        let id = server.next_id;
        server.next_id += 1;
        if send_body(
            server,
            request_body(id, "flash/text", {
                let mut params = json!({ "uri": uri });
                if !flag.is_empty() {
                    params[flag] = json!(true);
                }
                params
            }),
        ) {
            server.pending.insert(id, Pending::Debug(reply));
        } else {
            let _ = reply.send(None);
        }
    }

    fn server_of_session(&self, session: u64) -> Option<(String, PathBuf)> {
        self.servers
            .iter()
            .find(|(_, s)| s.session == session)
            .map(|(k, _)| k.clone())
    }

    /// A message from session `session`'s server.
    fn message(&mut self, session: u64, m: Value) {
        let Some(key) = self.server_of_session(session) else {
            return;
        };
        let has_method = m.get("method").is_some();
        match (m.get("id").cloned(), has_method) {
            // A request from the server: answer so it does not wait.
            (Some(id), true) => {
                let result = if m["method"] == "workspace/configuration" {
                    let n = m["params"]["items"].as_array().map_or(0, Vec::len);
                    Value::Array(vec![Value::Null; n])
                } else {
                    Value::Null
                };
                let body = to_bytes(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
                if let Some(server) = self.servers.get_mut(&key)
                    && !server.answer(body)
                {
                    self.retry_soon();
                }
            }
            (Some(id), false) => {
                if let Some(id) = id.as_i64() {
                    self.response(&key, id, m);
                }
            }
            // Other notifications (progress, logs) are ignored.
            (None, _) => {}
        }
    }

    fn response(&mut self, key: &(String, PathBuf), id: i64, m: Value) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        if let State::Starting { init, .. } = server.state
            && init == id
        {
            return self.initialized(key, m);
        }
        let session = server.session;
        match server.pending.remove(&id) {
            Some(Pending::Call { call, .. }) => {
                let body = match m.get("error") {
                    Some(e) => {
                        // A refused delta is asked in full next time.
                        if call.kind == CallKind::SemanticTokens
                            && let Some(d) = self.docs.get_mut(&call.doc)
                        {
                            d.semantic = None;
                        }
                        ReplyBody::Failed(
                            e["message"]
                                .as_str()
                                .unwrap_or("the server failed")
                                .to_owned(),
                        )
                    }
                    None if call.kind == CallKind::SemanticTokens => {
                        self.semantic_tokens(&call, session, &m["result"])
                    }
                    None => self.reply_body(&call, &m["result"]),
                };
                self.emit(LspEvent::Reply(Reply {
                    id: call.id,
                    session,
                    doc: call.doc,
                    revision: call.revision,
                    body,
                }));
            }
            Some(Pending::Debug(reply)) => {
                let _ = reply.send(m["result"].as_str().map(str::to_owned));
            }
            None => {}
        }
    }

    /// The `initialize` answer: refused (an error, or no capabilities)
    /// stops the server for good; else negotiate, then open the
    /// documents.
    fn initialized(&mut self, key: &(String, PathBuf), m: Value) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        let State::Starting { process, .. } = std::mem::replace(&mut server.state, State::Failed)
        else {
            return;
        };
        let caps = &m["result"]["capabilities"];
        let name = server.config.name.clone();
        if m.get("error").is_some() || !caps.is_object() {
            let why = m["error"]["message"]
                .as_str()
                .unwrap_or("no capabilities in its answer")
                .to_owned();
            // Stopped off this thread; the server stays `Failed` (no
            // restart: it would refuse again).
            let id = server.next_id;
            server.next_id += 1;
            let kill_after = self.options.kill_after;
            self.stopping.retain(|h| !h.is_finished());
            self.stopping
                .push(thread::spawn(move || stop_process(process, id, kill_after)));
            return self.give_up(key, format!("initialization failed: {why}"));
        }
        let encoding = Encoding::from_name(caps["positionEncoding"].as_str());
        let (sync, open_close) = sync_capability(&caps["textDocumentSync"]);
        let comp = &caps["completionProvider"];
        let trigger_characters = comp["triggerCharacters"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let resolve_provider = comp["resolveProvider"].as_bool().unwrap_or(false);
        let features = semantic::features(caps);
        server.state = State::Running {
            process,
            encoding,
            sync,
            open_close,
            trigger_characters,
            resolve_provider,
            features,
        };
        server.backoff = self.options.backoff_start;
        send_notification(server, "initialized", json!({}));
        let docs: Vec<DocumentId> = server.docs.iter().copied().collect();
        self.emit(LspEvent::Status(format!("{name}: started")));
        for doc in docs {
            self.catch_up(doc, None);
        }
    }

    fn reply_body(&self, call: &Call, result: &Value) -> ReplyBody {
        let Some(d) = self.docs.get(&call.doc) else {
            return ReplyBody::Failed("the document closed".into());
        };
        let Some(server) = self.servers.get(&d.server) else {
            return ReplyBody::Failed("no language server".into());
        };
        let State::Running {
            encoding,
            resolve_provider,
            ..
        } = server.state
        else {
            return ReplyBody::Failed("the language server stopped".into());
        };
        let Some((text, lone_cr)) = d.text_at(call.revision) else {
            return ReplyBody::Failed("stale reply".into());
        };
        // Places in the call's own document are where its text was at the
        // call's revision (the server answers in order); elsewhere, where
        // the open document's text is now, as a definition's.
        let snapshot = Snapshot {
            doc: call.doc,
            revision: call.revision,
            text,
            lone_cr,
        };
        match &call.kind {
            CallKind::References => {
                let locations = result.as_array().map_or(&[][..], Vec::as_slice);
                ReplyBody::Locations(
                    locations
                        .iter()
                        .filter_map(|l| {
                            let range = l.get("range")?;
                            self.place(l.get("uri")?.as_str()?, range, encoding, Some(&snapshot))
                        })
                        .collect(),
                )
            }
            CallKind::PluginRequest { .. } => ReplyBody::Json(result.clone()),
            CallKind::FoldingRanges => {
                ReplyBody::FoldingRanges(semantic::folding_ranges(result, text, encoding, lone_cr))
            }
            CallKind::LinkedEditing => {
                ReplyBody::LinkedEditing(semantic::linked_ranges(result, text, encoding, lone_cr))
            }
            // Answered by `semantic_tokens`, which keeps the array.
            CallKind::SemanticTokens => ReplyBody::Failed("unexpected semantic tokens".into()),
            CallKind::DocumentSymbols
            | CallKind::WorkspaceSymbols { .. }
            | CallKind::PluginSymbols => {
                let symbols = flatten_symbols(result)
                    .into_iter()
                    .filter_map(|raw| {
                        let uri = raw.uri.unwrap_or(&d.uri);
                        let location = self.place(uri, raw.range, encoding, Some(&snapshot))?;
                        let extent = raw
                            .extent
                            .and_then(|r| self.place(uri, r, encoding, Some(&snapshot)));
                        Some(Symbol {
                            name: raw.name,
                            kind: raw.kind,
                            container: raw.container,
                            location,
                            extent,
                        })
                    })
                    .collect();
                ReplyBody::Symbols(symbols)
            }
            CallKind::Hover => ReplyBody::Hover(hover_text(&result["contents"])),
            CallKind::Definition => {
                let location = match result {
                    Value::Array(a) => a.first(),
                    Value::Null => None,
                    other => Some(other),
                };
                ReplyBody::Definition(location.and_then(|l| self.location(l, encoding)))
            }
            CallKind::Completion => {
                let items = match result {
                    Value::Array(a) => a.as_slice(),
                    Value::Object(o) => o
                        .get("items")
                        .and_then(Value::as_array)
                        .map_or(&[][..], Vec::as_slice),
                    _ => &[],
                };
                let word = text
                    .slice(flash_core::lsp::word_start(text, call.offset)..call.offset)
                    .map(|w| w.to_string())
                    .unwrap_or_default();
                let mut parsed = completion_items(items, text, &word, encoding, lone_cr);
                if !resolve_provider {
                    for it in &mut parsed {
                        it.resolve_data = None;
                        it.resolved = true;
                    }
                }
                ReplyBody::Completion(parsed)
            }
            CallKind::CompletionResolve { .. } => {
                match completion_item(result, text, encoding, lone_cr) {
                    Some(mut item) => {
                        item.resolve_data = None;
                        item.resolved = true;
                        ReplyBody::ResolvedCompletion(Box::new(item))
                    }
                    None => ReplyBody::Failed("invalid resolved completion item".into()),
                }
            }
        }
    }

    /// A semantic tokens answer (ADR-021): a full one (`data`) replaces
    /// the document's array, a delta (`edits`) edits it; then the whole
    /// array is decoded against the text at the call's revision. A delta
    /// that does not apply drops the array, so the next call asks in full.
    fn semantic_tokens(&mut self, call: &Call, session: u64, result: &Value) -> ReplyBody {
        let Some(d) = self.docs.get_mut(&call.doc) else {
            return ReplyBody::Failed("the document closed".into());
        };
        let Some(server) = self.servers.get(&d.server) else {
            return ReplyBody::Failed("no language server".into());
        };
        let State::Running {
            encoding,
            ref features,
            ..
        } = server.state
        else {
            return ReplyBody::Failed("the language server stopped".into());
        };
        let Some(legend) = features.semantic_tokens.clone() else {
            return ReplyBody::Failed("the server offers no semantic tokens".into());
        };
        let result_id = result["resultId"].as_str().map(str::to_owned);
        let data = if let Some(edits) = result.get("edits") {
            let base = d
                .semantic
                .take()
                .filter(|s| s.session == session)
                .map(|s| s.data);
            let Some(mut data) = base else {
                return ReplyBody::Failed("a semantic tokens delta without a base".into());
            };
            if let Err(why) = semantic::apply_edits(&mut data, edits) {
                return ReplyBody::Failed(format!("semantic tokens delta: {why}"));
            }
            data
        } else {
            match result.get("data").and_then(semantic::data) {
                Some(data) => data,
                None if result.is_null() => Vec::new(),
                None => {
                    d.semantic = None;
                    return ReplyBody::Failed("semantic tokens without data".into());
                }
            }
        };
        let tokens = match d.text_at(call.revision) {
            Some((text, lone_cr)) => {
                semantic::decode(&data, text, encoding, lone_cr, legend.types.len())
            }
            None => {
                d.semantic = None;
                return ReplyBody::Failed("stale reply".into());
            }
        };
        d.semantic = Some(SemanticState {
            session,
            result_id,
            data,
        });
        ReplyBody::SemanticTokens { legend, tokens }
    }

    /// A `Location` or `LocationLink` (a definition: its start only).
    fn location(&self, l: &Value, encoding: Encoding) -> Option<Location> {
        let uri = l.get("uri").or_else(|| l.get("targetUri"))?.as_str()?;
        let range = l.get("range").or_else(|| l.get("targetSelectionRange"))?;
        let mut location = self.place(uri, range, encoding, None)?;
        location.end = None;
        Some(location)
    }

    /// `range` in `uri`'s file: converted to offsets if the file is open
    /// (in `snapshot`'s text if it is that document, else in its text
    /// now), with the range's end.
    fn place(
        &self,
        uri: &str,
        range: &Value,
        encoding: Encoding,
        snapshot: Option<&Snapshot<'_>>,
    ) -> Option<Location> {
        let line = uint(&range["start"]["line"])?;
        let character = uint(&range["start"]["character"])?;
        let end = uint(&range["end"]["line"]).zip(uint(&range["end"]["character"]));
        let mut path = uri_to_path(uri)?;
        let resolved = std::cell::OnceCell::new();
        let found = self.docs.iter().find(|(_, d)| d.is_at(&path, &resolved));
        let convert = |text: &Text, lone_cr: bool, (l, c): (u32, u32)| {
            from_position(text, l, c, encoding, lone_cr)
        };
        let mut open = None;
        let mut end_offset = None;
        if let Some((doc, d)) = found {
            let (revision, text, lone_cr) = match snapshot.filter(|s| s.doc == *doc) {
                Some(s) => (s.revision, s.text, s.lone_cr),
                None => (d.revision, &d.text, d.lone_cr()),
            };
            open = Some((*doc, revision, convert(text, lone_cr, (line, character))));
            end_offset = end.map(|e| convert(text, lone_cr, e));
            // The document's own spelling of the path.
            path = d.path.clone();
        }
        Some(Location {
            path,
            open,
            line,
            character,
            utf16: encoding == Encoding::Utf16,
            end: end.map(|(line, character)| LocationEnd {
                line,
                character,
                offset: end_offset,
            }),
        })
    }

    /// Session `session`'s process ended (its reader saw the end of its
    /// output). Ignored if that session already ended (a start that
    /// timed out, a refused `initialize`).
    fn exited(&mut self, session: u64) {
        let Some(key) = self.server_of_session(session) else {
            return;
        };
        if matches!(
            self.servers[&key].state,
            State::Starting { .. } | State::Running { .. }
        ) {
            self.crashed(&key, "stopped");
        }
    }

    /// Ends server `key`'s session (`why`: for the status line): its
    /// process killed, its calls failed, its documents' session ended in
    /// the editor; then a restart with backoff, or none after too many.
    fn crashed(&mut self, key: &(String, PathBuf), why: &str) {
        let options = self.options;
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        let session = server.session;
        let pending: Vec<Call> = server
            .pending
            .drain()
            .filter_map(|(_, p)| match p {
                Pending::Call { call, .. } => Some(call),
                _ => None,
            })
            .collect();
        if let State::Starting { process, .. } | State::Running { process, .. } =
            std::mem::replace(&mut server.state, State::Failed)
        {
            // SIGKILL; the wait reaps it at once.
            let mut child = process.child;
            let _ = child.kill();
            let _ = child.wait();
        }
        let now = Instant::now();
        server.crashes.push_back(now);
        while server
            .crashes
            .front()
            .is_some_and(|&t| now.duration_since(t) > options.crash_window)
        {
            server.crashes.pop_front();
        }
        let name = server.config.name.clone();
        let (message, gave_up) = if server.crashes.len() > options.crash_limit {
            server.state = State::Failed;
            (format!("{why} too often; not restarting"), true)
        } else {
            let delay = server.backoff;
            server.backoff = (server.backoff * 2).min(options.backoff_max);
            server.state = State::Waiting { at: now + delay };
            let m = format!("{name}: {why}; restarting in {} s", delay.as_secs_f32());
            (m, false)
        };
        let docs: Vec<DocumentId> = server.docs.iter().copied().collect();
        for call in pending {
            self.fail(&call, session, "the language server stopped");
        }
        for doc in docs {
            let Some(d) = self.docs.get_mut(&doc) else {
                continue;
            };
            let was_open = d.synced != Synced::Closed;
            d.synced = Synced::Closed;
            if was_open {
                self.emit(LspEvent::Stopped { doc, session });
            }
        }
        if gave_up {
            self.give_up(key, message);
        } else {
            self.emit(LspEvent::Status(message));
        }
    }

    /// Converts the raw diagnostics waiting from the readers.
    fn raw_diagnostics(&mut self) {
        self.shared.raw_waiting.store(false, Ordering::SeqCst);
        let raw: HashMap<u64, HashMap<String, Value>> =
            std::mem::take(&mut *lock(&self.shared.raw));
        let mut any = false;
        for (session, by_uri) in raw {
            let Some(key) = self.server_of_session(session) else {
                continue;
            };
            let encoding = match self.servers[&key].state {
                State::Running { encoding, .. } => encoding,
                _ => continue,
            };
            for (uri, params) in by_uri {
                let Some(path) = uri_to_path(&uri) else {
                    continue;
                };
                let resolved = std::cell::OnceCell::new();
                let Some((&doc, d)) = self
                    .docs
                    .iter()
                    .find(|(_, d)| d.server == key && d.is_at(&path, &resolved))
                else {
                    continue;
                };
                // Versioned only (owner: unversioned is a later choice);
                // converted against the text of that version.
                // A version from before this attachment (a late publish
                // across a reopen of the same URI) is not this one's.
                let Some(revision) = params["version"].as_i64().and_then(|v| d.revision_of(v))
                else {
                    continue;
                };
                let Some((text, lone_cr)) = d.text_at(revision) else {
                    continue;
                };
                let all = params["diagnostics"]
                    .as_array()
                    .map_or(&[][..], Vec::as_slice);
                let items: Vec<Diagnostic> = all
                    .iter()
                    .take(MAX_DIAGNOSTICS)
                    .filter_map(|v| diagnostic(v, text, encoding, lone_cr))
                    .collect();
                let batch = Diagnostics {
                    doc,
                    session,
                    attachment: d.attachment,
                    revision,
                    dropped: all.len().saturating_sub(MAX_DIAGNOSTICS),
                    items,
                };
                // A batch for an older revision of the same attachment
                // (a late publish converted in a later drain) does not
                // replace a newer one still waiting (owner review of
                // 10b, fourth round).
                let mut waiting = lock(&self.shared.diagnostics);
                let newer_waits = waiting.get(&doc).is_some_and(|w| {
                    (w.session, w.attachment) == (batch.session, batch.attachment)
                        && w.revision > batch.revision
                });
                if !newer_waits {
                    waiting.insert(doc, batch);
                }
                any = true;
            }
        }
        if any && !self.shared.ready_sent.swap(true, Ordering::SeqCst) {
            self.emit(LspEvent::DiagnosticsReady);
        }
    }

    /// Stops every server at once, and waits for those already stopping.
    fn shutdown(&mut self) {
        let servers: Vec<Server> = self.servers.drain().map(|(_, s)| s).collect();
        let kill_after = self.options.kill_after;
        let mut handles: Vec<_> = servers
            .into_iter()
            .map(|s| thread::spawn(move || stop(s, kill_after)))
            .collect();
        handles.append(&mut self.stopping);
        for h in handles {
            let _ = h.join();
        }
    }
}

/// Sends `shutdown`, then `exit` once the server has answered, and kills
/// it if it is still running after `kill_after` (the wait for the answer
/// included).
fn stop(server: Server, kill_after: Duration) {
    if let State::Starting { process, .. } | State::Running { process, .. } = server.state {
        stop_process(process, server.next_id, kill_after);
    }
}

/// [`stop`] for a process alone (`id`: the `shutdown` request's).
fn stop_process(process: Proc, id: i64, kill_after: Duration) {
    let deadline = Instant::now() + kill_after;
    // Into the writer's queue if there is room; a backed-up server is
    // killed after `kill_after` anyway.
    process.shutdown.expect(id);
    if process.try_send(request_body(id, "shutdown", Value::Null)) {
        // `exit` only after the answer (the protocol's order).
        process.shutdown.wait(deadline);
    }
    let _ = process.try_send(to_bytes(
        &json!({ "jsonrpc": "2.0", "method": "exit", "params": Value::Null }),
    ));
    let mut child = process.child;
    drop(process.writer);
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn version(revision: Revision) -> i64 {
    i64::try_from(revision.get()).unwrap_or(i64::MAX)
}

fn to_bytes(v: &Value) -> Vec<u8> {
    sonic_rs::to_vec(v).unwrap_or_default()
}

fn request_body(id: i64, method: &str, params: Value) -> Vec<u8> {
    to_bytes(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
}

/// Queues `body` for the server's writer; `false` if it is full or gone.
fn send_body(server: &mut Server, body: Vec<u8>) -> bool {
    match &server.state {
        State::Starting { process, .. } | State::Running { process, .. } => process.try_send(body),
        _ => false,
    }
}

/// Whether the server's writer can take another body now ([`Proc::has_room`]).
/// Checked before building a whole text, which would otherwise be built
/// and dropped on every retry while the server is not reading.
fn has_room(server: &Server) -> bool {
    match &server.state {
        State::Starting { process, .. } | State::Running { process, .. } => process.has_room(),
        _ => false,
    }
}

fn send_notification(server: &mut Server, method: &str, params: Value) -> bool {
    send_body(
        server,
        to_bytes(&json!({ "jsonrpc": "2.0", "method": method, "params": params })),
    )
}

fn initialize_params(root: &Path) -> Value {
    let uri = file_uri(root);
    let name = root
        .file_name()
        .map_or_else(|| "root".to_owned(), |n| n.to_string_lossy().into_owned());
    let mut params = json!({
        "processId": std::process::id(),
        "rootUri": uri,
        "workspaceFolders": [{ "uri": uri, "name": name }],
        "clientInfo": { "name": "flash" },
        "capabilities": {
            "general": { "positionEncodings": ["utf-8", "utf-16"] },
            "textDocument": {
                "synchronization": { "dynamicRegistration": false },
                "publishDiagnostics": { "versionSupport": true },
                "hover": { "contentFormat": ["markdown", "plaintext"] },
                "definition": { "linkSupport": false },
                "completion": {
                    "completionItem": {
                        "snippetSupport": false,
                        "labelDetailsSupport": true,
                        "resolveSupport": {
                            "properties": ["documentation", "detail", "additionalTextEdits"]
                        }
                    }
                },
            },
            "workspace": { "configuration": true, "workspaceFolders": true },
            "window": { "workDoneProgress": false },
        },
    });
    // Semantic tokens, folding and linked editing ranges (ADR-021).
    if let (Some(document), Value::Object(more)) = (
        params["capabilities"]["textDocument"].as_object_mut(),
        semantic::client_capabilities(),
    ) {
        document.extend(more);
    }
    params
}

/// Starts `config`'s process in `root` with a writer and a reader thread.
fn spawn_process(
    config: &ServerConfig,
    root: &Path,
    session: u64,
    outbound: usize,
    tx: SyncSender<Input>,
    shared: Arc<Shared>,
) -> io::Result<Proc> {
    let mut child = Command::new(&config.command)
        .args(&config.args)
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdin = child.stdin.take().expect("piped");
    let stdout = child.stdout.take().expect("piped");
    let capacity = outbound.max(1);
    let (writer, outbound) = mpsc::sync_channel::<Vec<u8>>(capacity);
    let queued = Arc::new(AtomicUsize::new(0));
    let taken = Arc::clone(&queued);
    let shutdown = Arc::new(ShutdownReply::default());
    let answered = Arc::clone(&shutdown);
    if let Err(e) = thread::Builder::new()
        .name("flash-lsp-write".to_owned())
        .spawn(move || {
            let mut stdin = BufWriter::with_capacity(64 << 10, stdin);
            for body in outbound {
                taken.fetch_sub(1, Ordering::SeqCst);
                if write_message(&mut stdin, &body).is_err() {
                    break;
                }
            }
        })
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    if let Err(e) = thread::Builder::new()
        .name("flash-lsp-read".to_owned())
        .spawn(move || {
            let mut r = BufReader::with_capacity(64 << 10, stdout);
            while let Ok(Some(body)) = read_message(&mut r, MAX_MESSAGE) {
                let Ok(mut m) = sonic_rs::from_slice::<Value>(&body) else {
                    continue;
                };
                answered.read(&m);
                if m["method"] == "textDocument/publishDiagnostics" {
                    // Moved out, not copied, and before the lock the
                    // manager takes them under (owner audit).
                    let params = m["params"].take();
                    queue_publish(lock(&shared.raw).entry(session).or_default(), params);
                    if !shared.raw_waiting.swap(true, Ordering::SeqCst)
                        && tx.send(Input::RawDiagnostics).is_err()
                    {
                        return;
                    }
                    continue;
                }
                if tx.send(Input::Message(session, m)).is_err() {
                    return;
                }
            }
            answered.ended();
            let _ = tx.send(Input::Exited(session));
        })
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    Ok(Proc {
        child,
        writer,
        queued,
        capacity,
        shutdown,
    })
}

/// Queues a `publishDiagnostics`'s params for the manager, keeping per
/// URI the publish with the highest version (wire versions only grow,
/// across reopens too; Stage 10b R10). A later arrival wins only a tie, so
/// a stale publish arriving after a fresh one before the manager drains
/// them cannot replace it (owner review of 10b, fourth round). An
/// unversioned publish ranks below any versioned one.
fn queue_publish(by_uri: &mut HashMap<String, Value>, params: Value) {
    let uri = params["uri"].as_str().unwrap_or_default().to_owned();
    let version = |p: &Value| p["version"].as_i64();
    match by_uri.get(&uri) {
        Some(old) if version(old) > version(&params) => {}
        _ => {
            by_uri.insert(uri, params);
        }
    }
}

/// An LSP `uinteger` (a line or character), saturated to `u32::MAX`: a
/// larger one lies past any text and is clamped to its end, never wrapped
/// to a small one (owner audit).
/// A call's document as the call saw it: places in it are converted
/// against this text.
struct Snapshot<'a> {
    doc: DocumentId,
    revision: Revision,
    text: &'a Text,
    lone_cr: bool,
}

/// A symbol from a reply before conversion: its file (`None`: the call's
/// document), the range to go to, and the range of all of it.
#[derive(Debug, PartialEq)]
struct RawSymbol<'a> {
    name: String,
    kind: u32,
    container: Option<String>,
    uri: Option<&'a str>,
    range: &'a Value,
    extent: Option<&'a Value>,
}

/// The symbols of a `documentSymbol` or `workspace/symbol` answer, in
/// order: a nested `DocumentSymbol` tree flattened depth first, each
/// child with its parent's name as its container and its name's range
/// (`selectionRange`, as Helix) and its whole `range` as its extent; a
/// flat `SymbolInformation` with its `containerName` and location's range
/// (which LSP has span the whole symbol) as both. An entry without a range
/// (a `WorkspaceSymbol` whose location is only a URI) is skipped.
fn flatten_symbols(result: &Value) -> Vec<RawSymbol<'_>> {
    let top = result.as_array().map_or(&[][..], Vec::as_slice);
    let mut out = Vec::new();
    // Depth first, in order, without recursion (a reply can nest deeply).
    let mut stack: Vec<(&Value, Option<&str>)> = top.iter().rev().map(|v| (v, None)).collect();
    while let Some((v, parent)) = stack.pop() {
        let Some(name) = v["name"].as_str() else {
            continue;
        };
        let kind = uint(&v["kind"]).unwrap_or(0);
        if let Some(location) = v.get("location") {
            if location.get("range").is_some() {
                out.push(RawSymbol {
                    name: name.to_owned(),
                    kind,
                    container: v["containerName"].as_str().map(str::to_owned),
                    uri: location["uri"].as_str(),
                    range: &location["range"],
                    extent: Some(&location["range"]),
                });
            }
            continue;
        }
        if let Some(range) = v.get("selectionRange").or_else(|| v.get("range")) {
            out.push(RawSymbol {
                name: name.to_owned(),
                kind,
                container: parent.map(str::to_owned),
                uri: None,
                range,
                extent: v.get("range"),
            });
        }
        if let Some(children) = v["children"].as_array() {
            stack.extend(children.iter().rev().map(|c| (c, Some(name))));
        }
    }
    out
}

fn uint(v: &Value) -> Option<u32> {
    v.as_u64().map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

/// Encoded bytes of content changes one didChange may carry for commits
/// caught up together: well under a server's frame limit (64 MiB for
/// Flash's own reader), so batching never makes a frame a server cannot
/// read. A commit larger than this goes alone, as a whole text does.
const FRAME_BUDGET: usize = 1 << 20;

/// The commits' content changes as didChange frames, each at its last
/// commit's revision: consecutive commits share a frame while their
/// encoded changes fit in `budget`; one that would not fit starts the
/// next (alone if it is over the budget itself). Split only between
/// commits, so every frame ends at a revision the editor had.
fn frames(
    commits: impl IntoIterator<Item = (Revision, Vec<Value>)>,
    budget: usize,
) -> Vec<(Revision, Vec<Value>)> {
    let commits: Vec<(Revision, Vec<Value>)> = commits.into_iter().collect();
    // One commit goes alone whatever its size: nothing to measure (the
    // common case, a key typed while the server keeps up; review).
    if commits.len() < 2 {
        return commits;
    }
    let mut out: Vec<(Revision, Vec<Value>)> = Vec::new();
    let mut used = 0;
    for (revision, changes) in commits {
        let size: usize = changes.iter().map(encoded_len).sum();
        match out.last_mut() {
            Some((last, frame)) if used + size <= budget => {
                *last = revision;
                frame.extend(changes);
                used += size;
            }
            _ => {
                out.push((revision, changes));
                used = size;
            }
        }
    }
    out
}

/// The length of `v` as JSON, counted without building it.
fn encoded_len(v: &Value) -> usize {
    struct Count(usize);
    impl io::Write for Count {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    // Writing to a counter cannot fail; a Value always serializes.
    let _ = serde_json::to_writer(&mut count, v);
    count.0
}

fn diagnostic(v: &Value, text: &Text, enc: Encoding, lone_cr: bool) -> Option<Diagnostic> {
    let range = v.get("range")?;
    let at = |p: &Value| -> Option<usize> {
        Some(from_position(
            text,
            uint(&p["line"])?,
            uint(&p["character"])?,
            enc,
            lone_cr,
        ))
    };
    let start = at(&range["start"])?;
    let end = at(&range["end"])?.max(start);
    let severity = match v["severity"].as_u64() {
        Some(2) => Severity::Warning,
        Some(3) => Severity::Info,
        Some(4) => Severity::Hint,
        _ => Severity::Error,
    };
    let mut message = v["message"].as_str().unwrap_or_default().to_owned();
    message.truncate(message.floor_char_boundary_compat(1000));
    Some(Diagnostic {
        start,
        end,
        severity,
        message,
    })
}

/// `char::floor_char_boundary` is newer than the build minimum.
trait FloorBoundary {
    fn floor_char_boundary_compat(&self, at: usize) -> usize;
}

impl FloorBoundary for String {
    fn floor_char_boundary_compat(&self, at: usize) -> usize {
        let mut at = at.min(self.len());
        while !self.is_char_boundary(at) {
            at -= 1;
        }
        at
    }
}

fn hover_text(contents: &Value) -> Option<String> {
    fn part(v: &Value) -> Option<String> {
        match v {
            // Legacy MarkedString: a string is Markdown, a language/value pair is code.
            Value::String(s) => Some(hover_markdown(s)),
            Value::Object(o) => {
                let value = o.get("value")?.as_str()?;
                Some(
                    if o.get("kind").and_then(Value::as_str) == Some("markdown") {
                        hover_markdown(value)
                    } else {
                        value.to_owned()
                    },
                )
            }
            _ => None,
        }
    }
    let text = match contents {
        Value::Array(a) => a.iter().filter_map(part).collect::<Vec<_>>().join("\n"),
        v => part(v)?,
    };
    let text = text.trim_end();
    (!text.trim().is_empty()).then(|| text.to_owned())
}

/// Flatten Markdown to readable terminal text without interpreting code as markup.
fn hover_markdown(source: &str) -> String {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};

    let mut out = String::new();
    for event in Parser::new(source) {
        match event {
            Event::Text(s) | Event::Code(s) | Event::InlineHtml(s) | Event::Html(s) => {
                out.push_str(&s)
            }
            Event::SoftBreak => out.push(' '),
            Event::HardBreak => out.push('\n'),
            Event::Start(Tag::Item) => out.push_str("• "),
            Event::End(TagEnd::Item) => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            Event::End(
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::List(_),
            )
            | Event::Rule
                if !out.is_empty() && !out.ends_with("\n\n") =>
            {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push('\n');
            }
            _ => {}
        }
    }
    out.truncate(out.trim_end_matches('\n').len());
    out
}

/// Completion items kept from one answer, at most (after matching).
const MAX_COMPLETIONS: usize = 500;

/// How the server orders an item: its `sortText`, else its label.
fn sort_key(item: &Value) -> &str {
    item["sortText"]
        .as_str()
        .or_else(|| item["label"].as_str())
        .unwrap_or("")
}

/// A completion reply's items for `word` (the word before the cursor), as
/// [`flash_core::lsp::matching`] orders them (by match group, then the
/// server's order: `sortText`, else the label), at most
/// [`MAX_COMPLETIONS`]. Matched on the raw items' filter text first, so
/// only the items kept are sorted and decoded (positions converted,
/// `additionalTextEdits` read): an item that does not decode is skipped
/// as before, and the next one taken.
fn completion_items(
    items: &[Value],
    text: &Text,
    word: &str,
    encoding: Encoding,
    lone_cr: bool,
) -> Vec<CompletionItem> {
    let lower = word.to_lowercase();
    // (group, sort key, item): each key looked up once, not per compare.
    let mut ranked: Vec<(u8, &str, &Value)> = items
        .iter()
        .filter_map(|item| {
            let label = item["label"].as_str()?;
            let filter = item["filterText"].as_str().unwrap_or(label);
            let rank = flash_core::lsp::match_rank(filter, word, &lower)?;
            Some((rank, sort_key(item), item))
        })
        .collect();
    // Stable: equal keys keep the server's list order.
    ranked.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    ranked
        .into_iter()
        .filter_map(|(_, _, item)| completion_item(item, text, encoding, lone_cr))
        .take(MAX_COMPLETIONS)
        .collect()
}

fn completion_item(
    item: &Value,
    text: &Text,
    enc: Encoding,
    lone_cr: bool,
) -> Option<CompletionItem> {
    let label = item["label"].as_str()?.to_owned();
    let filter = item["filterText"].as_str().unwrap_or(&label).to_owned();
    let edit = item.get("textEdit");
    let insert = match edit {
        Some(e) => e["newText"].as_str()?,
        None => item["insertText"].as_str().unwrap_or(&label),
    }
    .to_owned();
    let bytes = |range: &Value, exact: bool| {
        let at = |p: &Value| -> Option<usize> {
            let line = uint(&p["line"])?;
            let col = uint(&p["character"])?;
            let byte = from_position(text, line, col, enc, lone_cr);
            if !exact {
                return Some(byte);
            }
            // Exact, or clamped to the end of an existing line (LSP: a
            // column past the line's length is its length). A position
            // inside a char rounds down to a byte the char follows, never
            // the line's end, so it is still refused.
            let (got_line, got_col) = to_position(text, byte, enc, lone_cr);
            let clamped =
                got_col < col && byte == from_position(text, line, u32::MAX, enc, lone_cr);
            (got_line == line && (got_col == col || clamped)).then_some(byte)
        };
        let start = at(&range["start"])?;
        let end = at(&range["end"])?;
        (start <= end).then_some((start, end))
    };
    let replace = match edit {
        Some(e) => Some(bytes(e.get("range").or_else(|| e.get("replace"))?, false)?),
        None => None,
    };
    let mut additional = Vec::new();
    if let Some(edits) = item.get("additionalTextEdits") {
        for e in edits.as_array()? {
            let (start, end) = bytes(&e["range"], true)?;
            additional.push((start..end, e["newText"].as_str()?.to_owned()));
        }
    }
    let kind = item["kind"].as_u64().and_then(|k| u32::try_from(k).ok());
    let detail = item["detail"]
        .as_str()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_owned);
    let label_details = item.get("labelDetails");
    let label_detail = label_details
        .and_then(|d| d["detail"].as_str())
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_owned);
    let label_description = label_details
        .and_then(|d| d["description"].as_str())
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_owned);
    let needs_resolve = additional.is_empty();
    let resolve_data = if needs_resolve {
        Some(Arc::new(item.clone()))
    } else {
        None
    };
    Some(CompletionItem {
        label,
        filter,
        insert,
        replace,
        additional,
        kind,
        detail,
        label_detail,
        label_description,
        resolve_data,
        resolved: !needs_resolve,
    })
}

/// `path` made absolute against the working directory (no file system
/// access; `..` kept).
fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The outermost ancestor directory of `path` holding one of `roots`,
/// below `$HOME`; else `path`'s directory. A relative `path` is taken
/// from the working directory.
pub fn workspace_root(path: &Path, roots: &[String]) -> PathBuf {
    let path = absolute(path);
    let dir = path
        .parent()
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut found = None;
    for ancestor in dir.ancestors() {
        if home
            .as_deref()
            .is_some_and(|h| ancestor == h || h.starts_with(ancestor))
        {
            break;
        }
        if roots.iter().any(|m| ancestor.join(m).exists()) {
            found = Some(ancestor.to_path_buf());
        }
    }
    found.unwrap_or(dir)
}

/// The name part of a server's key: its name and a fingerprint of its
/// whole configuration, so a document attached with a changed command,
/// args or roots starts a server of its own instead of joining the one
/// running the old configuration (which stops when its last document
/// leaves; Stage 10b).
fn server_key(config: &ServerConfig) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    config.hash(&mut h);
    format!("{}#{:016x}", config.name, h.finish())
}

/// `file://` URI of an absolute (or made absolute) path, percent-encoded.
pub fn file_uri(path: &Path) -> String {
    let absolute = absolute(path);
    let mut out = String::from("file://");
    for b in absolute.to_string_lossy().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The path of a `file://` URI. Its authority must be empty or
/// `localhost` (any case); another host's file is not a local path (owner
/// audit: `file://localhost/a` read as the relative `localhost/a`).
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let slash = rest.find('/')?;
    let (host, rest) = rest.split_at(slash);
    if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(String::from_utf8(out).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_renders_markdown_but_preserves_literal_code_and_plaintext() {
        let md = "```rust\ncore::time::Duration\n```\n\n```rust\npub const fn from_millis(millis: u64) -> Duration\n```\n\n---\n\nCreates a `Duration`.";
        assert_eq!(
            hover_text(&json!({"kind": "markdown", "value": md})).as_deref(),
            Some(
                "core::time::Duration\n\npub const fn from_millis(millis: u64) -> Duration\n\nCreates a Duration."
            )
        );
        assert_eq!(
            hover_text(&json!({"kind": "plaintext", "value": md})).as_deref(),
            Some(md)
        );
        assert_eq!(
            hover_text(&json!(["**Example**", {"language":"rust","value":"// `literal`"}]))
                .as_deref(),
            Some("Example\n// `literal`")
        );
    }

    /// The old path: every item sorted and decoded, then matched, then
    /// capped; the raw-first path must give the same items.
    fn completions_the_old_way(items: &[Value], text: &Text, word: &str) -> Vec<CompletionItem> {
        let mut sorted: Vec<&Value> = items.iter().collect();
        sorted.sort_by(|a, b| sort_key(a).cmp(sort_key(b)));
        let all: Vec<CompletionItem> = sorted
            .into_iter()
            .filter_map(|item| completion_item(item, text, Encoding::Utf16, false))
            .collect();
        let mut items = flash_core::lsp::matching(all, word);
        items.truncate(MAX_COMPLETIONS);
        items
    }

    fn completion_reply(n: usize) -> Vec<Value> {
        (0..n)
            .map(|i| {
                let label = match i % 5 {
                    0 => format!("value_{i}"),
                    1 => format!("Value{i}"),
                    2 => format!("my_val_{i}"),
                    3 => format!("other{i}"),
                    _ => format!("v_a_l{i}"),
                };
                let mut item = serde_json::json!({ "label": label });
                if i % 3 == 0 {
                    item["sortText"] = format!("{:05}", (i * 7919) % n).into();
                }
                if i % 4 == 0 {
                    item["filterText"] = format!("val{i}").into();
                }
                // Some do not decode: a text edit without its new text.
                if i % 11 == 0 {
                    item["textEdit"] = serde_json::json!({ "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 0, "character": 0 } } });
                }
                if i % 6 == 0 {
                    item["additionalTextEdits"] = serde_json::json!([{ "range": {
                        "start": { "line": 1, "character": 0 },
                        "end": { "line": 1, "character": 0 } }, "newText": "use x;\n" }]);
                }
                item
            })
            .collect()
    }

    #[test]
    fn completions_are_matched_before_decoding_with_the_same_result() {
        let text = Text::from("fn main() {\n    val\n}\n");
        let items = completion_reply(5_000);
        for word in ["", "val", "Val", "vl", "zzz", "value_1"] {
            let got = completion_items(&items, &text, word, Encoding::Utf16, false);
            let want = completions_the_old_way(&items, &text, word);
            assert_eq!(got, want, "word {word:?}");
        }
        assert_eq!(
            completion_items(&items, &text, "val", Encoding::Utf16, false).len(),
            MAX_COMPLETIONS
        );
    }

    fn range(sl: u32, sc: u32, el: u32, ec: u32) -> Value {
        json!({ "start": { "line": sl, "character": sc }, "end": { "line": el, "character": ec } })
    }

    #[test]
    fn document_symbols_are_flattened_with_containers() {
        // Nested: depth first, the name's range, the parent as container.
        let nested = json!([
            { "name": "outer", "kind": 2, "range": range(0, 0, 9, 1),
              "selectionRange": range(0, 4, 0, 9),
              "children": [
                { "name": "inner", "kind": 12, "range": range(1, 0, 3, 1),
                  "selectionRange": range(1, 3, 1, 8),
                  "children": [
                    { "name": "deep", "kind": 13, "range": range(2, 4, 2, 8) }
                  ] },
                { "name": "second", "kind": 12, "range": range(4, 0, 4, 9),
                  "selectionRange": range(4, 3, 4, 9) }
              ] },
            { "name": "after", "kind": 23, "range": range(10, 0, 10, 5),
              "selectionRange": range(10, 0, 10, 5) }
        ]);
        let got: Vec<(String, u32, Option<String>, u32)> = flatten_symbols(&nested)
            .into_iter()
            .map(|r| {
                (
                    r.name,
                    r.kind,
                    r.container,
                    uint(&r.range["start"]["character"]).unwrap(),
                )
            })
            .collect();
        let want = [
            ("outer", 2, None, 4),
            ("inner", 12, Some("outer"), 3),
            ("deep", 13, Some("inner"), 4),
            ("second", 12, Some("outer"), 3),
            ("after", 23, None, 0),
        ];
        let want: Vec<_> = want
            .iter()
            .map(|&(n, k, c, ch)| (n.to_owned(), k, c.map(str::to_owned), ch))
            .collect();
        assert_eq!(got, want);
        // Flat: the container's name and the location's file and range; a
        // workspace symbol with only a URI is skipped.
        let flat = json!([
            { "name": "f", "kind": 12, "containerName": "m",
              "location": { "uri": "file:///w/b.rs", "range": range(3, 1, 3, 2) } },
            { "name": "lazy", "kind": 12, "location": { "uri": "file:///w/c.rs" } }
        ]);
        let got = flatten_symbols(&flat);
        assert_eq!(got.len(), 1);
        assert_eq!(
            (
                got[0].name.as_str(),
                got[0].container.as_deref(),
                got[0].uri
            ),
            ("f", Some("m"), Some("file:///w/b.rs"))
        );
        assert!(flatten_symbols(&Value::Null).is_empty());
    }

    /// Each symbol keeps its whole range (what a picker preview
    /// highlights): a nested one's `range`, a flat one's location's.
    #[test]
    fn symbols_keep_their_whole_extent() {
        let nested = json!([
            { "name": "f", "kind": 12, "range": range(0, 0, 4, 1),
              "selectionRange": range(0, 3, 0, 4),
              "children": [
                { "name": "x", "kind": 13, "range": range(1, 8, 1, 9) }
              ] }
        ]);
        let got = flatten_symbols(&nested);
        assert_eq!(got[0].range, &range(0, 3, 0, 4));
        assert_eq!(got[0].extent, Some(&range(0, 0, 4, 1)));
        // Only a range: it is both.
        assert_eq!(got[1].range, &range(1, 8, 1, 9));
        assert_eq!(got[1].extent, Some(&range(1, 8, 1, 9)));
        let flat = json!([
            { "name": "g", "kind": 12,
              "location": { "uri": "file:///w/b.rs", "range": range(2, 0, 7, 1) } }
        ]);
        let got = flatten_symbols(&flat);
        assert_eq!(got[0].extent, Some(&range(2, 0, 7, 1)));
    }

    /// Owner audit: a line or character past `u32::MAX` was truncated
    /// (line 2^32 read as line 0). It saturates, so it lands past the
    /// text's end and is clamped there, as any line past the end is.
    #[test]
    fn a_position_past_u32_saturates() {
        let text = Text::from("ab\ncd\n");
        let huge = u64::from(u32::MAX) + 1;
        let range = json!({
            "start": {"line": huge, "character": 0},
            "end": {"line": huge, "character": huge},
        });
        let d = diagnostic(
            &json!({"range": range, "message": "m"}),
            &text,
            Encoding::Utf8,
            false,
        )
        .unwrap();
        assert_eq!((d.start, d.end), (6, 6));
        let d = diagnostic(
            &json!({"range": {
                "start": {"line": 1, "character": huge},
                "end": {"line": 1, "character": huge},
            }, "message": "m"}),
            &text,
            Encoding::Utf8,
            false,
        )
        .unwrap();
        assert_eq!((d.start, d.end), (5, 5), "the line's end");
        let item = completion_item(
            &json!({"label": "x", "textEdit": {"newText": "x", "range": range}}),
            &text,
            Encoding::Utf8,
            false,
        )
        .unwrap();
        assert_eq!(item.replace, Some((6, 6)));
    }

    #[test]
    fn frames_split_between_commits_at_the_byte_budget() {
        let r = Revision::from_raw;
        // Each change is `"xxxx"` (6 bytes encoded) or `"\u0001"` (8).
        let commit = |n: u64, text: &str| (r(n), vec![json!(text)]);
        let shape = |frames: Vec<(Revision, Vec<Value>)>| -> Vec<(u64, usize)> {
            frames
                .into_iter()
                .map(|(rev, c)| (rev.get(), c.len()))
                .collect()
        };
        let small = || (1..=4).map(|n| commit(n, "xxxx"));
        assert_eq!(shape(frames(small(), 24)), [(4, 4)]);
        assert_eq!(shape(frames(small(), 23)), [(3, 3), (4, 1)]);
        assert_eq!(shape(frames(small(), 12)), [(2, 2), (4, 2)]);
        // A commit over the budget goes alone; the ones around it do not.
        let big = "\u{1}".repeat(10);
        let mixed = [
            commit(1, "xxxx"),
            commit(2, &big),
            commit(3, "xxxx"),
            commit(4, "xxxx"),
        ];
        assert_eq!(shape(frames(mixed, 20)), [(1, 1), (2, 1), (4, 2)]);
        assert_eq!(encoded_len(&json!("\u{1}")), 8);
        assert!(frames(std::iter::empty(), 10).is_empty());
        // Alone, even over the budget (not sized).
        assert_eq!(shape(frames([commit(7, &big)], 1)), [(7, 1)]);
    }

    #[test]
    fn completion_additional_edits_use_negotiated_offsets() {
        let text = Text::from("😀x\r\nve");
        let mut candidate = json!({"label":"vector", "additionalTextEdits":[{
            "range": {"start":{"line":0,"character":2}, "end":{"line":0,"character":3}},
            "newText":"import"
        }]});
        let parse = |v: &Value| completion_item(v, &text, Encoding::Utf16, false);
        assert_eq!(
            parse(&candidate).unwrap().additional,
            [(4..5, "import".into())]
        );
        // Never apply only the primary edit, or round down half a surrogate pair.
        candidate["additionalTextEdits"][0]["range"]["start"]["character"] = json!(1);
        assert!(parse(&candidate).is_none());
        assert!(parse(&json!({"label":"x","textEdit":{"newText":"y"}})).is_none());
    }

    /// Review: a column past its line's end clamps to the end (LSP
    /// 3.17, Position), so the import is kept; one inside a character is
    /// still refused, and so is a line past the last.
    #[test]
    fn completion_additional_edits_clamp_columns_past_the_line() {
        let text = Text::from("a\r\n😀\r\nz");
        let at = |line: u32, character: u32, enc: Encoding| {
            let item = json!({"label":"v", "additionalTextEdits":[{
                "range": {"start":{"line":line,"character":character},
                          "end":{"line":line,"character":character}},
                "newText":"i"
            }]});
            completion_item(&item, &text, enc, false).map(|c| c.additional[0].0.start)
        };
        for enc in [Encoding::Utf8, Encoding::Utf16] {
            assert_eq!(at(0, 99, enc), Some(1), "{enc:?}");
            assert_eq!(at(1, 99, enc), Some(7), "{enc:?}");
            assert_eq!(at(2, 1, enc), Some(10), "{enc:?}");
            assert_eq!(at(2, 5, enc), Some(10), "{enc:?}");
            assert_eq!(at(3, 0, enc), None, "{enc:?}");
        }
        // Inside the emoji: half a surrogate pair, or mid-sequence.
        assert_eq!(at(1, 1, Encoding::Utf16), None);
        assert_eq!(at(1, 2, Encoding::Utf8), None);
        assert_eq!(at(1, 2, Encoding::Utf16), Some(7));
    }

    #[test]
    fn uris_round_trip() {
        let p = Path::new("/tmp/a b/é.rs");
        let uri = file_uri(p);
        assert_eq!(uri, "file:///tmp/a%20b/%C3%A9.rs");
        assert_eq!(uri_to_path(&uri).unwrap(), p);
        assert_eq!(uri_to_path("http://x"), None);
        assert_eq!(uri_to_path("file:///a%2"), None);
    }

    /// Owner audit: `file://localhost/a/b.rs` read as the relative path
    /// `localhost/a/b.rs`. The authority is local when empty or
    /// `localhost`; another host is not a local file.
    #[test]
    fn a_uri_authority_is_not_part_of_the_path() {
        assert_eq!(
            uri_to_path("file://localhost/a/b.rs"),
            Some(PathBuf::from("/a/b.rs"))
        );
        assert_eq!(
            uri_to_path("file://LOCALHOST/a%20b"),
            Some(PathBuf::from("/a b"))
        );
        assert_eq!(
            uri_to_path("file:///a/b.rs"),
            Some(PathBuf::from("/a/b.rs"))
        );
        assert_eq!(uri_to_path("file://server/share/x"), None);
        assert_eq!(uri_to_path("file://localhost"), None);
    }

    #[test]
    fn the_outermost_root_below_home() {
        let base = std::env::temp_dir().join(format!("flash-root-{}", std::process::id()));
        let member = base.join("ws/crates/one/src");
        std::fs::create_dir_all(&member).unwrap();
        std::fs::write(base.join("ws/Cargo.toml"), "").unwrap();
        std::fs::write(base.join("ws/crates/one/Cargo.toml"), "").unwrap();
        let roots = vec!["Cargo.toml".to_owned()];
        assert_eq!(
            workspace_root(&member.join("lib.rs"), &roots),
            base.join("ws")
        );
        let lone = base.join("lone");
        std::fs::create_dir_all(&lone).unwrap();
        assert_eq!(
            workspace_root(&lone.join("a.rs"), &roots),
            lone,
            "no marker: the file's directory"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A file named relative to the working directory (`flash main.rs`):
    /// the root is found above the working directory too, and is never an
    /// empty path (a server cannot start in "").
    #[test]
    fn a_relative_path_is_resolved_from_the_working_directory() {
        // Tests run in the crate's directory, inside the workspace.
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .unwrap();
        let roots = vec!["Cargo.toml".to_owned()];
        assert_eq!(workspace_root(Path::new("src/lib.rs"), &roots), workspace);
        assert_eq!(workspace_root(Path::new("lib.rs"), &roots), workspace);
        let uri = file_uri(Path::new("src/lib.rs"));
        assert!(
            uri.starts_with("file:///") && uri.ends_with("/crates/flash-lsp/src/lib.rs"),
            "{uri}"
        );
    }
}

#[cfg(test)]
mod publish_tests {
    use super::*;

    fn publish(uri: &str, version: Option<i64>, message: &str) -> Value {
        let mut p = json!({ "uri": uri, "diagnostics": [{ "message": message }] });
        if let Some(v) = version {
            p["version"] = json!(v);
        }
        p
    }

    fn kept(by_uri: &HashMap<String, Value>, uri: &str) -> String {
        by_uri[uri]["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Owner's review of 10b (fourth round, P3): publishes waiting for the
    /// manager are kept per URI by highest version, so a stale publish
    /// that arrives after a fresh one in the same drain does not replace
    /// it; arrival order only breaks ties.
    #[test]
    fn the_highest_version_waiting_is_kept() {
        let mut by_uri = HashMap::new();
        queue_publish(&mut by_uri, publish("a", Some(5), "fresh"));
        queue_publish(&mut by_uri, publish("a", Some(4), "stale"));
        assert_eq!(kept(&by_uri, "a"), "fresh");
        queue_publish(&mut by_uri, publish("a", Some(6), "newer"));
        assert_eq!(kept(&by_uri, "a"), "newer");
        queue_publish(&mut by_uri, publish("a", Some(6), "same version, later"));
        assert_eq!(kept(&by_uri, "a"), "same version, later");
        queue_publish(&mut by_uri, publish("a", None, "unversioned"));
        assert_eq!(kept(&by_uri, "a"), "same version, later");
        queue_publish(&mut by_uri, publish("b", None, "unversioned"));
        queue_publish(&mut by_uri, publish("b", None, "unversioned, later"));
        assert_eq!(kept(&by_uri, "b"), "unversioned, later");
    }
}
