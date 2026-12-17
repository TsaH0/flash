//! Servers that end: exits, crashes and restarts, and shutting down.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Instant;

use flash_core::DocumentId;
use flash_core::lsp::{Call, Diagnostic, Diagnostics, MAX_DIAGNOSTICS};
use serde_json::Value;

use super::answers::diagnostic;
use super::manager::{Manager, Pending, Server, State, Synced};
use super::paths::uri_to_path;
use super::process::stop;
use super::{LspEvent, lock};

impl Manager {
    /// Session `session`'s process ended (its reader saw the end of its
    /// output). Ignored if that session already ended (a start that
    /// timed out, a refused `initialize`).
    pub(super) fn exited(&mut self, session: u64) {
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
    pub(super) fn crashed(&mut self, key: &(String, PathBuf), why: &str) {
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
    pub(super) fn raw_diagnostics(&mut self) {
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
                // Versioned only (unversioned is a later choice); converted
                // against the text of that version. A version from before
                // this attachment (a late publish across a reopen of the
                // same URI) is not this one's.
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
                // A batch for an older revision of the same attachment (a
                // late publish converted in a later drain) does not replace
                // a newer one still waiting.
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
    pub(super) fn shutdown(&mut self) {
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
