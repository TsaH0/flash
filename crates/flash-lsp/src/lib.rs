//! Flash's language-server client (PLAN Stage 10): server processes over
//! stdio, the base protocol's framing, JSON-RPC, position encodings, and
//! the sync of committed change sets, all off the main thread.
//!
//! The editor ([`flash_core::Editor`]) decides what is attached and
//! queues [`flash_core::Request`]s; [`Lsp::handle`] takes the language
//! server ones. Events ([`LspEvent`]) go back to the main loop, which
//! hands them to the editor, which drops anything stale.

mod client;
pub mod encoding;
pub mod framing;
pub mod semantic;
pub mod sync;

pub use client::{Handled, Lsp, LspEvent, Options, file_uri, uri_to_path, workspace_root};
