//! Shell runs off the main thread (Stage 11c-1): the compile run behind
//! `space x`, and the selection filters (`|`, `A-|`, `!`, `A-!`, `$`).
//!
//! Every run is `sh -c <command>` in a process group of its own, whose ID
//! is the shell's pid.
//!
//! Threads. A compile has a waiter thread (observes the shell's exit and
//! reaps it) and a reader thread (reads the merged stdout and stderr pipe
//! and reports the end). A filter has one worker thread that runs its
//! inputs in turn; each input's process has a waiter, a stderr reader and,
//! with input, a stdin writer, and the worker reads stdout itself. A
//! stopped run gets one more thread, its stop timer.
//!
//! Reaping and signalling (fix 1, owner 2026-11-22). The group ID is safe
//! to signal only while the shell is unreaped: until then its pid, and so
//! its group ID, cannot be reused. The waiter observes the exit with
//! `waitid(EXITED | NOWAIT)`, which leaves the shell a zombie, and reaps it
//! only under the run's state lock. Every group signal goes through
//! [`signal_group`] under that same lock, and only while `reaped` is
//! false. A stop sends SIGTERM, then SIGCONT (a group stopped by job
//! control acts on the SIGTERM only once continued), and sets a deadline
//! `STOP_GRACE` away. A stopped shell that exits is held unreaped until
//! the deadline; then the group gets SIGKILL unless it is empty, and only
//! then is the shell reaped. The stop timer does the same if the shell still runs at the
//! deadline. A run that was never stopped is reaped as soon as it exits;
//! descendants it left running are not signalled (a recorded limit).
//!
//! The end of a run. A descendant can keep the output pipe open after the
//! shell has gone, so the reader does not wait for end-of-file alone: it
//! reads until end-of-file or until the shell is reaped (a pipe the waiter
//! closes after the reap), then reads what the pipe already holds
//! (`FIONREAD`) and no more, and reports the end. Output written after
//! that is not shown.
//!
//! Wakes. One wake is outstanding at a time. A run that adds output while
//! none is outstanding sets the flag and calls `wake` under the outbox
//! lock, so no take can clear the flag before the message is sent. The
//! main loop calls [`Runner::received`] as it dequeues the wake, and the
//! flag clears only in a [`Runner::take`] after that, once everything is
//! taken (compile output, its end, and filter results). A take before the
//! receipt (a frame taking while [`Runner::has_more`] holds) leaves the
//! flag set, since the wake is still in the channel; so does a new compile
//! replacing untaken output. [`Runner::has_more`] holds while a received
//! wake's take left something, and the main loop takes while it holds.
//!
//! Coalescing. Compile output less than a take ([`RUN_TAKE_MAX`]) is held
//! up to [`RUN_COALESCE`] before its wake, so a flood of small writes is
//! taken in batches rather than one take (and one frame) per write. A
//! take's worth of output, the end and a filter result wake at once.

use std::collections::HashMap;
use std::io::{self, Write};
use std::mem;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use dragon_core::{
    CompileJob, FILTER_OUTPUT_CAP, FilterDone, FilterError, FilterInput, FilterJob, FilterOutput,
    FilterUse, RUN_OUTPUT_CAP, RUN_TAKE_MAX, RunEnd, RunExit, RunId, RunUpdate, STOP_GRACE,
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{Errno, ioctl_fionread, read};
use rustix::pipe::{PipeFlags, pipe_with};
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, kill_process_group, test_kill_process_group, waitid,
};

/// Bytes per read from a run's pipes.
const READ_CHUNK: usize = 64 << 10;
/// How long a compile's output, while less than a take, waits before
/// its wake: a flood of small writes is taken in batches, not one take
/// per write. A full take's worth, the end and a filter result wake at
/// once.
const RUN_COALESCE: Duration = Duration::from_millis(4);
/// The most stderr a filter keeps (its first line is all that is shown).
const STDERR_CAP: usize = 64 << 10;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The shell runs. Dropping it sends SIGKILL to every group still running
/// and does not wait.
pub struct Runner {
    shared: Arc<Shared>,
    /// Compiles not known to be reaped; the current one last.
    compiles: Vec<(RunId, Arc<Run>)>,
    /// The compile waiting for older runs to stop (Stage 11c-1 review).
    queue: Arc<Mutex<Queue>>,
    filters: HashMap<RunId, Arc<Mutex<FilterCtl>>>,
}

impl Runner {
    /// `wake` sends one wake message (returns false once the app is gone).
    /// It is called only when no wake is outstanding, under the runner's
    /// lock: it must not block or call back into the runner.
    pub fn new(wake: impl Fn() -> bool + Send + Sync + 'static) -> Runner {
        Runner::with_coalesce(wake, RUN_COALESCE)
    }

    /// [`Runner::new`], with small compile output held up to `coalesce`
    /// before its wake.
    fn with_coalesce(
        wake: impl Fn() -> bool + Send + Sync + 'static,
        coalesce: Duration,
    ) -> Runner {
        Runner {
            shared: Arc::new(Shared {
                wake: Box::new(wake),
                out: Mutex::default(),
                coalesce,
            }),
            compiles: Vec::new(),
            queue: Arc::default(),
            filters: HashMap::new(),
        }
    }

    /// Starts a compile; a spawn failure arrives as an update whose end is
    /// `SpawnFailed`. A compile already running is stopped first, and its
    /// output from then on is not reported. The new one is queued until
    /// every run it replaces has stopped (is reaped), so two builds never
    /// run at once; a thread waits for that, not the caller.
    pub fn compile(&mut self, job: CompileJob) {
        let mut queue = lock(&self.queue);
        self.compiles.extend(queue.started.take());
        for (_, run) in &self.compiles {
            run.stop();
        }
        self.compiles.retain(|(_, run)| !run.is_reaped());
        // The old run's untaken output goes. The wake flag stays: the
        // wake that announced that output may still be in the channel, and
        // `has_more` holds until a take clears the flag.
        lock(&self.shared.out).compile = Some(CompileOut::new(job.id));
        let since = Instant::now();
        // One job waits at a time, with one thread: a newer compile takes
        // the place of a queued one (whose output is no longer reported).
        if queue.waiting {
            queue.job = Some((job, since));
            return;
        }
        let stopping: Vec<Arc<Run>> = self
            .compiles
            .iter()
            .map(|(_, run)| Arc::clone(run))
            .collect();
        if stopping.is_empty() {
            drop(queue);
            if let Some(run) = start_now(&job, &self.shared, since) {
                self.compiles.push((job.id, run));
            }
            return;
        }
        let id = job.id;
        queue.job = Some((job, since));
        queue.waiting = true;
        drop(queue);
        let (waiter, shared) = (Arc::clone(&self.queue), Arc::clone(&self.shared));
        let spawned = thread::Builder::new()
            .name("dragon-run-queue".to_owned())
            .spawn(move || {
                for run in &stopping {
                    run.wait_end();
                }
                // Started under the queue's lock: a stop sees the job
                // queued (and cancels it) or started (and stops it).
                let mut queue = lock(&waiter);
                queue.waiting = false;
                if let Some((job, since)) = queue.job.take().filter(|_| !queue.closed) {
                    queue.started = start_now(&job, &shared, since).map(|run| (job.id, run));
                }
            });
        if let Err(e) = spawned {
            let mut queue = lock(&self.queue);
            queue.waiting = false;
            queue.job = None;
            let end = RunEnd {
                exit: RunExit::SpawnFailed(format!("could not queue the run: {e}")),
                elapsed: since.elapsed(),
                dropped: 0,
            };
            self.shared.push_end(id, "", end);
        }
    }

    /// Starts a filter; its result arrives through [`Runner::take`].
    pub fn filter(&mut self, job: FilterJob) {
        self.filters.retain(|_, ctl| !lock(ctl).done);
        let id = job.id;
        let ctl = Arc::new(Mutex::new(FilterCtl::default()));
        self.filters.insert(id, Arc::clone(&ctl));
        let shared = Arc::clone(&self.shared);
        let worker = Arc::clone(&ctl);
        let spawned = thread::Builder::new()
            .name("dragon-filter".to_owned())
            .spawn(move || {
                let result = run_filter(job, &worker);
                lock(&worker).done = true;
                shared.push_filter(FilterDone { id, result });
            });
        if let Err(e) = spawned {
            lock(&ctl).done = true;
            self.shared.push_filter(FilterDone {
                id,
                result: Err(FilterError::Spawn(e.to_string())),
            });
        }
    }

    /// SIGTERM and SIGCONT to the group; at STOP_GRACE, SIGKILL to the
    /// group unless it is empty; only then is the leader reaped and the
    /// end (`Stopped`) reported. Unknown or already-reaped ids send nothing. A stopped
    /// filter runs no further inputs.
    /// A compile still queued is cancelled: it never starts, and its end
    /// (`Stopped`) is reported at once.
    pub fn stop(&mut self, id: RunId) {
        let mut queue = lock(&self.queue);
        self.compiles.extend(queue.started.take());
        if let Some((_, since)) = queue.job.take_if(|(job, _)| job.id == id) {
            drop(queue);
            let end = RunEnd {
                exit: RunExit::Stopped,
                elapsed: since.elapsed(),
                dropped: 0,
            };
            self.shared.push_end(id, "", end);
        } else if let Some((_, run)) = self.compiles.iter().find(|(run_id, _)| *run_id == id) {
            run.stop();
        } else if let Some(ctl) = self.filters.get(&id) {
            let mut ctl = lock(ctl);
            ctl.stopped = true;
            if let Some(run) = &ctl.current {
                run.stop();
            }
        }
    }

    /// Everything waiting for the editor, under one lock: at most `max`
    /// bytes of the compile's text (never splitting a char), plus its end
    /// once all text is taken, and every filter finished since the last
    /// take. Clears the wake flag only when nothing is left.
    pub fn take(&self, max: usize) -> Taken {
        let mut out = lock(&self.shared.out);
        let since = out.compile.as_ref().and_then(|c| c.since);
        let update = out.compile.as_mut().and_then(|c| c.take(max));
        let waited = update
            .as_ref()
            .filter(|u| !u.text.is_empty())
            .and(since)
            .map(|t| t.elapsed());
        if update.as_ref().is_some_and(|u| u.end.is_some()) {
            out.compile = None;
        }
        let filters = mem::take(&mut out.filters);
        out.taken();
        Taken {
            update,
            filters,
            waited,
        }
    }

    /// The main loop received the outstanding wake (the message
    /// [`Runner::new`]'s `wake` sent). Only a take after this clears the
    /// wake flag: a take before it may run while the wake is still in the
    /// channel.
    pub fn received(&self) {
        let mut out = lock(&self.shared.out);
        out.received = out.woken;
    }

    /// Whether to take again without a new wake: the take after a
    /// received wake left something (a full take's worth; a take clears
    /// the flag once nothing is left). Anything that arrives once the flag
    /// is clear brings its own wake, and a wake not yet received its own
    /// take.
    pub fn has_more(&self) -> bool {
        lock(&self.shared.out).received
    }

    /// Something waits to be taken (tests).
    #[cfg(test)]
    fn waiting(&self) -> bool {
        !lock(&self.shared.out).is_empty()
    }

    /// The current compile's end waits to be taken (tests).
    #[cfg(test)]
    fn end_waiting(&self) -> bool {
        lock(&self.shared.out)
            .compile
            .as_ref()
            .is_some_and(|c| c.end.is_some())
    }

    /// The process group of compile `id`, while it is not pruned (tests).
    #[cfg(test)]
    fn pgid(&self, id: RunId) -> Option<Pid> {
        let queue = lock(&self.queue);
        let (_, run) = self
            .compiles
            .iter()
            .chain(&queue.started)
            .find(|(run_id, _)| *run_id == id)?;
        Some(lock(&run.state).pgid)
    }
}

impl Drop for Runner {
    /// SIGKILL to every running group (each only while its leader is
    /// unreaped), without waiting.
    fn drop(&mut self) {
        lock(&self.shared.out).closed = true;
        let mut queue = lock(&self.queue);
        queue.closed = true;
        queue.job = None;
        self.compiles.extend(queue.started.take());
        drop(queue);
        for (_, run) in &self.compiles {
            run.kill();
        }
        for ctl in self.filters.values() {
            let mut ctl = lock(ctl);
            ctl.stopped = true;
            if let Some(run) = &ctl.current {
                run.kill();
            }
        }
    }
}

/// One take: the compile's update, if any, and the finished filters.
#[derive(Debug, Default)]
pub struct Taken {
    pub update: Option<RunUpdate>,
    pub filters: Vec<FilterDone>,
    /// How long the oldest compile output taken had waited since it
    /// arrived (`None` if no output was taken).
    pub waited: Option<Duration>,
}

/// The compile waiting for the runs it replaces to stop.
#[derive(Default)]
struct Queue {
    /// The job, and since when it waits.
    job: Option<(CompileJob, Instant)>,
    /// The one thread that waits for those runs, then starts `job`, is
    /// running.
    waiting: bool,
    /// What that thread started, for the runner to take over.
    started: Option<(RunId, Arc<Run>)>,
    /// The runner is gone: nothing starts.
    closed: bool,
}

/// Starts `job` now; a spawn failure is reported as its end.
fn start_now(job: &CompileJob, shared: &Arc<Shared>, since: Instant) -> Option<Arc<Run>> {
    match start_compile(job, shared) {
        Ok(run) => Some(run),
        Err(e) => {
            let end = RunEnd {
                exit: RunExit::SpawnFailed(e.to_string()),
                elapsed: since.elapsed(),
                dropped: 0,
            };
            shared.push_end(job.id, "", end);
            None
        }
    }
}

/// What the runs hand the main loop.
struct Shared {
    wake: Box<dyn Fn() -> bool + Send + Sync>,
    out: Mutex<Outbox>,
    /// How long small compile output waits for its wake ([`RUN_COALESCE`]).
    coalesce: Duration,
}

/// What a change to the outbox added, for its wake.
enum Added {
    Nothing,
    /// Small compile output: woken after the coalesce delay.
    Later,
    /// A take's worth of compile output, its end, or a filter result.
    Now,
}

#[derive(Default)]
struct Outbox {
    /// The current compile's untaken output; `None` once its end is taken.
    compile: Option<CompileOut>,
    filters: Vec<FilterDone>,
    /// A wake is outstanding: sent, and not yet cleared by a take after
    /// its receipt.
    woken: bool,
    /// The main loop received the outstanding wake.
    received: bool,
    /// The runner or the app is gone: no more wakes.
    closed: bool,
}

impl Outbox {
    /// Compile text not yet taken.
    fn untaken(&self) -> usize {
        self.compile.as_ref().map_or(0, |c| c.text.len() - c.taken)
    }

    fn is_empty(&self) -> bool {
        self.filters.is_empty()
            && self
                .compile
                .as_ref()
                .is_none_or(|c| c.taken == c.text.len() && c.end.is_none())
    }

    /// After a take: the wake flag clears once nothing is left and the
    /// wake was received, so at most one wake is ever in the channel.
    fn taken(&mut self) {
        if self.received && self.is_empty() {
            self.woken = false;
            self.received = false;
        }
    }
}

struct CompileOut {
    id: RunId,
    text: String,
    /// Bytes of `text` already taken.
    taken: usize,
    end: Option<RunEnd>,
    /// When the oldest untaken text arrived (kept until all of it is
    /// taken, so a backlog's later bytes count from then too).
    since: Option<Instant>,
}

impl CompileOut {
    fn new(id: RunId) -> CompileOut {
        CompileOut {
            id,
            text: String::new(),
            taken: 0,
            end: None,
            since: None,
        }
    }

    fn take(&mut self, max: usize) -> Option<RunUpdate> {
        let rest = &self.text[self.taken..];
        let mut n = rest.len().min(max);
        while !rest.is_char_boundary(n) {
            n -= 1;
        }
        let text = rest[..n].to_owned();
        self.taken += n;
        let end = if self.taken == self.text.len() {
            self.text.clear();
            self.taken = 0;
            self.since = None;
            self.end.take()
        } else {
            if self.taken > self.text.len() / 2 {
                self.text.drain(..self.taken);
                self.taken = 0;
            }
            None
        };
        if text.is_empty() && end.is_none() {
            return None;
        }
        Some(RunUpdate {
            id: self.id,
            text,
            end,
        })
    }
}

impl Shared {
    /// Changes the outbox. If `add` added something and no wake is
    /// outstanding, sets the flag and wakes the app, both under the lock;
    /// for [`Added::Later`] it only returns true: the caller owes a wake
    /// ([`Shared::wake_owed`]) once the coalesce delay has passed.
    fn deliver(&self, add: impl FnOnce(&mut Outbox) -> Added) -> bool {
        let mut out = lock(&self.out);
        let added = add(&mut out);
        if out.woken || out.closed {
            return false;
        }
        match added {
            Added::Nothing => false,
            Added::Later => true,
            Added::Now => {
                Shared::wake(&self.wake, &mut out);
                false
            }
        }
    }

    fn wake(wake: &(dyn Fn() -> bool + Send + Sync), out: &mut Outbox) {
        out.woken = true;
        if !wake() {
            out.closed = true;
        }
    }

    /// The wake [`Shared::push_text`] left owed for compile `id`: sent if
    /// none is outstanding and its output still waits.
    fn wake_owed(&self, id: RunId) {
        let mut out = lock(&self.out);
        let current = out.compile.as_ref().is_some_and(|c| c.id == id);
        if current && !out.woken && !out.closed && !out.is_empty() {
            Shared::wake(&self.wake, &mut out);
        }
    }

    /// Output of compile `id`, if it is still the current one. Returns
    /// true if a wake is owed after the coalesce delay: the output is less
    /// than a take and no wake is outstanding.
    fn push_text(&self, id: RunId, text: &str) -> bool {
        self.deliver(|out| match &mut out.compile {
            Some(c) if c.id == id && !text.is_empty() => {
                c.text.push_str(text);
                c.since.get_or_insert_with(Instant::now);
                if out.untaken() >= RUN_TAKE_MAX {
                    Added::Now
                } else {
                    Added::Later
                }
            }
            _ => Added::Nothing,
        })
    }

    /// The last output and the end of compile `id`, if it is still the
    /// current one.
    fn push_end(&self, id: RunId, text: &str, end: RunEnd) {
        self.deliver(|out| match &mut out.compile {
            Some(c) if c.id == id => {
                c.text.push_str(text);
                c.end = Some(end);
                Added::Now
            }
            _ => Added::Nothing,
        });
    }

    fn push_filter(&self, done: FilterDone) {
        self.deliver(|out| {
            out.filters.push(done);
            Added::Now
        });
    }
}

/// One process group: the shell and what it starts.
struct Run {
    state: Mutex<RunState>,
    /// Signalled when the shell is reaped.
    changed: Condvar,
}

struct RunState {
    child: Child,
    /// The shell's pid, which is the group's ID.
    pgid: Pid,
    started: Instant,
    reaped: bool,
    /// Set by a stop: when SIGKILL follows SIGTERM.
    stop_deadline: Option<Instant>,
    killed: bool,
    /// How the run ended and how long it took; set at the reap.
    end: Option<(RunExit, Duration)>,
}

/// Every group signal goes through here, under the run's state lock, and
/// is sent only while the leader is unreaped. Tests log each call.
fn signal_group(state: &RunState, sig: Signal) {
    #[cfg(test)]
    log(state.pgid, Logged::Signal(sig, state.reaped));
    if !state.reaped {
        let _ = kill_process_group(state.pgid, sig);
    }
}

/// At the stop deadline: SIGKILL to the group unless it is empty. Once.
fn escalate(state: &mut RunState) {
    if state.reaped || state.killed {
        return;
    }
    state.killed = true;
    if test_kill_process_group(state.pgid).is_ok() {
        signal_group(state, Signal::KILL);
    }
}

/// Reaps the shell (it has exited) and records the end. Under the lock.
fn reap(state: &mut RunState) {
    let status = state.child.wait();
    state.reaped = true;
    #[cfg(test)]
    log(state.pgid, Logged::Reaped);
    let exit = match status {
        _ if state.stop_deadline.is_some() => RunExit::Stopped,
        Ok(status) => exit_of(status),
        Err(e) => RunExit::SpawnFailed(format!("waiting for sh: {e}")),
    };
    state.end = Some((exit, state.started.elapsed()));
}

fn exit_of(status: ExitStatus) -> RunExit {
    match (status.code(), status.signal()) {
        (Some(code), _) => RunExit::Code(code),
        (None, Some(sig)) => RunExit::Signal(sig),
        (None, None) => RunExit::Code(-1),
    }
}

/// `sh -c command` in `dir`, in a new process group.
fn shell(command: &str, dir: &Path) -> Command {
    let mut sh = Command::new("sh");
    sh.arg("-c").arg(command).current_dir(dir).process_group(0);
    sh
}

impl Run {
    /// Spawns `command` (built by [`shell`]) and its waiter thread. Also
    /// returns the read end of a pipe that hangs up once the shell is
    /// reaped.
    fn spawn(mut command: Command) -> io::Result<(Arc<Run>, OwnedFd)> {
        let (reaped_rx, reaped_tx) = pipe_with(PipeFlags::CLOEXEC)?;
        let started = Instant::now();
        let child = command.spawn()?;
        // The child's ends of its pipes, as this process holds them.
        drop(command);
        let run = Arc::new(Run {
            state: Mutex::new(RunState {
                pgid: Pid::from_child(&child),
                child,
                started,
                reaped: false,
                stop_deadline: None,
                killed: false,
                end: None,
            }),
            changed: Condvar::new(),
        });
        let waiter = Arc::clone(&run);
        let spawned = thread::Builder::new()
            .name("dragon-run-wait".to_owned())
            .spawn(move || {
                waiter.wait_exit();
                drop(reaped_tx);
            });
        if let Err(e) = spawned {
            let mut state = lock(&run.state);
            signal_group(&state, Signal::KILL);
            reap(&mut state);
            return Err(e);
        }
        Ok((run, reaped_rx))
    }

    /// The waiter: observes the exit without reaping, holds a stopped
    /// shell until its deadline (then escalates), and reaps.
    fn wait_exit(&self) {
        let pid = lock(&self.state).pgid;
        while let Err(Errno::INTR) = waitid(
            WaitId::Pid(pid),
            WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
        ) {}
        let mut state = lock(&self.state);
        while let Some(deadline) = state.stop_deadline {
            let now = Instant::now();
            if now >= deadline {
                escalate(&mut state);
                break;
            }
            state = self
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        reap(&mut state);
        drop(state);
        self.changed.notify_all();
    }

    /// SIGTERM to the group, then SIGCONT, and the stop deadline, once,
    /// while unreaped. The SIGCONT lets a group stopped by job control (a
    /// command that read Dragon's terminal from the background got SIGTTIN)
    /// act on the SIGTERM instead of waiting for the SIGKILL.
    fn stop(self: &Arc<Self>) {
        let mut state = lock(&self.state);
        if state.reaped || state.stop_deadline.is_some() {
            return;
        }
        signal_group(&state, Signal::TERM);
        signal_group(&state, Signal::CONT);
        state.stop_deadline = Some(Instant::now() + STOP_GRACE);
        drop(state);
        let run = Arc::clone(self);
        let timer = thread::Builder::new()
            .name("dragon-run-stop".to_owned())
            .spawn(move || run.stop_timer());
        if timer.is_err() {
            // Without a timer a shell ignoring SIGTERM would never end.
            escalate(&mut lock(&self.state));
        }
    }

    /// The stop timer: escalates at the deadline if the shell is not
    /// reaped by then.
    fn stop_timer(&self) {
        let mut state = lock(&self.state);
        while let (false, Some(deadline)) = (state.reaped, state.stop_deadline) {
            let now = Instant::now();
            if now >= deadline {
                escalate(&mut state);
                return;
            }
            state = self
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// SIGKILL to the group now, while unreaped.
    fn kill(&self) {
        let mut state = lock(&self.state);
        if !state.reaped {
            state.killed = true;
            signal_group(&state, Signal::KILL);
        }
    }

    fn is_reaped(&self) -> bool {
        lock(&self.state).reaped
    }

    /// Waits for the reap; how the run ended and how long it took.
    fn wait_end(&self) -> (RunExit, Duration) {
        let mut state = lock(&self.state);
        loop {
            if let Some(end) = &state.end {
                return end.clone();
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Reads `data` until end-of-file, or until `reaped` hangs up; then what
/// the pipe already holds, and no more. A descendant holding the pipe open
/// cannot hold the run's end back.
fn read_until_reaped(data: BorrowedFd<'_>, reaped: BorrowedFd<'_>, mut sink: impl FnMut(&[u8])) {
    read_until_reaped_or(data, reaped, |bytes| {
        if let Some(bytes) = bytes {
            sink(bytes);
        }
        None
    });
}

/// [`read_until_reaped`], with a deadline: `sink` gets `Some` bytes as
/// they are read, and `None` once the deadline it last returned has
/// passed (between reads, or when nothing came by then).
fn read_until_reaped_or(
    data: BorrowedFd<'_>,
    reaped: BorrowedFd<'_>,
    mut sink: impl FnMut(Option<&[u8]>) -> Option<Instant>,
) {
    let mut buf = vec![0; READ_CHUNK];
    let mut until = None;
    loop {
        let mut fds = [
            PollFd::new(&data, PollFlags::IN),
            PollFd::new(&reaped, PollFlags::IN),
        ];
        let timeout = until.map(|t: Instant| {
            Timespec::try_from(t.saturating_duration_since(Instant::now())).unwrap_or(Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            })
        });
        match poll(&mut fds, timeout.as_ref()) {
            Ok(0) => {
                until = sink(None);
                continue;
            }
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(_) => break,
        }
        let ready = !fds[0].revents().is_empty();
        let is_reaped = !fds[1].revents().is_empty();
        if ready {
            match read(data, &mut buf) {
                Ok(0) => return,
                Ok(n) => until = sink(Some(&buf[..n])),
                Err(Errno::INTR | Errno::AGAIN) => {}
                Err(_) => return,
            }
        }
        if is_reaped {
            break;
        }
        // Data that never pauses never lets the poll time out.
        if until.is_some_and(|t| t <= Instant::now()) {
            until = sink(None);
        }
    }
    let mut left = ioctl_fionread(data).unwrap_or(0);
    while left > 0 {
        let want = usize::try_from(left).map_or(READ_CHUNK, |l| l.min(READ_CHUNK));
        match read(data, &mut buf[..want]) {
            Ok(0) => return,
            Ok(n) => {
                sink(Some(&buf[..n]));
                left = left.saturating_sub(n as u64);
            }
            Err(Errno::INTR) => {}
            Err(_) => return,
        }
    }
}

/// Decodes UTF-8 that arrives in pieces: a character split between two
/// reads is decoded once, whole; invalid bytes become U+FFFD.
#[derive(Default)]
struct Utf8Stream {
    /// The start of a character whose rest has not arrived.
    pending: Vec<u8>,
}

impl Utf8Stream {
    fn push(&mut self, bytes: &[u8], out: &mut String) {
        let joined;
        let mut rest = if self.pending.is_empty() {
            bytes
        } else {
            self.pending.extend_from_slice(bytes);
            joined = mem::take(&mut self.pending);
            &joined[..]
        };
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    out.push_str(text);
                    return;
                }
                Err(e) => {
                    let (good, bad) = rest.split_at(e.valid_up_to());
                    out.push_str(std::str::from_utf8(good).unwrap_or_default());
                    match e.error_len() {
                        Some(n) => {
                            out.push(char::REPLACEMENT_CHARACTER);
                            rest = &bad[n..];
                        }
                        None => {
                            self.pending.extend_from_slice(bad);
                            return;
                        }
                    }
                }
            }
        }
    }

    /// [`push`](Self::push), but `out` grows by at most `room` bytes: the
    /// bytes of `bytes` that were decoded or held, up to the first whose
    /// text would not fit. The rest are not read.
    fn push_within(&mut self, bytes: &[u8], out: &mut String, room: usize) -> usize {
        let limit = out.len() + room;
        let (start, held) = (out.len(), self.pending.clone());
        self.push(bytes, out);
        if out.len() <= limit {
            return bytes.len();
        }
        // Over: once per run, at the cap, so byte by byte is cheap enough.
        out.truncate(start);
        self.pending = held;
        for (i, b) in bytes.iter().enumerate() {
            let (before, held) = (out.len(), self.pending.clone());
            self.push(std::slice::from_ref(b), out);
            if out.len() > limit {
                out.truncate(before);
                self.pending = held;
                return i;
            }
        }
        bytes.len()
    }

    /// Forgets the start of a character whose rest has not arrived; its
    /// length.
    fn discard(&mut self) -> usize {
        mem::take(&mut self.pending).len()
    }

    /// The end of the stream: a character cut short becomes U+FFFD.
    fn finish(&mut self, out: &mut String) {
        if !self.pending.is_empty() {
            out.push_str(&String::from_utf8_lossy(&self.pending));
            self.pending.clear();
        }
    }
}

/// Spawns a compile: stdin null, stdout and stderr on one pipe, and the
/// reader thread.
fn start_compile(job: &CompileJob, shared: &Arc<Shared>) -> io::Result<Arc<Run>> {
    let (rx, tx) = pipe_with(PipeFlags::CLOEXEC)?;
    let tx_err = tx.try_clone()?;
    let mut command = shell(&job.command, &job.dir);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(tx))
        .stderr(Stdio::from(tx_err));
    let (run, reaped) = Run::spawn(command)?;
    let reader = Arc::clone(&run);
    let shared = Arc::clone(shared);
    let id = job.id;
    let spawned = thread::Builder::new()
        .name("dragon-run-read".to_owned())
        .spawn(move || read_compile(id, &rx, &reaped, &reader, &shared));
    if let Err(e) = spawned {
        run.kill();
        return Err(e);
    }
    Ok(run)
}

/// The compile reader: keeps up to [`RUN_OUTPUT_CAP`] bytes of text (as
/// decoded: an invalid byte becomes a three-byte U+FFFD) and counts the
/// bytes read past it, then reports the end.
fn read_compile(id: RunId, data: &OwnedFd, reaped: &OwnedFd, run: &Run, shared: &Shared) {
    let mut kept = 0;
    let mut dropped = 0;
    let mut utf8 = Utf8Stream::default();
    let mut text = String::new();
    // When the wake small output left owed is due.
    let mut owed: Option<Instant> = None;
    read_until_reaped_or(data.as_fd(), reaped.as_fd(), |bytes| {
        let Some(bytes) = bytes else {
            if owed.is_some_and(|t| t <= Instant::now()) {
                owed = None;
                shared.wake_owed(id);
            }
            return owed;
        };
        text.clear();
        let used = if dropped == 0 {
            utf8.push_within(bytes, &mut text, RUN_OUTPUT_CAP - kept)
        } else {
            0
        };
        kept += text.len();
        dropped += (bytes.len() - used) as u64;
        // A read that decodes nothing new (the start of a character whose
        // rest has not come) leaves a wake owed for earlier text alone.
        if !text.is_empty() {
            if shared.push_text(id, &text) {
                owed.get_or_insert_with(|| Instant::now() + shared.coalesce);
            } else {
                // Woken, now or before: nothing is owed.
                owed = None;
            }
        }
        owed
    });
    // The pipe closed (or the shell was reaped): a wake still owed is sent
    // now, not after the shell exits, which may be much later.
    shared.wake_owed(id);
    text.clear();
    if dropped > 0 || kept + char::REPLACEMENT_CHARACTER.len_utf8() > RUN_OUTPUT_CAP {
        // A character the cap cut in two is dropped, not shown as U+FFFD,
        // and so is one cut short whose U+FFFD would not fit.
        dropped += utf8.discard() as u64;
    }
    utf8.finish(&mut text);
    let (exit, elapsed) = run.wait_end();
    let end = RunEnd {
        exit,
        elapsed,
        dropped,
    };
    shared.push_end(id, &text, end);
}

/// A running filter, as `stop` and `Drop` see it.
#[derive(Default)]
struct FilterCtl {
    stopped: bool,
    /// The process of the input being run.
    current: Option<Arc<Run>>,
    done: bool,
}

/// One input's run.
struct FilterRun {
    exit: RunExit,
    stdout: Vec<u8>,
    /// Stdout went past the room it was given.
    cut: bool,
    stderr: Vec<u8>,
}

/// The filter worker: runs each input in turn, stopping at the first
/// failure.
fn run_filter(job: FilterJob, ctl: &Mutex<FilterCtl>) -> Result<FilterOutput, FilterError> {
    let inputs: Vec<Option<String>> = match job.input {
        FilterInput::Each(texts) => texts.into_iter().map(Some).collect(),
        FilterInput::Once => vec![None],
    };
    let mut room = FILTER_OUTPUT_CAP;
    let mut texts = Vec::new();
    let mut statuses = Vec::new();
    for (index, input) in inputs.into_iter().enumerate() {
        // Only text that goes into the document is kept (and so cut or
        // decoded); the rest is read and dropped.
        let cap = if job.output == FilterUse::Text {
            room
        } else {
            0
        };
        let one = filter_once(&job.command, &job.dir, input, cap, ctl)?;
        if one.exit == RunExit::Stopped {
            return Err(FilterError::Stopped);
        }
        if job.output == FilterUse::Status {
            statuses.push(one.exit == RunExit::Code(0));
            continue;
        }
        // A failure says why before a cut does: the cut matters only for
        // output that would be applied.
        if one.exit != RunExit::Code(0) {
            let stderr = String::from_utf8_lossy(&one.stderr);
            return Err(FilterError::Exit {
                index,
                exit: one.exit,
                stderr_line: stderr.lines().next().unwrap_or("").to_owned(),
            });
        }
        if job.output == FilterUse::Discard {
            continue;
        }
        if one.cut {
            return Err(FilterError::Truncated);
        }
        room -= one.stdout.len();
        let text = String::from_utf8(one.stdout).map_err(|_| FilterError::NotUtf8 { index })?;
        texts.push(text);
    }
    Ok(match job.output {
        FilterUse::Text => FilterOutput::Texts(texts),
        FilterUse::Status => FilterOutput::Statuses(statuses),
        FilterUse::Discard => FilterOutput::Discarded,
    })
}

/// Runs the filter's command once: `input` on stdin (none: stdin null),
/// at most `cap` bytes of stdout kept.
fn filter_once(
    command: &str,
    dir: &Path,
    input: Option<String>,
    cap: usize,
    ctl: &Mutex<FilterCtl>,
) -> Result<FilterRun, FilterError> {
    let mut sh = shell(command, dir);
    sh.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let (run, reaped) = {
        let mut ctl = lock(ctl);
        if ctl.stopped {
            return Err(FilterError::Stopped);
        }
        let (run, reaped) = Run::spawn(sh).map_err(|e| FilterError::Spawn(e.to_string()))?;
        ctl.current = Some(Arc::clone(&run));
        (run, reaped)
    };
    let result = collect_filter(&run, &reaped, input, cap).map_err(|e| {
        run.kill();
        run.wait_end();
        FilterError::Spawn(e.to_string())
    });
    lock(ctl).current = None;
    result
}

/// Feeds and reads one filter process until it is reaped.
fn collect_filter(
    run: &Run,
    reaped: &OwnedFd,
    input: Option<String>,
    cap: usize,
) -> io::Result<FilterRun> {
    let (stdin, stdout, stderr) = {
        let mut state = lock(&run.state);
        let child = &mut state.child;
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    };
    if let (Some(mut stdin), Some(input)) = (stdin, input) {
        // Its own thread, so a large input cannot deadlock against a full
        // stdout pipe. Errors (the command did not read it all) are fine.
        thread::Builder::new()
            .name("dragon-filter-in".to_owned())
            .spawn(move || {
                let _ = stdin.write_all(input.as_bytes());
            })?;
    }
    let stderr_reader = match stderr {
        Some(stderr) => {
            let reaped = reaped.try_clone()?;
            Some(
                thread::Builder::new()
                    .name("dragon-filter-err".to_owned())
                    .spawn(move || {
                        let mut kept = Vec::new();
                        read_until_reaped(stderr.as_fd(), reaped.as_fd(), |bytes| {
                            let room = STDERR_CAP - kept.len();
                            kept.extend_from_slice(&bytes[..bytes.len().min(room)]);
                        });
                        kept
                    })?,
            )
        }
        None => None,
    };
    let mut out = Vec::new();
    let mut cut = false;
    if let Some(stdout) = stdout {
        read_until_reaped(stdout.as_fd(), reaped.as_fd(), |bytes| {
            let room = cap - out.len();
            cut |= bytes.len() > room;
            out.extend_from_slice(&bytes[..bytes.len().min(room)]);
        });
    }
    let stderr = stderr_reader
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    let (exit, _) = run.wait_end();
    Ok(FilterRun {
        exit,
        stdout: out,
        cut,
        stderr,
    })
}

/// What [`signal_group`] and [`reap`] did, per group (tests).
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Logged {
    /// A group signal and whether the leader was reaped when it was asked
    /// for (it is sent only if not).
    Signal(Signal, bool),
    Reaped,
}

#[cfg(test)]
static SIGNAL_LOG: Mutex<Vec<(Pid, Logged)>> = Mutex::new(Vec::new());

#[cfg(test)]
fn log(pgid: Pid, entry: Logged) {
    lock(&SIGNAL_LOG).push((pgid, entry));
}

/// The log of group `pgid`, oldest first (tests).
#[cfg(test)]
fn signal_log(pgid: Pid) -> Vec<Logged> {
    lock(&SIGNAL_LOG)
        .iter()
        .filter(|(p, _)| *p == pgid)
        .map(|&(_, entry)| entry)
        .collect()
}

#[cfg(test)]
#[path = "runner_tests.rs"]
mod tests;
