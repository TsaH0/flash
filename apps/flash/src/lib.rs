//! The `flash` binary's logic that does not need a terminal: request
//! execution (files and the clipboard) and latency summaries. The
//! renderer and input conversion live in `flash-term`; the main loop in
//! the binary (`main.rs`, `session.rs`, `event_loop.rs`).

#![forbid(unsafe_code)]

pub mod bundled;
pub mod clipboard;
pub mod files;
pub mod grep;
pub mod http;
pub mod io;
pub mod latency;
pub mod manifest;
pub mod picker;
pub mod plugins;
pub mod procs;
pub mod replay;
pub mod requests;
pub mod runner;
pub mod schedule;
pub mod searcher;
pub mod secrets;
pub mod source;
pub mod terminals;
pub mod walk;
pub mod wasm_plugins;
pub mod wasm_sources;
pub mod watch;
