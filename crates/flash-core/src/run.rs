//! Shared types for shell runs (Stage 11c-1): the compile runner and the
//! shell filters. This crate spawns nothing; the application runs these
//! jobs and sends back [`RunUpdate`]s and [`FilterDone`]s.

use std::path::PathBuf;
use std::time::Duration;

pub mod errors;

pub use errors::{
    ERROR_SCAN_MAX, ErrorPlace, ends_a_number, format_elapsed, parse_error_line, parse_error_prefix,
};

/// The most output one run keeps; the rest is cut with a note.
pub const RUN_OUTPUT_CAP: usize = 16 << 20;
/// The most output the main loop takes from a run per frame.
pub const RUN_TAKE_MAX: usize = 64 << 10;
/// The most output a filter produces across all its selections.
pub const FILTER_OUTPUT_CAP: usize = 16 << 20;
/// How long a stopped run has between SIGTERM and SIGKILL.
pub const STOP_GRACE: Duration = Duration::from_secs(2);

/// A run's number, unique within the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RunId(pub u64);

/// A shell command whose output fills the compilation document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileJob {
    pub id: RunId,
    pub command: String,
    pub dir: PathBuf,
}

/// What a filter feeds the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterInput {
    /// Each string is the stdin of one run (`|`, `A-|`, `$`).
    Each(Vec<String>),
    /// One run with no input (`!`, `A-!`).
    Once,
}

/// A shell command run over the selections' text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterJob {
    pub id: RunId,
    pub command: String,
    pub dir: PathBuf,
    pub input: FilterInput,
    pub output: FilterUse,
}

/// What a filter's stdout is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterUse {
    /// `|`, `!`, `A-!`: the text goes into the document; the first
    /// failure stops the filter.
    Text,
    /// `$`: every input runs; only whether each exits 0 matters.
    Status,
    /// `A-|`: stdout is discarded, not kept or decoded; the first failure
    /// stops the filter.
    Discard,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunExit {
    Code(i32),
    Signal(i32),
    Stopped,
    SpawnFailed(String),
}

/// The end of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunEnd {
    pub exit: RunExit,
    pub elapsed: Duration,
    /// Bytes of output cut by [`RUN_OUTPUT_CAP`].
    pub dropped: u64,
}

/// Output from a run, and its end once it has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunUpdate {
    pub id: RunId,
    pub text: String,
    pub end: Option<RunEnd>,
}

/// A filter's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterOutput {
    Texts(Vec<String>),
    Statuses(Vec<bool>),
    /// [`FilterUse::Discard`]: every input ran and exited 0.
    Discarded,
}

/// Why a filter failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterError {
    Spawn(String),
    Exit {
        index: usize,
        exit: RunExit,
        stderr_line: String,
    },
    NotUtf8 {
        index: usize,
    },
    Truncated,
    Stopped,
}

/// A finished filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterDone {
    pub id: RunId,
    pub result: Result<FilterOutput, FilterError>,
}
