//! The language servers: one manager thread, and per server process a
//! writer and a reader thread.
//!
//! The main thread only queues requests ([`Lsp::handle`]: a bounded
//! queue, never blocking for a sync or a call) and takes results. The
//! manager owns every server's state: it resolves workspace roots,
//! starts processes, converts positions (UTF-16 per line, from the
//! snapshots it keeps), and matches replies. Diagnostics go through a
//! latest-wins slot per document, so a server flooding them fills no
//! queue: the main loop is woken once and takes the newest batch.

mod answers;
mod calls;
mod documents;
mod lifecycle;
mod manager;
mod paths;
mod process;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;
use std::{io, thread};

use answers::FloorBoundary;
use flash_core::lsp::{Diagnostics, Reply, Sync};
use flash_core::{DocumentId, Request, Revision, Text};
use manager::Manager;
use process::OUTBOUND;
use serde_json::Value;

pub use paths::{file_uri, uri_to_path, workspace_root};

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
    /// channel alone never tells it).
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

impl FloorBoundary for String {
    fn floor_char_boundary_compat(&self, at: usize) -> usize {
        let mut at = at.min(self.len());
        while !self.is_char_boundary(at) {
            at -= 1;
        }
        at
    }
}

#[cfg(test)]
mod tests;
