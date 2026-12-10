//! A headless Flash session (ADR-022): one [`flash_core::Editor`] served
//! to any number of attached clients over a Unix socket.
//!
//! - [`auth`]: where a session's socket and token live, and the token.
//! - [`protocol`]: the handshake and the messages, length-prefixed.
//! - [`server`]: [`SessionServer`], the loop that owns the editor and a
//!   [`Backend`] (the frontend's plugins and workers) and multiplexes the
//!   clients' input with the workers' events.
//! - [`frame`]: frames as semantic surface diffs, made per client.
//! - [`client`]: [`SessionClient`], one connection to a server.

#![forbid(unsafe_code)]

pub mod auth;
pub mod client;
pub mod frame;
#[cfg(test)]
mod frame_tests;
pub mod protocol;
pub mod server;
#[cfg(test)]
mod server_tests;

pub use auth::{SessionPaths, Token};
pub use client::{ConnectError, Incoming, SessionClient};
pub use protocol::{ClientKind, ClientMsg, Hello, PROTOCOL_VERSION, ServerMsg, Welcome};
pub use server::{Backend, NullBackend, ServerHandle, SessionServer, Waker};
