//! File I/O off the main thread.
//!
//! Saving or opening a large file takes hundreds of milliseconds (282 ms to
//! save and 220 ms to load 100 MB on the reference machine); done inline it
//! stalls every key behind it. [`Io`] owns one worker thread that runs
//! saves and opens in order and hands each result to a `deliver` callback
//! (the main loop's channel). The main loop applies results with
//! [`Io::complete`], on its own thread, like any other event.
//!
//! A save writes a [`flash_core::SaveSnapshot`] taken when it starts, and
//! completion marks that snapshot's history node as saved, so typing
//! during the save stays modified. A second save of a document whose save
//! is still running waits for it: started at once, it would compare
//! against the disk state from before the first save and report a false
//! conflict.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use flash_core::file::{self, LoadError, Loaded, SaveError, Saved};
use flash_core::{DocumentId, Editor, Effects, NodeId, OpenTarget, Request, SaveSnapshot};

/// Work for the worker thread.
enum Job {
    Save {
        doc: DocumentId,
        path: PathBuf,
        snapshot: SaveSnapshot,
        force: bool,
    },
    Open {
        path: PathBuf,
        /// Where the file goes once loaded.
        target: OpenTarget,
    },
    /// An open document's file read again.
    Reload {
        doc: DocumentId,
        path: PathBuf,
        force: bool,
    },
    /// `:cd`: after the saves and opens asked before it.
    ChangeDir { path: PathBuf },
}

/// A finished job, to pass to [`Io::complete`] on the main thread.
#[derive(Debug)]
pub enum Done {
    Saved {
        doc: DocumentId,
        path: PathBuf,
        node: NodeId,
        result: Result<Saved, SaveError>,
    },
    Opened {
        path: PathBuf,
        target: OpenTarget,
        result: Result<Loaded, LoadError>,
    },
    Reloaded {
        doc: DocumentId,
        path: PathBuf,
        force: bool,
        result: Result<Loaded, LoadError>,
    },
    DirChanged {
        result: Result<PathBuf, String>,
    },
}

/// The worker and the bookkeeping of what it is doing.
pub struct Io {
    jobs: Option<Sender<Job>>,
    worker: Option<JoinHandle<()>>,
    /// Closed by the worker when it exits (for a bounded wait).
    exited: Receiver<()>,
    /// Documents with a save submitted and not yet completed.
    saving: Vec<DocumentId>,
    /// Saves waiting for an earlier save of the same document.
    deferred: VecDeque<Request>,
    /// Jobs submitted and not yet completed.
    in_flight: usize,
}

impl Io {
    /// Starts the worker. `deliver` gets each result; returning `false`
    /// (the receiver is gone) stops the worker.
    pub fn spawn(mut deliver: impl FnMut(Done) -> bool + Send + 'static) -> std::io::Result<Io> {
        let (jobs, rx) = mpsc::channel::<Job>();
        let (exit_tx, exited) = mpsc::channel::<()>();
        let worker = thread::Builder::new()
            .name("flash-io".to_owned())
            .spawn(move || {
                let _exit = exit_tx;
                for job in rx {
                    if !deliver(run(job)) {
                        break;
                    }
                }
            })?;
        Ok(Io {
            jobs: Some(jobs),
            worker: Some(worker),
            exited,
            saving: Vec::new(),
            deferred: VecDeque::new(),
            in_flight: 0,
        })
    }

    /// Takes a [`Request::Save`], [`Request::Open`] or
    /// [`Request::ChangeDir`] and starts it on the worker; gives any other
    /// request back. A save of a document already
    /// being saved waits for that save to complete.
    #[expect(
        clippy::result_large_err,
        reason = "`Err` hands the request back, it is not a failure"
    )]
    pub fn submit(&mut self, editor: &mut Editor, request: Request) -> Result<Effects, Request> {
        match request {
            Request::Save { doc, path, force } => {
                if self.saving.contains(&doc) {
                    self.deferred.push_back(Request::Save { doc, path, force });
                    return Ok(Effects::default());
                }
                // A plugin that claimed the document's saves may refuse:
                // that save has already failed, with nothing written.
                let snapshot = match editor.begin_save(doc, &path) {
                    None => return Ok(Effects::default()),
                    Some(Err(failed)) => return Ok(failed),
                    Some(Ok(snapshot)) => snapshot,
                };
                self.saving.push(doc);
                let fx = editor.notify(format_args!("saving {}…", path.display()));
                Ok(fx.or(self.send(
                    editor,
                    Job::Save {
                        doc,
                        path,
                        snapshot,
                        force,
                    },
                )))
            }
            Request::Open { path, target } => Ok(self.send(editor, Job::Open { path, target })),
            Request::Reload { doc, path, force } => {
                Ok(self.send(editor, Job::Reload { doc, path, force }))
            }
            Request::ChangeDir { path } => Ok(self.send(editor, Job::ChangeDir { path })),
            other => Err(other),
        }
    }

    /// Sends `job` to the worker, or runs it here if the worker is gone
    /// (correct, only slower).
    fn send(&mut self, editor: &mut Editor, job: Job) -> Effects {
        self.in_flight += 1;
        let job = match &self.jobs {
            Some(jobs) => match jobs.send(job) {
                Ok(()) => return Effects::default(),
                Err(mpsc::SendError(job)) => job,
            },
            None => job,
        };
        self.jobs = None;
        self.complete(editor, run(job))
    }

    /// Applies a finished job to the editor, then starts the next deferred
    /// save of the same document, if any.
    pub fn complete(&mut self, editor: &mut Editor, done: Done) -> Effects {
        self.in_flight = self.in_flight.saturating_sub(1);
        match done {
            Done::Opened {
                path,
                target,
                result,
            } => editor.opened_at(path, target, result),
            Done::Reloaded {
                doc,
                path,
                force,
                result,
            } => editor.reloaded(doc, path, force, result),
            Done::DirChanged { result } => editor.dir_changed(result),
            Done::Saved {
                doc,
                path,
                node,
                result,
            } => {
                self.saving.retain(|&d| d != doc);
                let mut fx = editor.saved_node(doc, path, node, result);
                if let Some(i) = self
                    .deferred
                    .iter()
                    .position(|r| matches!(r, Request::Save { doc: d, .. } if *d == doc))
                    && let Some(next) = self.deferred.remove(i)
                    && let Ok(more) = self.submit(editor, next)
                {
                    fx = fx.or(more);
                }
                fx
            }
        }
    }

    /// Whether any job is submitted and not yet completed.
    pub fn busy(&self) -> bool {
        self.in_flight > 0 || !self.deferred.is_empty()
    }

    /// Stops taking jobs and waits up to `timeout` for the worker to finish
    /// the ones it has (a save in progress must not be cut off by exit).
    /// While saves wait their turn behind one in progress, each finished
    /// job is taken from `next_done` (waiting at most the time left) and
    /// completed into `editor`, which starts the next: none is lost at
    /// exit, and each starts from the last one's disk state. Returns
    /// whether everything finished in time.
    pub fn finish(
        mut self,
        editor: &mut Editor,
        mut next_done: impl FnMut(Duration) -> Option<Done>,
        timeout: Duration,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        while !self.deferred.is_empty() {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(done) = (!left.is_zero()).then(|| next_done(left)).flatten() else {
                break;
            };
            self.complete(editor, done);
        }
        let left_over = !self.deferred.is_empty();
        self.jobs = None;
        let timeout = deadline.saturating_duration_since(Instant::now());
        if left_over {
            return false;
        }
        match self.exited.recv_timeout(timeout) {
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(worker) = self.worker.take() {
                    let _ = worker.join();
                }
                true
            }
            Ok(()) | Err(RecvTimeoutError::Timeout) => false,
        }
    }
}

fn run(job: Job) -> Done {
    match job {
        Job::Save {
            doc,
            path,
            snapshot,
            force,
        } => {
            // A slow disk, for the exit tests.
            #[cfg(debug_assertions)]
            if let Some(ms) = std::env::var("FLASH_DEBUG_SLOW_SAVE_MS")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
            {
                std::thread::sleep(std::time::Duration::from_millis(ms));
            }
            let own = snapshot.own.as_ref().map(|(p, d)| (p.as_path(), d));
            let result = file::save_document(&path, &snapshot.text, snapshot.bom, own, force);
            Done::Saved {
                doc,
                path,
                node: snapshot.node,
                result,
            }
        }
        Job::Reload { doc, path, force } => {
            let result = file::load(&path);
            Done::Reloaded {
                doc,
                path,
                force,
                result,
            }
        }
        Job::Open { path, target } => {
            let result = file::load(&path);
            Done::Opened {
                path,
                target,
                result,
            }
        }
        Job::ChangeDir { path } => Done::DirChanged {
            result: crate::requests::change_dir(&path),
        },
    }
}

#[cfg(test)]
#[path = "io_tests.rs"]
mod tests;
