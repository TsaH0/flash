//! The picker worker (Stage 11c-2, DECISIONS 103): one thread that ranks
//! picker items off the main thread. Each job kind has a latest-wins
//! slot, and at most one wake message is queued: the worker sends one
//! only when none is outstanding, and the main loop's [`PickerWorker::take`]
//! clears it.

use std::sync::{Arc, Condvar, Mutex, PoisonError};

use flash_core::picker::{MatchDone, MatchJob};

/// What a take hands the main loop.
#[derive(Debug, Default)]
pub struct PickerTaken {
    pub matched: Option<MatchDone>,
}

/// The worker's slots: a job waiting, a result waiting, the wake flag.
#[derive(Default)]
struct Slots {
    job: Option<MatchJob>,
    matched: Option<MatchDone>,
    woken: bool,
    closed: bool,
}

impl Slots {
    /// A newer job replaces one not started.
    fn submit(&mut self, job: MatchJob) {
        self.job = Some(job);
    }

    /// The next job to run.
    fn next_job(&mut self) -> Option<MatchJob> {
        self.job.take()
    }

    /// Stores a result (the newest wins); whether a wake must be sent.
    fn finished(&mut self, done: MatchDone) -> bool {
        self.matched = Some(done);
        !std::mem::replace(&mut self.woken, true)
    }

    fn take(&mut self) -> PickerTaken {
        self.woken = false;
        PickerTaken {
            matched: self.matched.take(),
        }
    }
}

/// Ranks `job`'s items (`None`: it was cancelled).
pub fn run_match(job: &MatchJob) -> Option<MatchDone> {
    let chunks: Vec<&[flash_core::picker::PickerItem]> = job.items.iter().map(|c| &c[..]).collect();
    let ranked = flash_pick::rank(&job.query, &chunks, job.limit, &job.cancel)?;
    Some(MatchDone {
        picker: job.picker,
        query_generation: job.query_generation,
        covered: job.items.iter().map(|c| c.len()).sum(),
        rows: ranked
            .rows
            .into_iter()
            .map(|r| flash_core::picker::PickerRow {
                item: r.item,
                highlights: r.highlights,
            })
            .collect(),
        matched: ranked.matched,
    })
}

type Shared = Arc<(Mutex<Slots>, Condvar)>;

/// The picker worker. Dropping it stops the thread after its current job.
pub struct PickerWorker {
    shared: Shared,
}

impl Drop for PickerWorker {
    fn drop(&mut self) {
        let (lock, ready) = &*self.shared;
        lock.lock().unwrap_or_else(PoisonError::into_inner).closed = true;
        ready.notify_all();
    }
}

impl PickerWorker {
    /// Starts the thread; `wake` sends the main loop one wake message
    /// (`false`: the receiver is gone, and the thread stops).
    pub fn spawn(wake: impl Fn() -> bool + Send + 'static) -> std::io::Result<PickerWorker> {
        let shared: Shared = Arc::default();
        let worker = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("flash-picker".to_owned())
            .spawn(move || {
                let (lock, ready) = &*worker;
                loop {
                    let job = {
                        let mut slots = lock.lock().unwrap_or_else(PoisonError::into_inner);
                        loop {
                            if slots.closed {
                                return;
                            }
                            if let Some(job) = slots.next_job() {
                                break job;
                            }
                            slots = ready.wait(slots).unwrap_or_else(PoisonError::into_inner);
                        }
                    };
                    let Some(done) = run_match(&job) else {
                        continue;
                    };
                    let send = lock
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .finished(done);
                    if send && !wake() {
                        return;
                    }
                }
            })?;
        Ok(PickerWorker { shared })
    }

    pub fn submit_match(&self, job: MatchJob) {
        let (lock, ready) = &*self.shared;
        lock.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .submit(job);
        ready.notify_one();
    }

    /// Everything waiting; clears the wake flag.
    pub fn take(&self) -> PickerTaken {
        self.shared
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use flash_core::picker::{PickTarget, PickerItem};

    use super::*;

    fn job(query: &str, generation: u64, labels: &[&str]) -> MatchJob {
        let items: Vec<PickerItem> = labels
            .iter()
            .map(|l| PickerItem {
                label: (*l).into(),
                detail: String::new(),
                target: PickTarget::Command("x".into()),
            })
            .collect();
        MatchJob {
            picker: flash_core::picker::PickerId(1),
            query_generation: generation,
            query: query.into(),
            items: vec![items.into()],
            limit: 10,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !ok() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn run_match_ranks_and_counts_the_items() {
        let done = run_match(&job("b", 3, &["abc", "xyz", "b"])).unwrap();
        assert_eq!(
            (done.query_generation, done.covered, done.matched),
            (3, 3, 2)
        );
        let j = job("b", 3, &["b"]);
        j.cancel.store(true, Ordering::Relaxed);
        assert!(run_match(&j).is_none());
    }

    #[test]
    fn a_newer_match_replaces_a_queued_one() {
        let mut slots = Slots::default();
        slots.submit(job("a", 1, &["a"]));
        slots.submit(job("ab", 2, &["a"]));
        assert_eq!(slots.next_job().unwrap().query, "ab");
        assert!(slots.next_job().is_none());
        // Results: the newest wins, and one wake is owed until a take.
        assert!(slots.finished(run_match(&job("a", 1, &["a"])).unwrap()));
        assert!(!slots.finished(run_match(&job("ab", 2, &["a"])).unwrap()));
        assert_eq!(slots.take().matched.unwrap().query_generation, 2);
        assert!(slots.take().matched.is_none());
        assert!(slots.finished(run_match(&job("a", 3, &["a"])).unwrap()));
    }

    #[test]
    fn one_wake_while_results_wait() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = Arc::clone(&wakes);
        let worker = PickerWorker::spawn(move || {
            w.fetch_add(1, Ordering::SeqCst);
            true
        })
        .unwrap();
        for i in 0..100 {
            worker.submit_match(job("a", i, &["a", "b"]));
            std::thread::sleep(Duration::from_micros(200));
        }
        wait_until("a result", || wakes.load(Ordering::SeqCst) > 0);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(wakes.load(Ordering::SeqCst), 1, "nothing taken: one wake");
        let taken = worker.take();
        assert!(taken.matched.is_some());
        worker.submit_match(job("b", 200, &["b"]));
        wait_until("a second wake", || wakes.load(Ordering::SeqCst) == 2);
    }

    #[test]
    fn dropping_the_worker_stops_it() {
        let alive = Arc::new(());
        let held = Arc::clone(&alive);
        let worker = PickerWorker::spawn(move || {
            let _ = &held;
            true
        })
        .unwrap();
        drop(worker);
        wait_until("the thread to end", || Arc::strong_count(&alive) == 1);
    }
}
