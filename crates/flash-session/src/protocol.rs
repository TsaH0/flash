//! The session protocol: length-prefixed messages over a Unix socket.
//!
//! Every message is one byte of kind, a little-endian `u32` length and
//! that many bytes. Control messages ([`KIND_CONTROL`]) are JSON: the
//! client's [`Hello`] and [`ClientMsg`]s, the server's [`ServerMsg`]s.
//! Frames ([`KIND_FRAME`]) are binary surface diffs (the `frame` module).
//!
//! A client's first message is its [`Hello`]. The server reads its
//! `protocol_version` before anything else in it, then checks the token;
//! a mismatch of either is answered with [`ServerMsg::Refused`] and the
//! connection closes, before the session's state is read or changed.

use std::io::{self, Read, Write};

use flash_core::editor::{ClientMode, Event};
use serde::{Deserialize, Serialize};

/// The protocol's version: a client and a server of different versions
/// do not talk.
pub const PROTOCOL_VERSION: u32 = 1;

/// A JSON control message.
pub const KIND_CONTROL: u8 = 1;
/// A binary frame (surface diff).
pub const KIND_FRAME: u8 = 2;

/// The largest message accepted: a frame of a huge screen is far below.
pub const MAX_MESSAGE: usize = 64 << 20;

/// What kind of frontend a client is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    Terminal,
    Gui,
    /// A program (tests, scripts): no frames are drawn.
    Headless,
}

/// A client's first message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol_version: u32,
    /// The session token, 64 hex digits.
    pub token: String,
    pub client_kind: ClientKind,
    pub cols: u16,
    pub rows: u16,
    pub mode: ClientMode,
}

/// The server's answer to an accepted [`Hello`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    pub protocol_version: u32,
    pub client_id: u64,
    pub session: String,
}

/// A client's message after its hello.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg {
    /// A key, a paste, a focus change: handled as this client's.
    Input { event: Event },
    /// The client's screen is now `cols` × `rows`.
    Resize { cols: u16, rows: u16 },
    /// Answered with [`ServerMsg::Pong`] once every earlier message of
    /// this client was handled.
    Ping { seq: u64 },
    /// The client leaves; the session goes on.
    Detach,
}

/// A server's control message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    Welcome(Welcome),
    /// The hello was refused; the connection closes.
    Refused {
        reason: String,
    },
    Pong {
        seq: u64,
    },
    /// The session ended or detached this client.
    Closed {
        reason: String,
    },
}

/// Writes one message.
pub fn write_message(w: &mut impl Write, kind: u8, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len())
        .ok()
        .filter(|&n| n as usize <= MAX_MESSAGE)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "message too large"))?;
    let mut head = [0; 5];
    head[0] = kind;
    head[1..].copy_from_slice(&len.to_le_bytes());
    w.write_all(&head)?;
    w.write_all(payload)?;
    w.flush()
}

/// Writes one JSON control message.
pub fn write_control(w: &mut impl Write, msg: &impl Serialize) -> io::Result<()> {
    let json = serde_json::to_vec(msg).map_err(io::Error::other)?;
    write_message(w, KIND_CONTROL, &json)
}

/// Reads one message: its kind and payload. `Ok(None)` at a clean end
/// of stream (between messages).
pub fn read_message(r: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0; 5];
    match r.read_exact(&mut head[..1]) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    r.read_exact(&mut head[1..])?;
    let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large",
        ));
    }
    let mut payload = vec![0; len];
    r.read_exact(&mut payload)?;
    Ok(Some((head[0], payload)))
}

/// Decodes a JSON control message.
pub fn decode_control<T: for<'de> Deserialize<'de>>(kind: u8, payload: &[u8]) -> io::Result<T> {
    if kind != KIND_CONTROL {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("expected a control message, got kind {kind}"),
        ));
    }
    serde_json::from_slice(payload).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Why a hello is refused, checked in this order: the protocol version
/// (read alone, so a hello of another version's shape is still told
/// why), then the token, then the rest.
pub fn check_hello(payload: &[u8], token: &crate::Token) -> Result<Hello, String> {
    let value: serde_json::Value =
        serde_json::from_slice(payload).map_err(|e| format!("malformed hello: {e}"))?;
    let version = value
        .get("protocol_version")
        .and_then(serde_json::Value::as_u64);
    if version != Some(u64::from(PROTOCOL_VERSION)) {
        return Err(match version {
            Some(v) => format!(
                "protocol version mismatch: the client speaks {v}, the server {PROTOCOL_VERSION}"
            ),
            None => format!("protocol version missing (the server speaks {PROTOCOL_VERSION})"),
        });
    }
    let sent = value.get("token").and_then(serde_json::Value::as_str);
    if !sent.is_some_and(|t| token.matches_hex(t)) {
        return Err("authentication failed: bad session token".to_owned());
    }
    serde_json::from_value(value).map_err(|e| format!("malformed hello: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flash_core::editor::{KeyCode, KeyEvent};

    #[test]
    fn messages_round_trip_with_their_kind() {
        let mut buf = Vec::new();
        let msg = ClientMsg::Input {
            event: Event::Key(KeyEvent::plain(KeyCode::Char('x'))),
        };
        write_control(&mut buf, &msg).unwrap();
        write_message(&mut buf, KIND_FRAME, &[1, 2, 3]).unwrap();
        let mut r = &buf[..];
        let (kind, payload) = read_message(&mut r).unwrap().unwrap();
        assert_eq!(decode_control::<ClientMsg>(kind, &payload).unwrap(), msg);
        assert_eq!(
            read_message(&mut r).unwrap(),
            Some((KIND_FRAME, vec![1, 2, 3]))
        );
        assert_eq!(read_message(&mut r).unwrap(), None);
    }

    #[test]
    fn an_oversized_or_cut_message_is_an_error() {
        let mut head = vec![KIND_FRAME];
        head.extend_from_slice(&(MAX_MESSAGE as u32 + 1).to_le_bytes());
        assert!(read_message(&mut &head[..]).is_err());
        let mut cut = vec![KIND_FRAME];
        cut.extend_from_slice(&10u32.to_le_bytes());
        cut.extend_from_slice(&[0; 4]);
        assert!(read_message(&mut &cut[..]).is_err());
    }

    fn hello(token: &str, version: u32) -> Vec<u8> {
        serde_json::to_vec(&Hello {
            protocol_version: version,
            token: token.to_owned(),
            client_kind: ClientKind::Headless,
            cols: 80,
            rows: 24,
            mode: ClientMode::Following,
        })
        .unwrap()
    }

    #[test]
    fn a_hello_is_checked_for_its_version_then_its_token() {
        let token = crate::Token::generate().unwrap();
        let good = token.to_hex();
        assert!(check_hello(&hello(&good, PROTOCOL_VERSION), &token).is_ok());
        let bad = crate::Token::generate().unwrap().to_hex();
        let e = check_hello(&hello(&bad, PROTOCOL_VERSION), &token).unwrap_err();
        assert!(e.contains("bad session token"), "{e}");
        // The version is told first, even with a bad token.
        let e = check_hello(&hello(&bad, PROTOCOL_VERSION + 1), &token).unwrap_err();
        assert!(e.contains("protocol version mismatch"), "{e}");
        let e = check_hello(br#"{"token":"x"}"#, &token).unwrap_err();
        assert!(e.contains("protocol version missing"), "{e}");
        assert!(check_hello(b"not json", &token).is_err());
    }
}
