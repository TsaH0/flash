//! Dragon's syntax worker (PLAN Stage 9): Tree-sitter parsing and
//! highlight queries, off the main thread.
//!
//! The editor ([`dragon_core::Editor`]) records each commit's edits and asks
//! for highlights with [`dragon_core::syntax::SyntaxJob`]s. This crate
//! parses the job's text from its rope chunks (incrementally, reusing the
//! document's last tree), runs the language's highlight query over the
//! job's windows, and returns [`dragon_core::syntax::SyntaxDone`] for
//! [`dragon_core::Editor::syntax_done`]. No Tree-sitter call happens on the
//! main thread; the C grammars stay out of `dragon-core`.

mod grammars;
mod highlight;
mod objects;
mod parse;
mod worker;

pub use grammars::languages;
pub use highlight::flatten;
pub use parse::{DocState, Syntax};
pub use worker::SyntaxWorker;

#[cfg(test)]
mod tests;
