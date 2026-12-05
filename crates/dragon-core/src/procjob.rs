//! Plugin processes as data (Stage 13b T1, design §14): what `ed:run`
//! asks and what comes back. The frontend checks the `run:` grant and the
//! working directory, and runs it; no I/O here.

use std::path::PathBuf;
use std::time::Duration;

/// Defaults and ceilings.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_TIMEOUT: Duration = Duration::from_secs(600);
pub const DEFAULT_OUTPUT: usize = 16 << 20;
pub const MAX_OUTPUT: usize = 64 << 20;
pub const MAX_STDIN: usize = 16 << 20;
/// Arguments, at most.
pub const MAX_ARGS: usize = 4096;

/// A one-shot run: a program and its arguments, no shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunJob {
    /// The program (a name looked up on `PATH`, or an absolute path) and
    /// its arguments.
    pub cmd: Vec<String>,
    /// Where it runs (the directory Dragon started in if `None`).
    pub cwd: Option<PathBuf>,
    pub stdin: Option<String>,
    pub timeout: Duration,
    /// Bytes kept of stdout, and of stderr, each.
    pub max_output: usize,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutput {
    /// The exit code, if it exited.
    pub code: Option<i32>,
    /// The signal that ended it, if one did.
    pub signal: Option<i32>,
    /// Lossy (U+FFFD for bytes that are not UTF-8).
    pub stdout: String,
    pub stderr: String,
    /// Killed at its timeout.
    pub timed_out: bool,
    /// Output past `max_output` was dropped.
    pub truncated: bool,
    /// How long it ran, in milliseconds (Stage 13b: CP verdicts).
    pub ms: u64,
}

/// A run's result: its output, or why it did not run.
pub type RunResult = Result<RunOutput, String>;

/// Live jobs per plugin, at most.
pub const MAX_JOBS: usize = 8;
/// A job's output, all chunks together, at most: past it the job is
/// killed.
pub const MAX_JOB_OUTPUT: usize = 64 << 20;

/// What a job sends back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobEvent {
    /// A chunk of its stdout or stderr, lossy, in order.
    Stdout(String),
    Stderr(String),
    /// It ended: its code, or the signal that ended it; or why it never
    /// started (the grant, the program).
    Exit {
        code: Option<i32>,
        signal: Option<i32>,
        error: Option<String>,
    },
}
