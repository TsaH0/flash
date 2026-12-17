//! Documents on their servers: attaching, closing and keeping the text in step.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Instant;

use flash_core::lsp::{ServerConfig, Sync};
use flash_core::{DocumentId, Revision};
use serde_json::{Value, json};

use super::answers::{FRAME_BUDGET, frames};
use super::calls::{initialize_params, request_body};
use super::manager::{Attach, Doc, HISTORY, Manager, Server, State, SyncKind, Synced, version};
use super::paths::{file_uri, server_key, uri_to_path, workspace_root};
use super::process::{has_room, send_notification, spawn_process, stop};
use super::{LspEvent, QueuedSync};
use crate::sync::{content_changes, full_change};

impl Manager {
    pub(super) fn attach(&mut self, doc: DocumentId, config: ServerConfig, new: Attach) {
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
        // Moving on the same server (a save-as): closed and opened again on
        // it, not detached, which would stop a server with no other
        // document and start another.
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
                // Links resolved, so a server that reports the real path is
                // understood; on the LSP thread.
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
    pub(super) fn give_up(&mut self, key: &(String, PathBuf), why: String) {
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

    pub(super) fn detach(&mut self, doc: DocumentId) {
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
    pub(super) fn start(&mut self, key: &(String, PathBuf)) {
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
    pub(super) fn catch_up(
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
                let (trigger_characters, resolve_provider) = match &server.state {
                    State::Running {
                        trigger_characters,
                        resolve_provider,
                        ..
                    } => (trigger_characters.clone(), *resolve_provider),
                    _ => (Vec::new(), false),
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
    pub(super) fn sync(&mut self, doc: DocumentId, s: QueuedSync) {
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
}
