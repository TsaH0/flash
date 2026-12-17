//! A server's process: its writer and reader threads, and ending it.

use std::collections::HashMap;
use std::io::{BufReader, BufWriter};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};
use std::{io, thread};

use flash_core::lsp::ServerConfig;
use serde_json::{Value, json};

use super::calls::{request_body, to_bytes};
use super::manager::{Server, State};
use super::{Input, Shared, lock};
use crate::framing::{MAX_MESSAGE, read_message, write_message};

/// Messages queued for one server's writer, at most (by default).
pub(super) const OUTBOUND: usize = 1024;

/// A server's process and threads.
pub(super) struct Proc {
    pub(super) child: Child,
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

/// Whether a stopping server has answered `shutdown` (the protocol sends
/// `exit` only after the answer). Set by the reader thread, which also sets
/// it when the server's output ends.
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
    pub(super) fn try_send(&self, body: Vec<u8>) -> bool {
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

/// Sends `shutdown`, then `exit` once the server has answered, and kills
/// it if it is still running after `kill_after` (the wait for the answer
/// included).
pub(super) fn stop(server: Server, kill_after: Duration) {
    if let State::Starting { process, .. } | State::Running { process, .. } = server.state {
        stop_process(process, server.next_id, kill_after);
    }
}

/// [`stop`] for a process alone (`id`: the `shutdown` request's).
pub(super) fn stop_process(process: Proc, id: i64, kill_after: Duration) {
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

/// Queues `body` for the server's writer; `false` if it is full or gone.
pub(super) fn send_body(server: &mut Server, body: Vec<u8>) -> bool {
    match &server.state {
        State::Starting { process, .. } | State::Running { process, .. } => process.try_send(body),
        _ => false,
    }
}

/// Whether the server's writer can take another body now ([`Proc::has_room`]).
/// Checked before building a whole text, which would otherwise be built
/// and dropped on every retry while the server is not reading.
pub(super) fn has_room(server: &Server) -> bool {
    match &server.state {
        State::Starting { process, .. } | State::Running { process, .. } => process.has_room(),
        _ => false,
    }
}

pub(super) fn send_notification(server: &mut Server, method: &str, params: Value) -> bool {
    send_body(
        server,
        to_bytes(&json!({ "jsonrpc": "2.0", "method": method, "params": params })),
    )
}

/// Starts `config`'s process in `root` with a writer and a reader thread.
pub(super) fn spawn_process(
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
                    // manager takes them under.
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

/// Queues a `publishDiagnostics`'s params for the manager, keeping per URI
/// the publish with the highest version (wire versions only grow, across
/// reopens too). A later arrival wins only a tie, so a stale publish
/// arriving after a fresh one before the manager drains them cannot replace
/// it. An unversioned publish ranks below any versioned one.
pub(super) fn queue_publish(by_uri: &mut HashMap<String, Value>, params: Value) {
    let uri = params["uri"].as_str().unwrap_or_default().to_owned();
    let version = |p: &Value| p["version"].as_i64();
    match by_uri.get(&uri) {
        Some(old) if version(old) > version(&params) => {}
        _ => {
            by_uri.insert(uri, params);
        }
    }
}
