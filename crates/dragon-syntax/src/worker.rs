//! The syntax worker thread (PLAN Stage 9): one latest-wins slot per
//! document, results delivered with the revision they are for.
//!
//! A job for a document replaces one for it that has not started and
//! concatenates their edits ([`Edits::then`]), so the worker's tree never
//! misses an edit. The slots are bounded by the number of documents. A
//! running parse is cancelled only when its document is closed or the
//! worker stops, never for a newer revision: cancelling on every key
//! would starve a large file whose parse never finishes between keys,
//! while the incremental reparse after it is cheap.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;

use dragon_core::DocumentId;
use dragon_core::syntax::{Edits, SyntaxDone, SyntaxJob};

use crate::parse::{DocState, Syntax};

#[derive(Default)]
struct Slots {
    jobs: HashMap<DocumentId, SyntaxJob>,
    /// Documents with a job, oldest first.
    order: VecDeque<DocumentId>,
    /// Documents whose state the worker must drop before its next job.
    forget: Vec<DocumentId>,
    /// The document being parsed.
    running: Option<DocumentId>,
    closed: bool,
}

struct Shared {
    slots: Mutex<Slots>,
    ready: Condvar,
    /// Set to stop the running parse.
    cancel: AtomicBool,
}

/// The syntax worker. Dropping it cancels the running parse and stops the
/// thread (it is not waited for).
pub struct SyntaxWorker {
    shared: Arc<Shared>,
}

impl SyntaxWorker {
    /// Starts the worker; `deliver` gets each result, and returning
    /// `false` (the receiver is gone) stops it.
    pub fn spawn(
        mut deliver: impl FnMut(SyntaxDone) -> bool + Send + 'static,
    ) -> std::io::Result<SyntaxWorker> {
        let shared = Arc::new(Shared {
            slots: Mutex::new(Slots::default()),
            ready: Condvar::new(),
            cancel: AtomicBool::new(false),
        });
        let worker = Arc::clone(&shared);
        thread::Builder::new()
            .name("dragon-syntax".to_owned())
            .spawn(move || {
                let mut syntax = Syntax::new();
                let mut states: HashMap<DocumentId, DocState> = HashMap::new();
                while let Some(job) = next_job(&worker, &mut states) {
                    let doc = job.doc;
                    let mut state = states.remove(&doc);
                    let done = syntax.run(&mut state, job, &worker.cancel);
                    let closed = {
                        let mut slots = lock(&worker.slots);
                        slots.running = None;
                        slots.forget.contains(&doc)
                    };
                    if closed {
                        continue;
                    }
                    if let Some(state) = state {
                        states.insert(doc, state);
                    }
                    if let Some(done) = done
                        && !deliver(done)
                    {
                        return;
                    }
                }
            })?;
        Ok(SyntaxWorker { shared })
    }

    /// Asks for `job`, merged into an unstarted job for its document.
    pub fn submit(&self, job: SyntaxJob) {
        let mut slots = lock(&self.shared.slots);
        let doc = job.doc;
        let job = match slots.jobs.remove(&doc) {
            Some(old) => merge(old, job),
            None => {
                slots.order.push_back(doc);
                job
            }
        };
        slots.jobs.insert(doc, job);
        self.shared.ready.notify_one();
    }

    /// Forgets `doc`: drops its unstarted job and its tree, and cancels
    /// its parse if one is running (nothing is delivered for it).
    pub fn close(&self, doc: DocumentId) {
        let mut slots = lock(&self.shared.slots);
        slots.jobs.remove(&doc);
        slots.order.retain(|&d| d != doc);
        slots.forget.push(doc);
        if slots.running == Some(doc) {
            self.shared.cancel.store(true, Ordering::Relaxed);
        }
        self.shared.ready.notify_one();
    }
}

impl Drop for SyntaxWorker {
    fn drop(&mut self) {
        lock(&self.shared.slots).closed = true;
        self.shared.cancel.store(true, Ordering::Relaxed);
        self.shared.ready.notify_one();
    }
}

/// `new` replacing the unstarted `old` for one document: `new`'s text,
/// revision and windows, with `old`'s edits followed by `new`'s (or a
/// reset if `new` does not start where `old` ends).
pub(crate) fn merge(old: SyntaxJob, new: SyntaxJob) -> SyntaxJob {
    let continues = matches!(&new.edits, Edits::Incremental { base, .. } if *base == old.revision);
    // A later highlight job keeps an object query still unanswered
    // (Stage 11b-2), but only at its own revision: the query's ranges are
    // offsets in that text, and the editor drops an answer for another
    // (owner audit).
    let objects = new
        .objects
        .clone()
        .or_else(|| old.objects.clone().filter(|_| old.revision == new.revision));
    // An object job asks for no windows; the highlight job it replaces
    // still needs its own, or they never arrive (the editor counts them as
    // asked for; independent review of `879ec5b`). They are moved through
    // the edits between the two texts and kept on character boundaries
    // (owner audit: only clamped, they could cut a character).
    let windows = if new.windows.is_empty() {
        let edits = match (&new.edits, continues) {
            (Edits::Incremental { edits, .. }, true) => edits.as_slice(),
            _ => &[],
        };
        let mut kept: Vec<_> = old
            .windows
            .iter()
            .map(|w| {
                let start = floor_boundary(&new.text, map_through(edits, w.start, false));
                let end = ceil_boundary(&new.text, map_through(edits, w.end, true));
                start..end.max(start)
            })
            .filter(|w| !w.is_empty())
            .collect();
        kept.sort_unstable_by_key(|w| w.start);
        let mut merged: Vec<std::ops::Range<usize>> = Vec::with_capacity(kept.len());
        for w in kept {
            if let Some(last) = merged.last_mut()
                && w.start <= last.end
            {
                last.end = last.end.max(w.end);
            } else {
                merged.push(w);
            }
        }
        merged
    } else {
        new.windows
    };
    SyntaxJob {
        edits: old.edits.then(new.edits, continues),
        objects,
        windows,
        ..new
    }
}

/// Byte `at` of the text before `edits` (in Tree-sitter's order, each in
/// the text the ones before it left), in the text after them. A byte an
/// edit replaced goes to the edit's end (`end`) or start.
fn map_through(edits: &[dragon_core::syntax::SyntaxEdit], mut at: usize, end: bool) -> usize {
    for e in edits {
        if at >= e.old_end_byte && (at > e.start_byte || e.old_end_byte > e.start_byte) {
            at = at - e.old_end_byte + e.new_end_byte;
        } else if at > e.start_byte {
            at = if end { e.new_end_byte } else { e.start_byte };
        }
    }
    at
}

/// `at` clamped to `text` and moved back to a character boundary.
fn floor_boundary(text: &dragon_core::Text, at: usize) -> usize {
    text.floor_char_boundary(at.min(text.byte_len()))
}

/// `at` clamped to `text` and moved on to a character boundary.
fn ceil_boundary(text: &dragon_core::Text, at: usize) -> usize {
    let mut at = at.min(text.byte_len());
    while !text.is_char_boundary(at) {
        at += 1;
    }
    at
}

fn lock(slots: &Mutex<Slots>) -> std::sync::MutexGuard<'_, Slots> {
    slots.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Waits for the next job (dropping forgotten states first); `None` once
/// the worker is closed.
fn next_job(shared: &Shared, states: &mut HashMap<DocumentId, DocState>) -> Option<SyntaxJob> {
    let mut slots = lock(&shared.slots);
    loop {
        if slots.closed {
            return None;
        }
        for doc in std::mem::take(&mut slots.forget) {
            states.remove(&doc);
        }
        while let Some(doc) = slots.order.pop_front() {
            if let Some(job) = slots.jobs.remove(&doc) {
                slots.running = Some(doc);
                shared.cancel.store(false, Ordering::Relaxed);
                return Some(job);
            }
        }
        slots = shared
            .ready
            .wait(slots)
            .unwrap_or_else(PoisonError::into_inner);
    }
}
