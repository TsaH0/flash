//! One connection to a session.

use std::io;
use std::os::unix::net::UnixStream;
use std::path::Path;

use flash_core::editor::{ClientId, ClientMode, Event};

use crate::auth::{SessionPaths, Token};
use crate::frame::{self, FrameError, SurfaceDiff, SurfaceFrame};
use crate::protocol::{
    self, ClientKind, ClientMsg, Hello, KIND_CONTROL, KIND_FRAME, PROTOCOL_VERSION, ServerMsg,
    Welcome,
};

/// Why a connection was not made.
#[derive(Debug)]
pub enum ConnectError {
    Io(io::Error),
    /// The server refused the hello, and said why.
    Refused(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::Io(e) => write!(f, "{e}"),
            ConnectError::Refused(reason) => write!(f, "refused: {reason}"),
        }
    }
}

impl std::error::Error for ConnectError {}

impl From<io::Error> for ConnectError {
    fn from(e: io::Error) -> Self {
        ConnectError::Io(e)
    }
}

/// What a server sent.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Control(ServerMsg),
    /// A frame, already applied to [`SessionClient::frame`]; its size on
    /// the wire.
    Frame(SurfaceDiff, usize),
}

/// A client attached to a session.
pub struct SessionClient {
    read: UnixStream,
    write: UnixStream,
    welcome: Welcome,
    next_ping: u64,
    frame: SurfaceFrame,
}

impl SessionClient {
    /// Attaches to the session at `paths`, with the token from its file.
    pub fn connect(
        paths: &SessionPaths,
        kind: ClientKind,
        (cols, rows): (u16, u16),
        mode: ClientMode,
    ) -> Result<SessionClient, ConnectError> {
        let token = Token::read_from(&paths.token)?;
        let hello = Hello {
            protocol_version: PROTOCOL_VERSION,
            token: token.to_hex(),
            client_kind: kind,
            cols,
            rows,
            mode,
        };
        SessionClient::connect_with(&paths.socket, &hello)
    }

    /// Attaches to the socket at `socket` with `hello` as it is.
    pub fn connect_with(socket: &Path, hello: &Hello) -> Result<SessionClient, ConnectError> {
        let mut write = UnixStream::connect(socket)?;
        protocol::write_control(&mut write, hello)?;
        let mut read = write.try_clone()?;
        let (kind, payload) = protocol::read_message(&mut read)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the session closed the connection",
            )
        })?;
        match protocol::decode_control::<ServerMsg>(kind, &payload)? {
            ServerMsg::Welcome(welcome) => Ok(SessionClient {
                read,
                write,
                welcome,
                next_ping: 1,
                frame: SurfaceFrame::default(),
            }),
            ServerMsg::Refused { reason } | ServerMsg::Closed { reason } => {
                Err(ConnectError::Refused(reason))
            }
            other => Err(ConnectError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("expected a welcome, got {other:?}"),
            ))),
        }
    }

    /// This client's id in the session.
    pub fn id(&self) -> ClientId {
        ClientId(self.welcome.client_id)
    }

    /// The server's welcome.
    pub fn welcome(&self) -> &Welcome {
        &self.welcome
    }

    /// Sends `msg`.
    pub fn send(&mut self, msg: &ClientMsg) -> io::Result<()> {
        protocol::write_control(&mut self.write, msg)
    }

    /// Sends an input event.
    pub fn input(&mut self, event: Event) -> io::Result<()> {
        self.send(&ClientMsg::Input { event })
    }

    /// The next message from the server; `None` once it closed.
    pub fn recv(&mut self) -> io::Result<Option<Incoming>> {
        let Some((kind, payload)) = protocol::read_message(&mut self.read)? else {
            return Ok(None);
        };
        Ok(Some(match kind {
            KIND_FRAME => {
                let diff = frame::decode(&payload).map_err(invalid)?;
                self.frame.apply(&diff).map_err(invalid)?;
                Incoming::Frame(diff, payload.len())
            }
            KIND_CONTROL => Incoming::Control(protocol::decode_control(kind, &payload)?),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unknown message kind {kind}"),
                ));
            }
        }))
    }

    /// The screen as the frames received so far draw it.
    pub fn frame(&self) -> &SurfaceFrame {
        &self.frame
    }

    /// Waits until the server handled every message sent so far; returns
    /// what it sent meanwhile (frames, notices), in order.
    pub fn sync(&mut self) -> io::Result<Vec<Incoming>> {
        let seq = self.next_ping;
        self.next_ping += 1;
        self.send(&ClientMsg::Ping { seq })?;
        let mut got = Vec::new();
        loop {
            match self.recv()? {
                Some(Incoming::Control(ServerMsg::Pong { seq: s })) if s == seq => return Ok(got),
                Some(Incoming::Control(ServerMsg::Closed { reason })) => {
                    return Err(io::Error::new(io::ErrorKind::ConnectionAborted, reason));
                }
                Some(other) => got.push(other),
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the session closed the connection",
                    ));
                }
            }
        }
    }

    /// Leaves the session, which goes on.
    pub fn detach(mut self) -> io::Result<()> {
        self.send(&ClientMsg::Detach)?;
        // The server confirms, then closes.
        while let Some(msg) = self.recv()? {
            if matches!(msg, Incoming::Control(ServerMsg::Closed { .. })) {
                break;
            }
        }
        Ok(())
    }

    /// The connection's two halves, for a frontend that reads on one
    /// thread and writes on another.
    pub fn into_split(self) -> (UnixStream, UnixStream, Welcome) {
        (self.read, self.write, self.welcome)
    }
}

fn invalid(e: FrameError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}
