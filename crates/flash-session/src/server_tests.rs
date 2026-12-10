//! The session server over real sockets: the handshake's refusals,
//! clients attaching and detaching while others type, and following and
//! independent clients' layouts.

use std::os::unix::fs::MetadataExt;
use std::sync::mpsc;
use std::thread::JoinHandle;

use flash_core::editor::{ClientId, ClientMode, Editor, Event, ViewId, parse_sequence};
use flash_core::text::Text;

use crate::client::{ConnectError, SessionClient};
use crate::protocol::{ClientKind, Hello, PROTOCOL_VERSION};
use crate::{NullBackend, ServerHandle, SessionPaths, SessionServer, Token};

struct Session {
    _dir: tempfile::TempDir,
    paths: SessionPaths,
    handle: ServerHandle<NullBackend>,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    /// A session over one document `text`, shown in one view.
    fn start(text: &str) -> Session {
        let dir = tempfile::tempdir().unwrap();
        let paths = SessionPaths::in_dir(&dir.path().join("sessions"), "test").unwrap();
        let (tx, rx) = mpsc::channel();
        let (p, text) = (paths.clone(), text.to_owned());
        // The editor is made on the loop's thread, as a frontend does.
        let thread = std::thread::spawn(move || {
            let mut editor = Editor::new(80, 24);
            let doc = editor.open(Text::from(text.as_str()), None);
            editor.open_view(doc).unwrap();
            let server = SessionServer::bind(p, editor, NullBackend).unwrap();
            tx.send(server.handle()).unwrap();
            server.run().unwrap();
        });
        let handle = rx.recv().unwrap();
        Session {
            _dir: dir,
            paths,
            handle,
            thread: Some(thread),
        }
    }

    fn connect(&self, mode: ClientMode) -> SessionClient {
        SessionClient::connect(&self.paths, ClientKind::Headless, (80, 24), mode).unwrap()
    }

    fn text(&self) -> String {
        self.handle
            .call(|ed, _| ed.documents().next().unwrap().1.text().to_string())
            .unwrap()
    }

    /// Stops the session; returns its directory (kept until dropped).
    fn stop(mut self) -> tempfile::TempDir {
        self.handle.stop();
        if let Some(t) = self.thread.take() {
            t.join().unwrap();
        }
        self._dir
    }
}

fn hello(token: String, version: u32) -> Hello {
    Hello {
        protocol_version: version,
        token,
        client_kind: ClientKind::Headless,
        cols: 80,
        rows: 24,
        mode: ClientMode::Following,
    }
}

fn press(client: &mut SessionClient, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        client.input(Event::Key(k)).unwrap();
    }
}

fn clients(s: &Session) -> usize {
    s.handle.call(|ed, _| ed.client_ids().len()).unwrap()
}

#[test]
fn a_bad_token_is_refused_before_the_session_is_touched() {
    let s = Session::start("abc\n");
    let wrong = Token::generate().unwrap().to_hex();
    match SessionClient::connect_with(&s.paths.socket, &hello(wrong, PROTOCOL_VERSION)) {
        Err(ConnectError::Refused(reason)) => {
            assert!(reason.contains("bad session token"), "{reason}");
        }
        Err(e) => panic!("expected a refusal, got {e}"),
        Ok(_) => panic!("a bad token was accepted"),
    }
    assert_eq!(clients(&s), 1, "no client was attached");
    // The socket and token are the user's alone.
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().mode() & 0o777;
    assert_eq!(mode(&s.paths.socket), 0o600);
    assert_eq!(mode(&s.paths.token), 0o600);
    let paths = s.paths.clone();
    let _dir = s.stop();
    assert!(!paths.socket.exists() && !paths.token.exists());
}

#[test]
fn another_protocol_version_is_refused_with_both_versions() {
    let s = Session::start("abc\n");
    let token = Token::read_from(&s.paths.token).unwrap().to_hex();
    match SessionClient::connect_with(&s.paths.socket, &hello(token, PROTOCOL_VERSION + 1)) {
        Err(ConnectError::Refused(reason)) => {
            assert!(reason.contains("protocol version mismatch"), "{reason}");
            assert!(
                reason.contains(&(PROTOCOL_VERSION + 1).to_string()),
                "{reason}"
            );
        }
        Err(e) => panic!("expected a refusal, got {e}"),
        Ok(_) => panic!("another version was accepted"),
    }
    assert_eq!(clients(&s), 1);
    let _ = s.stop();
}

#[test]
fn a_second_session_of_a_name_in_use_is_refused_and_a_stale_socket_replaced() {
    let s = Session::start("x\n");
    let busy = SessionServer::bind(s.paths.clone(), Editor::new(10, 5), NullBackend);
    assert_eq!(
        busy.err().map(|e| e.kind()),
        Some(std::io::ErrorKind::AddrInUse)
    );
    let paths = s.paths.clone();
    let _dir = s.stop();
    // A socket file nobody answers on is a session that crashed.
    let stale = std::os::unix::net::UnixListener::bind(&paths.socket).unwrap();
    drop(stale);
    assert!(paths.socket.exists());
    let again = SessionServer::bind(paths.clone(), Editor::new(10, 5), NullBackend);
    assert!(again.is_ok());
}

#[test]
fn clients_attach_and_detach_while_others_type_and_nothing_is_lost() {
    let s = Session::start("abc\n");
    let letters = ['p', 'q', 'r', 's', 't', 'u'];
    let threads: Vec<_> = letters
        .iter()
        .map(|&c| {
            let paths = s.paths.clone();
            std::thread::spawn(move || {
                let mut client = SessionClient::connect(
                    &paths,
                    ClientKind::Headless,
                    (80, 24),
                    ClientMode::Independent,
                )
                .unwrap();
                press(&mut client, &format!("i {c} esc"));
                client.sync().unwrap();
                client.detach().unwrap();
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let text = s.text();
    for c in letters {
        assert!(text.contains(c), "{c} in {text:?}");
    }
    assert_eq!(text.len(), "abc\n".len() + letters.len());
    assert_eq!(clients(&s), 1, "every client detached");
    // Their views went with them; the session's one view stays.
    let views = s
        .handle
        .call(|ed, _| ed.documents().next().unwrap().1.views().count())
        .unwrap();
    assert_eq!(views, 1);
    // A new client finds the unsaved edits and undoes them.
    let mut c = s.connect(ClientMode::Following);
    let modified = s
        .handle
        .call(|ed, _| ed.documents().next().unwrap().1.is_modified())
        .unwrap();
    assert!(modified, "the edits are unsaved, not lost");
    for _ in 0..letters.len() {
        press(&mut c, "u");
        c.sync().unwrap();
        if s.text() == "abc\n" {
            break;
        }
    }
    assert_eq!(s.text(), "abc\n", "the undo history survived the detaches");
    c.detach().unwrap();
    let _ = s.stop();
}

#[test]
fn a_reattached_client_finds_edits_and_history_intact() {
    let s = Session::start("one\n");
    let mut a = s.connect(ClientMode::Following);
    press(&mut a, "i X esc");
    a.sync().unwrap();
    a.detach().unwrap();
    assert_eq!(s.text(), "Xone\n");
    let mut b = s.connect(ClientMode::Following);
    assert_ne!(b.id(), ClientId::HOME);
    press(&mut b, "u");
    b.sync().unwrap();
    assert_eq!(s.text(), "one\n");
    press(&mut b, "U");
    b.sync().unwrap();
    assert_eq!(s.text(), "Xone\n");
    let _ = s.stop();
}

/// Client `id`'s tiles and whether it has a prompt.
fn layout_of(s: &Session, id: ClientId) -> (Vec<ViewId>, bool) {
    s.handle
        .call(move |ed, _| {
            ed.with_client(id, |ed| {
                (
                    ed.tiles().iter().map(|(v, _)| *v).collect::<Vec<_>>(),
                    ed.prompt().is_some(),
                )
            })
            .unwrap()
        })
        .unwrap()
}

#[test]
fn following_and_independent_clients_keep_their_layouts_apart() {
    let s = Session::start("text\n");
    let mut f = s.connect(ClientMode::Following);
    let mut i = s.connect(ClientMode::Independent);
    let mut g = s.connect(ClientMode::Following);
    press(&mut i, "C-w v");
    i.sync().unwrap();
    let (f_tiles, _) = layout_of(&s, f.id());
    let (i_tiles, _) = layout_of(&s, i.id());
    assert_eq!(
        f_tiles.len(),
        1,
        "the independent split is not the session's"
    );
    assert_eq!(i_tiles.len(), 2);
    assert!(i_tiles.iter().all(|v| !f_tiles.contains(v)));
    // A following client's split is every following client's.
    press(&mut f, "C-w s");
    f.sync().unwrap();
    assert_eq!(layout_of(&s, g.id()).0.len(), 2);
    assert_eq!(layout_of(&s, i.id()).0, i_tiles);
    // A prompt is the client's that opened it.
    press(&mut f, ":");
    f.sync().unwrap();
    assert!(layout_of(&s, f.id()).1);
    assert!(!layout_of(&s, g.id()).1);
    assert!(!layout_of(&s, i.id()).1);
    // Typing in the independent client edits the shared document.
    press(&mut i, "i Z esc");
    i.sync().unwrap();
    assert_eq!(s.text(), "Ztext\n");
    g.sync().unwrap();
    let _ = s.stop();
}

/// Client `id`'s screen as the server composes it now.
fn composed_for(s: &Session, id: ClientId) -> flash_term::grid::Grid {
    s.handle
        .call(move |ed, _| {
            ed.with_client(id, |ed| {
                let mut r = flash_term::Renderer::new();
                r.compose_grid(ed, 0, false);
                r.composed().clone()
            })
            .unwrap()
        })
        .unwrap()
}

fn rebuilt(c: &SessionClient) -> flash_term::grid::Grid {
    let mut g = flash_term::grid::Grid::default();
    c.frame().compose_into(&mut g);
    g
}

#[test]
fn each_client_rebuilds_its_own_screen_from_the_frames_it_is_sent() {
    let s = Session::start("alpha\nbeta\n");
    let mut a = s.connect(ClientMode::Following);
    let mut b = SessionClient::connect(
        &s.paths,
        ClientKind::Terminal,
        (50, 12),
        ClientMode::Independent,
    )
    .unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    assert_eq!(rebuilt(&a), composed_for(&s, a.id()));
    assert_eq!(rebuilt(&b), composed_for(&s, b.id()));
    assert_eq!(b.frame().screen, (50, 12));
    // A prompt on a is a's: b's frame has the status line still.
    press(&mut a, "i Q esc :");
    a.sync().unwrap();
    b.sync().unwrap();
    let roles = |c: &SessionClient| -> Vec<crate::frame::SurfaceRole> {
        c.frame()
            .surfaces
            .values()
            .map(|s| s.role.clone())
            .collect()
    };
    assert!(roles(&a).contains(&crate::frame::SurfaceRole::Cmdline));
    assert!(roles(&b).contains(&crate::frame::SurfaceRole::Statusline));
    assert!(!roles(&b).contains(&crate::frame::SurfaceRole::Cmdline));
    assert_eq!(rebuilt(&a), composed_for(&s, a.id()));
    assert_eq!(rebuilt(&b), composed_for(&s, b.id()));
    // The edit shows on b's own view of the document.
    let text: String = (0..12)
        .map(|y| {
            rebuilt(&b)
                .row(y)
                .iter()
                .map(|c| c.symbol.as_str())
                .collect::<String>()
        })
        .collect();
    assert!(text.contains("Qalpha"), "{text}");
    // A resize is the resized client's alone.
    b.send(&crate::protocol::ClientMsg::Resize { cols: 70, rows: 15 })
        .unwrap();
    b.sync().unwrap();
    assert_eq!(b.frame().screen, (70, 15));
    assert_eq!(rebuilt(&b), composed_for(&s, b.id()));
    a.sync().unwrap();
    assert_eq!(a.frame().screen, (80, 24));
    let _ = s.stop();
}
