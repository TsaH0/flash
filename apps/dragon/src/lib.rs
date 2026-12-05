//! The `dragon` binary's logic that does not need a terminal: request
//! execution (files and the clipboard) and latency summaries. The
//! renderer and input conversion live in `dragon-term`; the main loop in
//! `main.rs`.

#![forbid(unsafe_code)]

pub mod bundled;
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
pub mod watch;
pub mod wasm_plugins;
pub mod wasm_sources;
