//! Calls to a server and its answers to them.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Instant;

use flash_core::lsp::{Call, CallKind, Location, LocationEnd, Reply, ReplyBody, Symbol};
use flash_core::{DocumentId, Text};
use serde_json::{Value, json};

use super::LspEvent;
use super::answers::{
    Snapshot, completion_item, completion_items, flatten_symbols, hover_text, uint,
};
use super::manager::{Manager, Pending, Server, State, Synced, sync_capability};
use super::paths::{file_uri, uri_to_path};
use super::process::{send_body, send_notification, stop_process};
use crate::encoding::{Encoding, from_position, to_position};

impl Manager {
    /// Sends `call` if the server has its revision, cancelling the calls
    /// it replaces (the editor waits for one at a time).
    pub(super) fn call(&mut self, call: Call) {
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
        if !call.kind.is_resolve() {
            if d.revision != call.revision {
                return self.fail(&call, session, "stale request");
            }
            if d.synced != Synced::At(call.revision) {
                return self.fail(&call, session, "the language server is catching up");
            }
        }
        // Nothing for this server's documents overtakes a didClose it owes,
        // calls included.
        if !self.servers.get_mut(&key).is_some_and(Server::send_closes) {
            self.retry_soon();
            return self.fail(&call, session, "the language server is catching up");
        }
        let (line, character) = to_position(&d.text, call.offset, encoding, d.lone_cr());
        let position = json!({
            "textDocument": { "uri": d.uri },
            "position": { "line": line, "character": character },
        });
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
            // A plugin's own request: its document and, if asked, the
            // call's position filled in.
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
        };
        // The calls this one replaces: cancelled on their servers, never
        // answered. A plugin's call replaces none, and none replaces it;
        // nor a completion item's resolve: an accepted item's auto-import
        // waits on its answer, and the editor drops answers it no longer
        // wants.
        let keeps_others = call.kind.is_plugin() || call.kind.is_resolve();
        for s in self.servers.values_mut().filter(|_| !keeps_others) {
            let replaced: Vec<i64> = s
                .pending
                .iter()
                .filter(|(_, p)| {
                    matches!(
                        p,
                        Pending::Call { call: prev, .. }
                            if !prev.kind.is_plugin() && !prev.kind.is_resolve()
                    )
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

    pub(super) fn debug_text(
        &mut self,
        doc: DocumentId,
        flag: &str,
        reply: Sender<Option<String>>,
    ) {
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

    pub(super) fn server_of_session(&self, session: u64) -> Option<(String, PathBuf)> {
        self.servers
            .iter()
            .find(|(_, s)| s.session == session)
            .map(|(k, _)| k.clone())
    }

    /// A message from session `session`'s server.
    pub(super) fn message(&mut self, session: u64, m: Value) {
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
                    Some(e) => ReplyBody::Failed(
                        e["message"]
                            .as_str()
                            .unwrap_or("the server failed")
                            .to_owned(),
                    ),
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
        server.state = State::Running {
            process,
            encoding,
            sync,
            open_close,
            trigger_characters,
            resolve_provider,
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
}

pub(super) fn to_bytes(v: &Value) -> Vec<u8> {
    sonic_rs::to_vec(v).unwrap_or_default()
}

pub(super) fn request_body(id: i64, method: &str, params: Value) -> Vec<u8> {
    to_bytes(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
}

pub(super) fn initialize_params(root: &Path) -> Value {
    let uri = file_uri(root);
    let name = root
        .file_name()
        .map_or_else(|| "root".to_owned(), |n| n.to_string_lossy().into_owned());
    json!({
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
    })
}
