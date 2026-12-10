//! The session server: one editor, many clients.
//!
//! [`SessionServer`] owns the [`Editor`] and a [`Backend`] — the
//! frontend's part of a session: its plugin hosts, its off-thread
//! workers and the requests they serve — and runs one loop that takes,
//! in arrival order, the clients' input, the workers' events and calls
//! made through a [`ServerHandle`]. Each client's input is handled as
//! that client's ([`Editor::switch_client`]), so focus, prompts, pickers
//! and pending keys are its own.
//!
//! A listener thread accepts connections; each connection's own thread
//! reads its hello, refuses a wrong protocol version or a bad token
//! before the loop hears of it, then forwards the client's messages to
//! the loop. Each attached client has a writer thread, so a slow client
//! never stalls the loop.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use flash_core::document::Timestamp;
use flash_core::editor::{ClientId, Editor, Event};

use crate::auth::{SessionPaths, Token};
use crate::frame::{self, FrameBuilder, ThemeTable};
use crate::protocol::{
    self, ClientMsg, Hello, KIND_CONTROL, KIND_FRAME, PROTOCOL_VERSION, ServerMsg, Welcome,
};

/// How long a connection has to send its hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a write to a client may block before it counts as gone.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long one loop turn drains messages before it serves and draws.
const DRAIN_BUDGET: Duration = Duration::from_millis(8);

/// The frontend's part of a session: plugin hosts, workers, requests.
pub trait Backend: Sized + 'static {
    /// A worker's event, sent through a [`Waker`].
    type Msg: Send + 'static;

    /// Called once when the loop starts, with the waker workers send
    /// their events through.
    fn start(&mut self, _editor: &mut Editor, _waker: Waker<Self>) {}

    /// The client a worker event is for (a picker's matches: the client
    /// whose picker it is); `None` handles it as the last acting
    /// client's.
    fn route(&self, _editor: &Editor, _msg: &Self::Msg) -> Option<ClientId> {
        None
    }

    /// Handles a worker event. Returns whether anything may have changed
    /// on screen.
    fn handle(&mut self, editor: &mut Editor, msg: Self::Msg) -> bool;

    /// Called after each batch of messages: pumps plugins and serves the
    /// editor's requests. Returns whether anything may have changed.
    fn serve(&mut self, editor: &mut Editor) -> bool;

    /// When the backend next needs [`serve`](Self::serve) without a
    /// message (a plugin timer).
    fn deadline(&self) -> Option<Instant> {
        None
    }

    /// The session ends.
    fn stop(&mut self, _editor: &mut Editor) {}
}

/// A backend with no plugins and no workers: requests are dropped.
#[derive(Debug, Default)]
pub struct NullBackend;

impl Backend for NullBackend {
    type Msg = ();

    fn handle(&mut self, _: &mut Editor, (): ()) -> bool {
        false
    }

    fn serve(&mut self, editor: &mut Editor) -> bool {
        !editor.take_requests().is_empty()
    }
}

type Call<B> = Box<dyn FnOnce(&mut Editor, &mut B) + Send>;

/// What the loop takes.
enum Inbound<B: Backend> {
    /// A connection whose hello was accepted.
    Attach {
        hello: Hello,
        stream: UnixStream,
        reply: Sender<Option<ClientId>>,
    },
    Client(ClientId, ClientMsg),
    /// A client's connection closed without a detach.
    Gone(ClientId),
    Worker(B::Msg),
    Call(Call<B>),
    Stop,
}

/// Sends worker events to a session's loop.
pub struct Waker<B: Backend> {
    tx: Sender<Inbound<B>>,
}

impl<B: Backend> Clone for Waker<B> {
    fn clone(&self) -> Self {
        Waker {
            tx: self.tx.clone(),
        }
    }
}

impl<B: Backend> Waker<B> {
    /// Sends `msg`; `false` once the session ended.
    pub fn send(&self, msg: B::Msg) -> bool {
        self.tx.send(Inbound::Worker(msg)).is_ok()
    }
}

/// Reaches a running session's loop from another thread.
pub struct ServerHandle<B: Backend> {
    tx: Sender<Inbound<B>>,
}

impl<B: Backend> Clone for ServerHandle<B> {
    fn clone(&self) -> Self {
        ServerHandle {
            tx: self.tx.clone(),
        }
    }
}

impl<B: Backend> ServerHandle<B> {
    /// Runs `f` on the loop, between messages, and returns its result;
    /// `None` once the session ended.
    pub fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Editor, &mut B) -> T + Send + 'static,
    ) -> Option<T> {
        let (tx, rx) = mpsc::channel();
        let call: Call<B> = Box::new(move |ed, b| {
            let _ = tx.send(f(ed, b));
        });
        self.tx.send(Inbound::Call(call)).ok()?;
        rx.recv().ok()
    }

    /// Ends the session: clients are told and the loop returns.
    pub fn stop(&self) {
        let _ = self.tx.send(Inbound::Stop);
    }
}

/// An attached client.
struct Peer {
    id: ClientId,
    out: Sender<(u8, Vec<u8>)>,
    writer: Option<JoinHandle<()>>,
    /// Pings answered after this turn's frames.
    pongs: Vec<u64>,
    /// Composes the client's screen, and what it was last sent.
    renderer: flash_term::Renderer,
    frames: FrameBuilder,
}

impl Peer {
    fn send(&self, msg: &ServerMsg) -> bool {
        serde_json::to_vec(msg).is_ok_and(|json| self.out.send((KIND_CONTROL, json)).is_ok())
    }
}

/// The listener thread and the files it serves; removed on drop.
struct Listening {
    paths: SessionPaths,
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        // Wakes the accept so the thread sees the flag.
        let _ = UnixStream::connect(&self.paths.socket);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.paths.remove();
    }
}

/// A session: an editor, its backend, the attached clients.
pub struct SessionServer<B: Backend> {
    editor: Editor,
    backend: B,
    tx: Sender<Inbound<B>>,
    rx: Receiver<Inbound<B>>,
    peers: Vec<Peer>,
    listening: Listening,
    epoch: Instant,
    stopping: bool,
}

impl<B: Backend> SessionServer<B> {
    /// Listens as session `paths.name`: makes its directory, a fresh
    /// token file and the socket. A socket left by a session that ended
    /// is replaced; one a live session answers on is an error.
    pub fn bind(paths: SessionPaths, editor: Editor, backend: B) -> io::Result<SessionServer<B>> {
        paths.create_dir()?;
        if paths.socket.exists() {
            if UnixStream::connect(&paths.socket).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("session {:?} is already running", paths.name),
                ));
            }
            std::fs::remove_file(&paths.socket)?;
        }
        let listener = UnixListener::bind(&paths.socket)?;
        std::fs::set_permissions(&paths.socket, std::fs::Permissions::from_mode(0o600))?;
        let token = Token::generate()?;
        if let Err(e) = token.write_to(&paths.token) {
            let _ = std::fs::remove_file(&paths.socket);
            return Err(e);
        }
        let (tx, rx) = mpsc::channel();
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread = {
            let (tx, shutdown, name) = (tx.clone(), shutdown.clone(), paths.name.clone());
            std::thread::Builder::new()
                .name("flash-session-listen".into())
                .spawn(move || listen(listener, tx, token, name, shutdown))?
        };
        Ok(SessionServer {
            editor,
            backend,
            tx,
            rx,
            peers: Vec::new(),
            listening: Listening {
                paths,
                shutdown,
                thread: Some(thread),
            },
            epoch: Instant::now(),
            stopping: false,
        })
    }

    /// The session's files.
    pub fn paths(&self) -> &SessionPaths {
        &self.listening.paths
    }

    /// A handle for other threads.
    pub fn handle(&self) -> ServerHandle<B> {
        ServerHandle {
            tx: self.tx.clone(),
        }
    }

    /// The waker workers send events through.
    pub fn waker(&self) -> Waker<B> {
        Waker {
            tx: self.tx.clone(),
        }
    }

    /// The editor, before [`run`](Self::run).
    pub fn editor_mut(&mut self) -> &mut Editor {
        &mut self.editor
    }

    /// The backend, before [`run`](Self::run).
    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// Serves until the editor quits or [`ServerHandle::stop`]; then
    /// tells the clients, removes the socket and the token, and returns
    /// the editor (documents and all).
    pub fn run(mut self) -> io::Result<Editor> {
        let waker = self.waker();
        self.backend.start(&mut self.editor, waker);
        while !self.stopping && !self.editor.should_quit() {
            self.turn();
        }
        let reason = if self.editor.should_quit() {
            "the session quit"
        } else {
            "the session stopped"
        };
        for mut peer in std::mem::take(&mut self.peers) {
            peer.send(&ServerMsg::Closed {
                reason: reason.to_owned(),
            });
            drop(peer.out);
            if let Some(w) = peer.writer.take() {
                let _ = w.join();
            }
        }
        self.backend.stop(&mut self.editor);
        let SessionServer {
            editor, listening, ..
        } = self;
        drop(listening);
        Ok(editor)
    }

    /// The session's clock, as the editor's time.
    fn now(&self) -> Timestamp {
        Timestamp::from_nanos(u64::try_from(self.epoch.elapsed().as_nanos()).unwrap_or(u64::MAX))
    }

    /// One turn: waits for a message or a deadline, drains what came,
    /// fires what is due, serves, draws.
    fn turn(&mut self) {
        let deadline = self
            .editor
            .deadline()
            .map(|t| self.epoch + Duration::from_nanos(t.as_nanos()));
        let until = match (deadline, self.backend.deadline()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let first = match until {
            Some(t) => match self
                .rx
                .recv_timeout(t.saturating_duration_since(Instant::now()))
            {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => {
                    self.stopping = true;
                    return;
                }
            },
            None => match self.rx.recv() {
                Ok(m) => Some(m),
                Err(_) => {
                    self.stopping = true;
                    return;
                }
            },
        };
        let start = Instant::now();
        let mut changed = false;
        if let Some(m) = first {
            changed |= self.dispatch(m);
            while start.elapsed() < DRAIN_BUDGET && !self.stopping {
                match self.rx.try_recv() {
                    Ok(m) => changed |= self.dispatch(m),
                    Err(_) => break,
                }
            }
        }
        if self.editor.deadline().is_some_and(|t| t <= self.now()) {
            let now = self.now();
            changed |= self.editor.tick_at(now).needs_redraw();
        }
        changed |= self.backend.serve(&mut self.editor);
        if changed {
            self.paint();
        }
        self.answer_pings();
    }

    /// Handles one message; whether anything may have changed.
    fn dispatch(&mut self, msg: Inbound<B>) -> bool {
        match msg {
            Inbound::Attach {
                hello,
                stream,
                reply,
            } => {
                if self.stopping {
                    let _ = reply.send(None);
                    return false;
                }
                self.attach(hello, stream, reply)
            }
            Inbound::Client(id, msg) => self.client_msg(id, msg),
            Inbound::Gone(id) => self.detach(id, None),
            Inbound::Worker(msg) => {
                if let Some(c) = self.backend.route(&self.editor, &msg) {
                    let _ = self.editor.switch_client(c);
                }
                self.backend.handle(&mut self.editor, msg)
            }
            Inbound::Call(f) => {
                f(&mut self.editor, &mut self.backend);
                true
            }
            Inbound::Stop => {
                self.stopping = true;
                false
            }
        }
    }

    fn attach(
        &mut self,
        hello: Hello,
        stream: UnixStream,
        reply: Sender<Option<ClientId>>,
    ) -> bool {
        let (cols, rows) = (hello.cols.max(1), hello.rows.max(2));
        let id = self.editor.attach_client(hello.mode, cols, rows);
        let (out, outbox) = mpsc::channel::<(u8, Vec<u8>)>();
        let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
        let writer = std::thread::Builder::new()
            .name(format!("flash-session-write-{}", id.0))
            .spawn(move || write_out(stream, outbox))
            .ok();
        let peer = Peer {
            id,
            out,
            writer,
            pongs: Vec::new(),
            renderer: flash_term::Renderer::new(),
            frames: FrameBuilder::new(),
        };
        peer.send(&ServerMsg::Welcome(Welcome {
            protocol_version: PROTOCOL_VERSION,
            client_id: id.0,
            session: self.listening.paths.name.clone(),
        }));
        self.peers.push(peer);
        let _ = reply.send(Some(id));
        true
    }

    fn client_msg(&mut self, id: ClientId, msg: ClientMsg) -> bool {
        if !self.peers.iter().any(|p| p.id == id) {
            return false;
        }
        match msg {
            ClientMsg::Input { event } => {
                if matches!(event, Event::Resize { .. }) {
                    return false;
                }
                self.handle_as(id, &event)
            }
            ClientMsg::Resize { cols, rows } => {
                let event = Event::Resize {
                    width: cols.max(1),
                    height: rows.max(2),
                };
                self.handle_as(id, &event)
            }
            ClientMsg::Ping { seq } => {
                if let Some(p) = self.peers.iter_mut().find(|p| p.id == id) {
                    p.pongs.push(seq);
                }
                false
            }
            ClientMsg::Detach => self.detach(id, Some("detached")),
        }
    }

    /// Handles `event` as client `id`'s.
    fn handle_as(&mut self, id: ClientId, event: &Event) -> bool {
        if self.editor.switch_client(id).is_err() {
            return false;
        }
        let now = self.now();
        let _ = self.editor.handle_at(event, now);
        true
    }

    fn detach(&mut self, id: ClientId, reason: Option<&str>) -> bool {
        let Some(at) = self.peers.iter().position(|p| p.id == id) else {
            return false;
        };
        let mut peer = self.peers.swap_remove(at);
        if let Some(reason) = reason {
            peer.send(&ServerMsg::Closed {
                reason: reason.to_owned(),
            });
        }
        drop(peer.out);
        // The writer ends once it wrote what was queued.
        drop(peer.writer.take());
        let _ = self.editor.detach_client(id);
        true
    }

    /// Sends each client what changed on its screen: its frame composed
    /// as that client, diffed with the last one it was sent.
    fn paint(&mut self) {
        if self.peers.is_empty() {
            return;
        }
        let theme = ThemeTable::of(&self.editor);
        for peer in &mut self.peers {
            let (renderer, frames) = (&mut peer.renderer, &mut peer.frames);
            let diff = self.editor.with_client(peer.id, |ed| {
                let cursor = renderer.compose_grid(ed, 0, false)?.1;
                let grid = renderer.composed();
                let placed = frame::place(ed, (grid.width(), grid.height()), renderer.overlays());
                frames.diff(grid, &placed, &theme, cursor)
            });
            if let Ok(Some(diff)) = diff {
                let _ = peer.out.send((KIND_FRAME, frame::encode(&diff)));
            }
        }
    }

    fn answer_pings(&mut self) {
        for peer in &mut self.peers {
            for seq in std::mem::take(&mut peer.pongs) {
                peer.send(&ServerMsg::Pong { seq });
            }
        }
    }
}

/// The listener thread: a handshake thread per connection.
fn listen<B: Backend>(
    listener: UnixListener,
    tx: Sender<Inbound<B>>,
    token: Token,
    name: String,
    shutdown: Arc<AtomicBool>,
) {
    for stream in listener.incoming() {
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let Ok(stream) = stream else {
            continue;
        };
        let (tx, token, name) = (tx.clone(), token.clone(), name.clone());
        let _ = std::thread::Builder::new()
            .name("flash-session-read".into())
            .spawn(move || serve_connection(stream, tx, &token, &name));
    }
}

/// A connection's thread: the hello, then the client's messages.
fn serve_connection<B: Backend>(
    mut stream: UnixStream,
    tx: Sender<Inbound<B>>,
    token: &Token,
    name: &str,
) {
    let _ = stream.set_read_timeout(Some(HELLO_TIMEOUT));
    let refuse = |stream: &mut UnixStream, reason: String| {
        let _ = protocol::write_control(stream, &ServerMsg::Refused { reason });
        let _ = stream.shutdown(std::net::Shutdown::Both);
    };
    let hello = match protocol::read_message(&mut stream) {
        Ok(Some((KIND_CONTROL, payload))) => protocol::check_hello(&payload, token),
        Ok(Some((kind, _))) => Err(format!("expected a hello, got a message of kind {kind}")),
        Ok(None) | Err(_) => return,
    };
    let hello = match hello {
        Ok(h) => h,
        Err(reason) => return refuse(&mut stream, reason),
    };
    let _ = stream.set_read_timeout(None);
    let Ok(write) = stream.try_clone() else {
        return;
    };
    let (reply, answer) = mpsc::channel();
    if tx
        .send(Inbound::Attach {
            hello,
            stream: write,
            reply,
        })
        .is_err()
    {
        return refuse(&mut stream, format!("session {name:?} is ending"));
    }
    let Ok(Some(id)) = answer.recv() else {
        return refuse(&mut stream, format!("session {name:?} is ending"));
    };
    loop {
        let msg = match protocol::read_message(&mut stream) {
            Ok(Some((kind, payload))) => protocol::decode_control::<ClientMsg>(kind, &payload),
            Ok(None) => break,
            Err(e) => Err(e),
        };
        let Ok(msg) = msg else {
            break;
        };
        let detach = msg == ClientMsg::Detach;
        if tx.send(Inbound::Client(id, msg)).is_err() || detach {
            return;
        }
    }
    let _ = tx.send(Inbound::Gone(id));
}

/// A client's writer thread: writes until its queue closes, then shuts
/// the connection.
fn write_out(mut stream: UnixStream, outbox: Receiver<(u8, Vec<u8>)>) {
    for (kind, payload) in outbox {
        if protocol::write_message(&mut stream, kind, &payload).is_err() {
            break;
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}
