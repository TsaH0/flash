//! The manager's state and its loop: the inbox, timers, and what it tells the
//! editor.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use flash_core::lsp::{Call, Reply, ReplyBody, ServerConfig};
use flash_core::{DocumentId, Request, Revision, Text};
use serde_json::{Value, json};

use super::process::{Proc, send_body, send_notification};
use super::{Deliver, Inbox, Input, LspEvent, Options, Shared, lock};
use crate::encoding::Encoding;

/// How soon a document that did not fit its server's writer is tried
/// again.
const RETRY: Duration = Duration::from_millis(5);

/// Text snapshots kept per document, to convert late positions.
pub(super) const HISTORY: usize = 8;

pub(super) enum State {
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
    },
    /// Crashed; restarts at `at`.
    Waiting { at: Instant },
    /// Crashed too often, could not start, or refused `initialize`.
    Failed,
}

/// How the server wants text changes (`textDocumentSync.change`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SyncKind {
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
pub(super) fn sync_capability(v: &Value) -> (SyncKind, bool) {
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
pub(super) enum Pending {
    Call { call: Call, deadline: Instant },
    Debug(Sender<Option<String>>),
}

/// A server for one workspace root.
pub(super) struct Server {
    pub(super) config: ServerConfig,
    pub(super) root: PathBuf,
    pub(super) session: u64,
    pub(super) state: State,
    pub(super) docs: HashSet<DocumentId>,
    pub(super) next_id: i64,
    pub(super) pending: HashMap<i64, Pending>,
    pub(super) crashes: VecDeque<Instant>,
    pub(super) backoff: Duration,
    /// Why it gave up for good, if it did: a document attached to it later
    /// is told so.
    pub(super) gave_up: Option<String>,
    /// URIs this session has open whose `didClose` did not fit the writer
    /// yet, oldest first. Nothing else is sent for the server's documents
    /// (opens, changes, calls) until they are, so a close comes before any
    /// later traffic for them. Cancellations and answers to the server's
    /// own requests are not document traffic and are not held.
    pub(super) closing: VecDeque<String>,
    /// Answers to the server's own requests that did not fit the writer,
    /// oldest first: kept and sent on retry, never dropped (a server may
    /// wait on one).
    pub(super) answers: VecDeque<Vec<u8>>,
}

impl Server {
    /// Owes `body` (an answer to the server) and sends what is owed;
    /// `false` if some does not fit yet.
    pub(super) fn answer(&mut self, body: Vec<u8>) -> bool {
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
    pub(super) fn close_uri(&mut self, uri: String) -> bool {
        self.closing.push_back(uri);
        self.send_closes()
    }

    /// Sends the `didClose`s owed, oldest first; `false` if one does not
    /// fit.
    pub(super) fn send_closes(&mut self) -> bool {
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
pub(super) enum Synced {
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
pub(super) struct Attach {
    pub(super) path: PathBuf,
    pub(super) language: String,
    pub(super) text: Text,
    pub(super) lone_crs: usize,
    pub(super) revision: Revision,
    pub(super) attachment: u64,
}

/// One attached document, as the manager knows it.
pub(super) struct Doc {
    pub(super) server: (String, PathBuf),
    pub(super) uri: String,
    /// `uri`'s path: what a server's URI is compared with, decoded, since
    /// servers spell URIs differently (`c++` for `c%2B%2B`).
    pub(super) path: PathBuf,
    /// `path` with its links resolved, if it exists: a server may report
    /// that path instead (`/private/var` for `/var`).
    pub(super) canonical: Option<PathBuf>,
    pub(super) language: String,
    /// The editor's number for this attachment ([`Diagnostics::attachment`]).
    pub(super) attachment: u64,
    /// The `version` sent for revision `r` is `r + wire_offset`, and the
    /// first is at least `first_wire`: above every version the manager sent
    /// before this attachment, so a reopen of the same URI on the same
    /// server never repeats one, and a late publish from before it is told
    /// apart.
    pub(super) wire_offset: i64,
    pub(super) first_wire: i64,
    /// The editor's newest text and revision (whatever the server has),
    /// and a few before (for late positions).
    pub(super) revision: Revision,
    pub(super) text: Text,
    /// Each with whether it has a lone CR.
    pub(super) history: VecDeque<(Revision, Text, bool)>,
    /// The lone CRs in `text`, as the document counted them (each attach
    /// and sync carries the count). A lone CR ends a line for the protocol,
    /// so positions in a text with one are counted from its start.
    pub(super) lone_crs: usize,
    pub(super) synced: Synced,
}

impl Doc {
    /// Whether `path` (from a server) names this document: as written, or
    /// once both have their links resolved (`resolved` caches `path`'s, so
    /// a lookup over many documents resolves it at most once).
    pub(super) fn is_at(
        &self,
        path: &Path,
        resolved: &std::cell::OnceCell<Option<PathBuf>>,
    ) -> bool {
        self.path == path
            || self.canonical.as_ref().is_some_and(|mine| {
                resolved
                    .get_or_init(|| std::fs::canonicalize(path).ok())
                    .as_ref()
                    == Some(mine)
            })
    }

    /// The wire version of `revision`.
    pub(super) fn wire(&self, revision: Revision) -> i64 {
        version(revision).saturating_add(self.wire_offset)
    }

    /// The revision of wire version `v`, if `v` is one of this attachment's.
    pub(super) fn revision_of(&self, v: i64) -> Option<Revision> {
        if v < self.first_wire {
            return None;
        }
        u64::try_from(v - self.wire_offset)
            .ok()
            .map(Revision::from_raw)
    }

    /// Whether `text` has a lone CR.
    pub(super) fn lone_cr(&self) -> bool {
        self.lone_crs > 0
    }

    /// The text at `revision`, and whether it has a lone CR.
    pub(super) fn text_at(&self, revision: Revision) -> Option<(&Text, bool)> {
        if revision == self.revision {
            return Some((&self.text, self.lone_cr()));
        }
        self.history
            .iter()
            .find(|(r, ..)| *r == revision)
            .map(|(_, t, lone_cr)| (t, *lone_cr))
    }
}

pub(super) struct Manager {
    pub(super) rx: Receiver<Input>,
    pub(super) tx: SyncSender<Input>,
    pub(super) deliver: Deliver,
    pub(super) options: Options,
    pub(super) shared: Arc<Shared>,
    pub(super) servers: HashMap<(String, PathBuf), Server>,
    pub(super) docs: HashMap<DocumentId, Doc>,
    pub(super) next_session: u64,
    /// When documents that did not fit a writer are tried again.
    pub(super) retry_at: Option<Instant>,
    /// Servers being stopped (their last document closed), off this
    /// thread so they hold up no other server.
    pub(super) stopping: Vec<thread::JoinHandle<()>>,
    /// `deliver` refused an event: stop.
    pub(super) refused: bool,
    /// Above every wire version sent so far ([`Doc::wire`]).
    pub(super) wire_next: i64,
}

impl Manager {
    pub(super) fn run(&mut self) {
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
    pub(super) fn emit(&mut self, event: LspEvent) {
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

    pub(super) fn retry_soon(&mut self) {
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

    pub(super) fn fail(&mut self, call: &Call, session: u64, why: &str) {
        self.reply(call, session, ReplyBody::Failed(why.to_owned()));
    }
}

pub(super) fn version(revision: Revision) -> i64 {
    i64::try_from(revision.get()).unwrap_or(i64::MAX)
}
