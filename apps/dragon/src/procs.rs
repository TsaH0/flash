//! Plugin processes (Stage 13b T1, design §14): `ed:run`'s programs, each
//! on a thread of its own, in a process group of its own, results handed
//! to a `deliver` callback (the main loop's channel).
//!
//! - **Grants:** `cmd[0]` is a bare name, granted by `run:<name>` and
//!   found on `PATH` once; or an absolute path, granted by `run:<path>`
//!   (or naming what a granted name resolves to). A relative path with a
//!   `/` is refused. No shell runs.
//! - **`cwd`** must be a directory under one of the plugin's `fs.read`
//!   grants (Dragon's start directory if not given).
//! - **Caps:** each run's stdout and stderr are kept up to its
//!   `max_output` (the rest read and dropped, `truncated`); its timeout
//!   kills the whole group (`timed_out`); a child left holding the pipes
//!   after the program exits is killed at the same deadline. At most
//!   [`MAX_LIVE`] runs at once, [`MAX_PER_PLUGIN`] per plugin.
//! - **Unload** kills the plugin's runs ([`Procs::kill_owner`]); their
//!   answers find no task and are dropped.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use dragon_core::procjob::{
    JobEvent, MAX_ARGS, MAX_JOB_OUTPUT, MAX_OUTPUT, MAX_STDIN, MAX_TIMEOUT, RunJob, RunOutput,
    RunResult,
};
use dragon_core::{Capability, Editor, Owner};

/// Runs at once in the whole editor, and per plugin, at most.
pub const MAX_LIVE: usize = 32;
pub const MAX_PER_PLUGIN: usize = 8;

/// A finished run, for the plugin host: a program's
/// [`IoAnswer::Run`](dragon_core::IoAnswer::Run), or an HTTP request's
/// [`IoAnswer::Http`](dragon_core::IoAnswer::Http) (Stage 13d).
#[derive(Debug)]
pub struct Done {
    pub owner: Owner,
    pub ticket: u64,
    pub answer: dragon_core::IoAnswer,
}

/// A run's output as bytes (Stage 13d: an HTTP body need not be text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawOutput {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub timed_out: bool,
    /// Whether stdout, or stderr, was cut at `max_output`.
    pub truncated: (bool, bool),
    pub ms: u64,
}

/// How a finished run becomes its answer.
type Finish = Box<dyn FnOnce(Result<RawOutput, String>) -> dragon_core::IoAnswer + Send>;

/// What a checked run needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub stdin: Option<String>,
    pub timeout: Duration,
    pub max_output: usize,
}

/// `job` for plugin `owner`, checked against its grants: the program to
/// run and where, or the refusal.
pub fn check(
    editor: &Editor,
    owner: Owner,
    job: RunJob,
    places: &crate::files::Places,
    which: &mut HashMap<String, Option<PathBuf>>,
) -> Result<Checked, String> {
    let name = editor.owner_name(owner).unwrap_or("?").to_owned();
    let grants = editor.plugin_grants(owner).caps;
    let Some(first) = job.cmd.first().cloned() else {
        return Err("run: cmd is empty".into());
    };
    if job.cmd.len() > MAX_ARGS {
        return Err(format!("run: at most {MAX_ARGS} arguments"));
    }
    if job.cmd.iter().any(|a| a.contains('\0')) {
        return Err("run: an argument holds a NUL byte".into());
    }
    let granted: Vec<&str> = grants
        .iter()
        .filter_map(|c| match c {
            Capability::Run { program } => Some(program.as_str()),
            _ => None,
        })
        .collect();
    let mut lookup = |name: &str| {
        which
            .entry(name.to_owned())
            .or_insert_with(|| find_on_path(name))
            .clone()
    };
    let refuse = || {
        format!("plugin {name} may not run {first}: add \"run:{first}\" to [plugins.{name}] allow")
    };
    // `run:<dir>/` grants every program under `<dir>` (Stage 13b).
    let run_dirs: Vec<PathBuf> = grants
        .iter()
        .filter_map(Capability::run_dir)
        .map(|d| places.resolve(&d))
        .collect();
    let program = if first.starts_with('/') {
        let p = PathBuf::from(&first);
        let by_name = granted
            .iter()
            .filter(|g| !g.starts_with('/'))
            .filter_map(|g| lookup(g))
            .any(|resolved| same_file(&resolved, &p));
        let dirs: Vec<&Path> = run_dirs.iter().map(PathBuf::as_path).collect();
        let in_dir = crate::files::check_in(&p, &dirs, true, |_| String::new()).is_ok();
        if !granted.contains(&first.as_str()) && !by_name && !in_dir {
            return Err(refuse());
        }
        p
    } else if first.contains('/') {
        return Err(format!(
            "run: {first:?}: a program is a name or an absolute path"
        ));
    } else {
        if !granted.contains(&first.as_str()) {
            return Err(refuse());
        }
        lookup(&first).ok_or_else(|| format!("run: {first}: not found on PATH"))?
    };
    let cwd = job.cwd.clone().unwrap_or_else(|| places.start.clone());
    let mut reads: Vec<PathBuf> = grants
        .iter()
        .filter_map(|c| match c {
            Capability::Fs {
                op: dragon_core::FsOp::Read,
                dir,
            } => Some(places.resolve(dir)),
            _ => None,
        })
        .collect();
    // Its own data directory too, ungranted (Stage 14a): a program that
    // needs no files of the user's (notmuch, sendmail) runs there.
    let own = places.plugin_data(&name);
    if cwd.starts_with(&own) {
        let _ = std::fs::create_dir_all(&own);
    }
    reads.push(std::fs::canonicalize(&own).unwrap_or(own));
    let dirs: Vec<&Path> = reads.iter().map(PathBuf::as_path).collect();
    let cwd = crate::files::check_in(&cwd, &dirs, true, |p| {
        format!(
            "plugin {name} may not run in {}: add \"fs.read:{}\" to [plugins.{name}] allow",
            p.display(),
            p.display()
        )
    })?;
    if !cwd.is_dir() {
        return Err(format!("run: {}: not a directory", cwd.display()));
    }
    if job.stdin.as_ref().is_some_and(|s| s.len() > MAX_STDIN) {
        return Err(format!("run: stdin over {MAX_STDIN} bytes"));
    }
    Ok(Checked {
        program,
        args: job.cmd[1..].to_vec(),
        cwd,
        stdin: job.stdin,
        timeout: job.timeout.min(MAX_TIMEOUT),
        max_output: job.max_output.min(MAX_OUTPUT),
    })
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// `name` on `PATH`: the first executable file of that name.
pub fn find_on_path(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

/// A run from its submit to its delivery: its process group once it
/// started, and whether its plugin unloaded meanwhile.
struct Entry {
    owner: Owner,
    id: u64,
    pid: Option<u32>,
    killed: bool,
}

type Live = Arc<Mutex<Vec<Entry>>>;

/// Where finished runs go (the main loop's channel).
type Deliver = Arc<Mutex<Box<dyn FnMut(Done) -> bool + Send>>>;

/// The runs in flight.
pub struct Procs {
    deliver: Deliver,
    live: Live,
    next: std::sync::atomic::AtomicU64,
}

impl Procs {
    pub fn new(deliver: impl FnMut(Done) -> bool + Send + 'static) -> Procs {
        Procs {
            deliver: Arc::new(Mutex::new(Box::new(deliver))),
            live: Arc::new(Mutex::new(Vec::new())),
            next: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Starts `run` for `owner`'s `ticket`; `Err` with the answer to give
    /// at once if the caps are reached.
    pub fn submit(&self, owner: Owner, ticket: u64, run: Checked) -> Result<(), RunResult> {
        self.start(
            owner,
            ticket,
            run,
            Box::new(|raw| dragon_core::IoAnswer::Run(raw.map(lossy))),
        )
        .map_err(Err)
    }

    /// Starts the HTTP request `run` (curl, its config on stdin; Stage
    /// 13d D2), under the same caps; answered with the parsed response.
    pub fn submit_http(
        &self,
        owner: Owner,
        ticket: u64,
        run: Checked,
        max_bytes: usize,
    ) -> Result<(), String> {
        self.start(
            owner,
            ticket,
            run,
            Box::new(move |raw| http_answer(raw, max_bytes)),
        )
    }

    fn start(&self, owner: Owner, ticket: u64, run: Checked, finish: Finish) -> Result<(), String> {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        {
            let mut live = self.live.lock().map_err(|_| "run: poisoned".to_owned())?;
            if live.len() >= MAX_LIVE {
                return Err(format!("run: {MAX_LIVE} programs already running"));
            }
            if live.iter().filter(|e| e.owner == owner).count() >= MAX_PER_PLUGIN {
                return Err(format!("run: at most {MAX_PER_PLUGIN} programs per plugin"));
            }
            live.push(Entry {
                owner,
                id,
                pid: None,
                killed: false,
            });
        }
        let (deliver, live) = (Arc::clone(&self.deliver), Arc::clone(&self.live));
        let spawned = thread::Builder::new()
            .name("dragon-proc".to_owned())
            .spawn(move || {
                let raw = run_raw(&run, |pid| {
                    if let Ok(mut l) = live.lock()
                        && let Some(e) = l.iter_mut().find(|e| e.id == id)
                    {
                        e.pid = Some(pid);
                        // Unloaded before it started: it goes now.
                        if e.killed {
                            kill_group(pid);
                        }
                    }
                });
                if let Ok(mut l) = live.lock() {
                    l.retain(|e| e.id != id);
                }
                let answer = finish(raw);
                if let Ok(mut d) = deliver.lock() {
                    d(Done {
                        owner,
                        ticket,
                        answer,
                    });
                }
            });
        if let Err(e) = spawned {
            if let Ok(mut l) = self.live.lock() {
                l.retain(|e| e.id != id);
            }
            return Err(format!("run: {e}"));
        }
        Ok(())
    }

    /// Kills every run of `owner` (it unloaded).
    pub fn kill_owner(&self, owner: Owner) {
        if let Ok(mut live) = self.live.lock() {
            for e in live.iter_mut().filter(|e| e.owner == owner) {
                e.killed = true;
                if let Some(pid) = e.pid {
                    kill_group(pid);
                }
            }
        }
    }

    /// Runs of `owner` now.
    pub fn running(&self, owner: Owner) -> usize {
        self.live.lock().map_or(0, |l| {
            l.iter()
                .filter(|e| e.owner == owner && e.pid.is_some() && !e.killed)
                .count()
        })
    }
}

fn kill_group(pid: u32) {
    if let Some(pid) = rustix::process::Pid::from_raw(pid as i32) {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
}

/// Reads `pipe` to its end, keeping at most `max` bytes; whether it cut.
fn drain(mut pipe: impl Read, max: usize) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let mut cut = false;
    let mut buf = [0u8; 64 * 1024];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let room = max.saturating_sub(kept.len());
                if n > room {
                    cut = true;
                }
                kept.extend_from_slice(&buf[..n.min(room)]);
            }
        }
    }
    (kept, cut)
}

/// Runs `run` here, to its end or its timeout; `started` gets the
/// process group's ID.
pub fn run_now(run: &Checked, started: impl FnOnce(u32)) -> RunResult {
    run_raw(run, started).map(lossy)
}

/// A raw run as `ed:run` returns it: its output as text.
fn lossy(raw: RawOutput) -> RunOutput {
    RunOutput {
        code: raw.code,
        signal: raw.signal,
        stdout: String::from_utf8_lossy(&raw.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&raw.stderr).into_owned(),
        timed_out: raw.timed_out,
        truncated: raw.truncated.0 || raw.truncated.1,
        ms: raw.ms,
    }
}

/// curl's run as an HTTP answer, its body cut at `max_bytes`.
pub fn http_answer(raw: Result<RawOutput, String>, max_bytes: usize) -> dragon_core::IoAnswer {
    dragon_core::IoAnswer::Http(raw.and_then(|r| {
        if r.timed_out {
            return Err("http: timed out".into());
        }
        let mut response = crate::http::parse(&r.stdout, &r.stderr, r.code, r.truncated.0)?;
        if response.body.len() > max_bytes {
            response.body.truncate(max_bytes);
            response.truncated = true;
        }
        Ok(response)
    }))
}

/// [`run_now`], its output as bytes.
pub fn run_raw(run: &Checked, started: impl FnOnce(u32)) -> Result<RawOutput, String> {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    let mut cmd = Command::new(&run.program);
    cmd.args(&run.args)
        .current_dir(&run.cwd)
        .process_group(0)
        .stdin(if run.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("run: {}: {e}", run.program.display()))?;
    let pid = child.id();
    started(pid);
    let began = Instant::now();
    let deadline = began + run.timeout;
    if let (Some(text), Some(mut stdin)) = (run.stdin.clone(), child.stdin.take()) {
        thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    let (tx, rx) = mpsc::channel();
    for (i, pipe) in [
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .enumerate()
    {
        let tx = tx.clone();
        let max = run.max_output;
        thread::spawn(move || {
            let out = pipe.map_or((Vec::new(), false), |p| drain(p, max));
            let _ = tx.send((i, out));
        });
    }
    drop(tx);
    let mut timed_out = false;
    let mut pause = Duration::from_micros(200);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                timed_out = true;
                kill_group(pid);
                break child.wait().ok();
            }
            Ok(None) => {
                thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(5));
            }
            Err(_) => break None,
        }
    };
    // The pipes close when every process holding them ends: a child the
    // program left behind is killed at the run's deadline.
    let mut outs: [Option<(Vec<u8>, bool)>; 2] = [None, None];
    while outs.iter().any(Option::is_none) {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.max(Duration::from_millis(1))) {
            Ok((i, out)) => outs[i] = Some(out),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                timed_out = true;
                kill_group(pid);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let [out, err] = outs.map(Option::unwrap_or_default);
    Ok(RawOutput {
        code: status.and_then(|s| s.code()),
        signal: status.and_then(|s| s.signal()),
        stdout: out.0,
        stderr: err.0,
        timed_out,
        truncated: (out.1, err.1),
        ms: began.elapsed().as_millis() as u64,
    })
}

/// Where a job's events go: (owner, job ID, event).
type JobDeliver = Arc<Mutex<Box<dyn FnMut(Owner, u64, JobEvent) -> bool + Send>>>;

/// A live job: its owner, its process group, and its stdin's writer.
struct JobHandle {
    owner: Owner,
    pid: u32,
    stdin: Option<mpsc::Sender<String>>,
}

/// Long-lived plugin programs (`ed:spawn`, Stage 13b T4): output in
/// chunks, cut on UTF-8 boundaries, in order per stream; the exit after
/// both streams ended. Stdin is written on a thread of the job's own, so
/// a program that stops reading never blocks the editor. A job whose
/// output passes [`MAX_JOB_OUTPUT`] is killed.
pub struct Jobs {
    deliver: JobDeliver,
    live: Arc<Mutex<HashMap<u64, JobHandle>>>,
}

impl Jobs {
    pub fn new(deliver: impl FnMut(Owner, u64, JobEvent) -> bool + Send + 'static) -> Jobs {
        Jobs {
            deliver: Arc::new(Mutex::new(Box::new(deliver))),
            live: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Starts job `id` of `owner`; why not, if it cannot start.
    pub fn start(&self, owner: Owner, id: u64, run: Checked) -> Result<(), String> {
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        let mut child = Command::new(&run.program)
            .args(&run.args)
            .current_dir(&run.cwd)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("spawn: {}: {e}", run.program.display()))?;
        let pid = child.id();
        let (tx, rx) = mpsc::channel::<String>();
        if let Some(mut stdin) = child.stdin.take() {
            thread::spawn(move || {
                for text in rx {
                    if stdin.write_all(text.as_bytes()).is_err() {
                        break;
                    }
                }
            });
        }
        if let Ok(mut live) = self.live.lock() {
            live.insert(
                id,
                JobHandle {
                    owner,
                    pid,
                    stdin: Some(tx),
                },
            );
        }
        let total = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut readers = Vec::new();
        for (err, pipe) in [
            (
                false,
                child
                    .stdout
                    .take()
                    .map(|p| Box::new(p) as Box<dyn Read + Send>),
            ),
            (
                true,
                child
                    .stderr
                    .take()
                    .map(|p| Box::new(p) as Box<dyn Read + Send>),
            ),
        ] {
            let Some(mut pipe) = pipe else { continue };
            let deliver = Arc::clone(&self.deliver);
            let total = Arc::clone(&total);
            readers.push(thread::spawn(move || {
                let mut buf = [0u8; 64 * 1024];
                let mut pending: Vec<u8> = Vec::new();
                loop {
                    let n = match pipe.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    let seen = total.fetch_add(n, std::sync::atomic::Ordering::Relaxed) + n;
                    if seen > MAX_JOB_OUTPUT {
                        kill_group(pid);
                        break;
                    }
                    pending.extend_from_slice(&buf[..n]);
                    let text = take_utf8(&mut pending);
                    if text.is_empty() {
                        continue;
                    }
                    let event = if err {
                        JobEvent::Stderr(text)
                    } else {
                        JobEvent::Stdout(text)
                    };
                    if let Ok(mut d) = deliver.lock()
                        && !d(owner, id, event)
                    {
                        break;
                    }
                }
                if !pending.is_empty() {
                    let text = String::from_utf8_lossy(&pending).into_owned();
                    let event = if err {
                        JobEvent::Stderr(text)
                    } else {
                        JobEvent::Stdout(text)
                    };
                    if let Ok(mut d) = deliver.lock() {
                        d(owner, id, event);
                    }
                }
            }));
        }
        let (deliver, live) = (Arc::clone(&self.deliver), Arc::clone(&self.live));
        thread::spawn(move || {
            for r in readers {
                let _ = r.join();
            }
            let status = child.wait().ok();
            if let Ok(mut l) = live.lock() {
                l.remove(&id);
            }
            if let Ok(mut d) = deliver.lock() {
                d(
                    owner,
                    id,
                    JobEvent::Exit {
                        code: status.and_then(|s| s.code()),
                        signal: status.and_then(|s| s.signal()),
                        error: None,
                    },
                );
            }
        });
        Ok(())
    }

    /// Applies what a script asked of job `id` (only its owner's).
    pub fn apply(&self, owner: Owner, id: u64, op: dragon_plugin::JobOp) {
        let Ok(mut live) = self.live.lock() else {
            return;
        };
        let Some(job) = live.get_mut(&id).filter(|j| j.owner == owner) else {
            return;
        };
        match op {
            dragon_plugin::JobOp::Write(text) => {
                if let Some(tx) = &job.stdin {
                    let _ = tx.send(text);
                }
            }
            // The writer thread ends, which closes the program's stdin.
            dragon_plugin::JobOp::CloseStdin => job.stdin = None,
            dragon_plugin::JobOp::Kill => kill_group(job.pid),
        }
    }

    /// Whether job `id` started (and has not been reaped).
    pub fn knows(&self, id: u64) -> bool {
        self.live.lock().is_ok_and(|l| l.contains_key(&id))
    }

    /// Kills every job of `owner` (it unloaded).
    pub fn kill_owner(&self, owner: Owner) {
        if let Ok(live) = self.live.lock() {
            for job in live.values().filter(|j| j.owner == owner) {
                kill_group(job.pid);
            }
        }
    }

    /// Live jobs of `owner`.
    pub fn running(&self, owner: Owner) -> usize {
        self.live
            .lock()
            .map_or(0, |l| l.values().filter(|j| j.owner == owner).count())
    }
}

/// The longest valid UTF-8 prefix of `pending` (bytes that are not UTF-8
/// as U+FFFD), leaving an incomplete last character for the next chunk.
fn take_utf8(pending: &mut Vec<u8>) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(s) => {
                out.push_str(s);
                pending.clear();
                return out;
            }
            Err(e) => {
                let good = e.valid_up_to();
                out.push_str(std::str::from_utf8(&pending[..good]).unwrap_or_default());
                match e.error_len() {
                    // Cut mid-character: the rest waits for more bytes.
                    None => {
                        pending.drain(..good);
                        return out;
                    }
                    Some(bad) => {
                        out.push('\u{fffd}');
                        pending.drain(..good + bad);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "procs_tests.rs"]
mod tests;
