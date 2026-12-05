//! The picker worker (Stage 11c-2, DECISIONS 103): one thread that ranks
//! picker items, walks the files for a files picker and reads file
//! previews, off the main thread.
//!
//! Each job kind has a latest-wins slot. The thread runs a waiting match
//! first, then a waiting preview, and only then the walk's next batch (at
//! most [`PICKER_BATCH`] files), so a query typed during a long walk is
//! answered at once. Untaken items are bounded: the walk waits while
//! [`PICKER_PENDING_ITEMS`] are held. At most one wake message is queued:
//! the worker sends one only when none is outstanding, and the main
//! loop's [`PickerWorker::take`] clears it once everything is taken
//! (it takes at most [`PICKER_TAKE_ITEMS`] items at a time; while more
//! wait, the main loop's schedule takes again in a later frame).

use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dragon_core::Text;
use dragon_core::picker::{
    MatchDone, MatchJob, PICKER_BATCH, PICKER_ITEMS_MAX, PICKER_PENDING_ITEMS, PICKER_TAKE_ITEMS,
    PREVIEW_MAX_BYTES, PickTarget, PickerId, PickerItem, Preview, PreviewDone, PreviewJob,
    SearchFilesJob, WalkJob,
};

use crate::grep::Searching;
use crate::walk;

/// A batch of a walk's or search's items, tagged with the picker and
/// source they are for; `done` on the last batch (possibly empty), so the
/// editor knows no more items come; `cut` with it when a search stopped
/// at its limit.
#[derive(Debug)]
pub struct ItemBatch {
    pub picker: PickerId,
    pub source: u64,
    pub items: Vec<PickerItem>,
    pub done: bool,
    pub cut: bool,
}

/// A walk or a search to start.
#[derive(Debug)]
enum ListJob {
    Walk(WalkJob),
    Search(SearchFilesJob),
}

/// A walk or a search under way on the thread.
enum Listing {
    Files(Walking),
    Search(Searching),
}

impl Listing {
    fn stopped(&self) -> bool {
        match self {
            Listing::Files(w) => w.stopped(),
            Listing::Search(s) => s.stopped(),
        }
    }

    /// The next batch of at most `max` items; `None` if it was stopped.
    fn batch(&mut self, max: usize) -> Option<ItemBatch> {
        match self {
            Listing::Files(w) => w.batch(max),
            Listing::Search(s) => {
                let (items, done, cut) = s.batch(max)?;
                Some(ItemBatch {
                    picker: s.job.picker,
                    source: s.job.source,
                    items,
                    done,
                    cut,
                })
            }
        }
    }
}

/// What a take hands the main loop.
#[derive(Debug, Default)]
pub struct PickerTaken {
    pub matched: Option<MatchDone>,
    pub items: Vec<ItemBatch>,
    pub preview: Option<PreviewDone>,
    /// Items are still waiting: take again in a later frame.
    pub more: bool,
}

/// What the thread does next.
#[derive(Debug)]
enum Work {
    Start(ListJob),
    Match(MatchJob),
    Preview(PreviewJob),
    /// A preview whose highlighting newer work cut short, highlighted
    /// again (its text was already handed over).
    Highlight(PreviewJob, Preview),
    /// The walk's next batch, at most this many items.
    Batch(usize),
}

/// The worker's slots: jobs waiting, results waiting, the wake flag.
#[derive(Default)]
struct Slots {
    job: Option<MatchJob>,
    preview_job: Option<PreviewJob>,
    walk_job: Option<ListJob>,
    matched: Option<MatchDone>,
    items: VecDeque<ItemBatch>,
    pending: usize,
    preview: Option<PreviewDone>,
    woken: bool,
    closed: bool,
    /// Set by newer work (a query's match, another preview, a walk): a
    /// preview being highlighted stops, so it never delays them (review
    /// of 13e).
    cancel: Arc<std::sync::atomic::AtomicBool>,
    /// The preview to highlight again once the newer work is done.
    again: Option<(PreviewJob, Preview)>,
}

impl Slots {
    /// A newer job replaces one not started.
    fn submit(&mut self, job: MatchJob) {
        self.job = Some(job);
        self.cancel.store(true, Ordering::Release);
    }

    /// A newer preview: it replaces one waiting and one to highlight again.
    fn submit_preview(&mut self, job: PreviewJob) {
        self.preview_job = Some(job);
        self.again = None;
        self.cancel.store(true, Ordering::Release);
    }

    /// The flag a preview's highlighting runs under, cleared.
    fn start_highlight(&mut self) -> Arc<std::sync::atomic::AtomicBool> {
        self.cancel.store(false, Ordering::Release);
        Arc::clone(&self.cancel)
    }

    /// The next thing to do (`walking`: a walk is under way): a new walk,
    /// a match, a preview, then the walk's batch if items have room.
    fn next_work(&mut self, walking: bool) -> Option<Work> {
        if let Some(job) = self.walk_job.take() {
            return Some(Work::Start(job));
        }
        if let Some(job) = self.job.take() {
            return Some(Work::Match(job));
        }
        if let Some(job) = self.preview_job.take() {
            return Some(Work::Preview(job));
        }
        if let Some((job, preview)) = self.again.take() {
            return Some(Work::Highlight(job, preview));
        }
        let room = PICKER_PENDING_ITEMS - self.pending;
        (walking && room > 0).then(|| Work::Batch(room.min(PICKER_BATCH)))
    }

    /// The next job to run (the match slot only).
    #[cfg(test)]
    fn next_job(&mut self) -> Option<MatchJob> {
        self.job.take()
    }

    /// Whether a wake must be sent for what was just stored.
    fn wake_owed(&mut self) -> bool {
        !std::mem::replace(&mut self.woken, true)
    }

    /// Stores a result (the newest wins); whether a wake must be sent.
    fn finished(&mut self, done: MatchDone) -> bool {
        self.matched = Some(done);
        self.wake_owed()
    }

    fn previewed(&mut self, done: PreviewDone) -> bool {
        self.preview = Some(done);
        self.wake_owed()
    }

    fn listed(&mut self, batch: ItemBatch) -> bool {
        self.pending += batch.items.len();
        self.items.push_back(batch);
        self.wake_owed()
    }

    /// The result, at most [`PICKER_TAKE_ITEMS`] items (whole batches)
    /// and the preview. The wake flag is cleared only if nothing is left.
    fn take(&mut self) -> PickerTaken {
        let mut items = Vec::new();
        let mut taken = 0;
        while let Some(batch) = self.items.front() {
            let n = batch.items.len();
            if taken > 0 && taken + n > PICKER_TAKE_ITEMS {
                break;
            }
            taken += n;
            items.extend(self.items.pop_front());
        }
        self.pending -= taken;
        let more = !self.items.is_empty();
        self.woken = more;
        PickerTaken {
            matched: self.matched.take(),
            items,
            preview: self.preview.take(),
            more,
        }
    }
}

/// Ranks `job`'s items (`None`: it was cancelled).
pub fn run_match(job: &MatchJob) -> Option<MatchDone> {
    let chunks: Vec<&[PickerItem]> = job.items.iter().map(|c| &c[..]).collect();
    let ranked = dragon_pick::rank(&job.query, &chunks, job.limit, &job.cancel)?;
    Some(MatchDone {
        picker: job.picker,
        query_generation: job.query_generation,
        items_generation: job.items_generation,
        covered: job.items.iter().map(|c| c.len()).sum(),
        rows: ranked
            .rows
            .into_iter()
            .map(|r| dragon_core::picker::PickerRow {
                item: r.item,
                highlights: r.highlights,
            })
            .collect(),
        matched: ranked.matched,
    })
}

/// A preview job's answer, highlighted under `cancel`; and, when newer
/// work cut the highlighting short, the job to highlight again. A file's
/// text is handed over unhighlighted at once then (so typing never waits
/// for it, nor blanks it), unless it was handed over already (`again`: a
/// second try) or is a plugin item's (shown from the editor's own copy).
fn preview_work(
    syntax: &mut dragon_syntax::Syntax,
    job: PreviewJob,
    preview: Preview,
    cancel: &std::sync::atomic::AtomicBool,
    again: bool,
) -> (Option<PreviewDone>, Option<(PreviewJob, Preview)>) {
    let highlights = preview_syntax(syntax, job.language.as_ref(), &preview, cancel);
    let cut = highlights.is_none()
        && job.language.is_some()
        && matches!(preview, Preview::Text(_))
        && cancel.load(Ordering::Acquire);
    let item = job.text.as_ref().map(|(i, _)| *i);
    let retry = cut.then(|| (job.clone(), preview.clone()));
    let deliver = !cut || (!again && item.is_none());
    let done = deliver.then(|| PreviewDone {
        picker: job.picker,
        path: job.path,
        preview,
        syntax: highlights,
        item,
    });
    (done, retry)
}

/// `preview`'s highlights in `language`, unless `cancel` is set while it
/// runs: none for no language, a placeholder, or text over
/// [`PREVIEW_HIGHLIGHT_MAX_BYTES`] (Stage 13e).
pub fn preview_syntax(
    syntax: &mut dragon_syntax::Syntax,
    language: Option<&std::sync::Arc<str>>,
    preview: &Preview,
    cancel: &std::sync::atomic::AtomicBool,
) -> Option<dragon_core::picker::PreviewSyntax> {
    let (language, Preview::Text(text)) = (language?, preview) else {
        return None;
    };
    if text.byte_len() > dragon_core::picker::PREVIEW_HIGHLIGHT_MAX_BYTES {
        return None;
    }
    let (spans, captures) = syntax.highlight_text(language, text, cancel)?;
    Some(dragon_core::picker::PreviewSyntax {
        language: std::sync::Arc::clone(language),
        captures,
        spans,
    })
}

/// Reads `path` for a preview: at most [`PREVIEW_MAX_BYTES`] (one byte
/// more tells a larger file); binary if its first KiB holds a NUL or it
/// is not UTF-8.
pub fn read_preview(path: &Path) -> Preview {
    let Ok(meta) = std::fs::metadata(path) else {
        return Preview::NotFound;
    };
    if meta.is_dir() {
        return Preview::Directory;
    }
    // By path first, so a FIFO or device is never opened (the open of a
    // FIFO waits for a writer, holding the shared picker worker).
    if !meta.is_file() {
        return Preview::NotAFile;
    }
    if meta.len() > PREVIEW_MAX_BYTES {
        return Preview::TooLarge;
    }
    // Opened without waiting on a FIFO swapped in since, and checked
    // again on the opened file.
    let file = match dragon_core::file::open_regular(path) {
        Ok((file, _)) => file,
        Err(dragon_core::file::LoadError::NotAFile) => return Preview::NotAFile,
        Err(_) => return Preview::NotFound,
    };
    let mut bytes = Vec::new();
    if file
        .take(PREVIEW_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return Preview::NotFound;
    }
    if bytes.len() as u64 > PREVIEW_MAX_BYTES {
        return Preview::TooLarge;
    }
    if bytes[..bytes.len().min(1024)].contains(&0) {
        return Preview::Binary;
    }
    match String::from_utf8(bytes) {
        Ok(s) => Preview::Text(Text::from(s)),
        Err(_) => Preview::Binary,
    }
}

/// How long a walk's files are gathered and sorted before the first are
/// listed. A walk that ends within it (some 250,000 files at the measured
/// rate) lists in the sequential walk's order; a longer one lists its
/// first part so, and the rest as the threads find it (DECISIONS 177).
const SORT_BUDGET: Duration = Duration::from_millis(200);

/// A walk under way on the thread.
struct Walking {
    job: WalkJob,
    root: PathBuf,
    entries: walk::ParallelWalk,
    /// The files gathered before the first batch, sorted; `None` before.
    sorted: Option<VecDeque<PathBuf>>,
    /// Items listed so far, and the most it lists.
    listed: usize,
    limit: usize,
}

impl Walking {
    fn start(job: WalkJob, limit: usize) -> Walking {
        let root = if job.here {
            job.root.clone()
        } else {
            walk::workspace_root(&job.root)
        };
        Walking {
            entries: walk::parallel_walker(&root, Arc::clone(&job.cancel)),
            sorted: None,
            root,
            job,
            listed: 0,
            limit,
        }
    }

    /// The files found within [`SORT_BUDGET`] (at most the limit), in the
    /// sequential walk's order: each directory by name, depth first.
    fn gather(&mut self) -> VecDeque<PathBuf> {
        let deadline = Instant::now() + SORT_BUDGET;
        let mut first = Vec::new();
        while first.len() < self.limit && !self.stopped() {
            match self.entries.next_until(deadline) {
                walk::Next::File(path) => first.push(path),
                walk::Next::Over | walk::Next::Later => break,
            }
        }
        walk::sort_as_walked(&mut first);
        first.into()
    }

    /// The next at most `max` files as items, `done` if they are the
    /// last (the walk ended or reached its limit); `None` if it was
    /// stopped.
    fn batch(&mut self, max: usize) -> Option<ItemBatch> {
        let max = max.min(self.limit - self.listed);
        let mut batch = Vec::with_capacity(max);
        let mut done = false;
        if self.sorted.is_none() {
            self.sorted = Some(self.gather());
        }
        while batch.len() < max {
            if self.job.cancel.load(Ordering::Relaxed) {
                return None;
            }
            let next = match self.sorted.as_mut().and_then(VecDeque::pop_front) {
                Some(path) => Some(path),
                None => self.entries.next(),
            };
            let Some(path) = next else {
                done = true;
                break;
            };
            {
                let label = path
                    .strip_prefix(&self.root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned();
                batch.push(PickerItem {
                    label,
                    detail: String::new(),
                    target: PickTarget::Path(path),
                });
            }
        }
        self.listed += batch.len();
        Some(ItemBatch {
            picker: self.job.picker,
            source: self.job.source,
            items: batch,
            done: done || self.listed >= self.limit,
            // The picker sees a walk's cut itself (one item past its cap).
            cut: false,
        })
    }

    fn stopped(&self) -> bool {
        self.job.cancel.load(Ordering::Relaxed)
    }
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
        // One more than a picker holds, so the picker sees the cut.
        Self::spawn_with(wake, PICKER_ITEMS_MAX + 1)
    }

    /// As [`spawn`](Self::spawn), a walk listing at most `item_limit`
    /// files.
    fn spawn_with(
        wake: impl Fn() -> bool + Send + 'static,
        item_limit: usize,
    ) -> std::io::Result<PickerWorker> {
        let shared: Shared = Arc::default();
        let worker = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("dragon-picker".to_owned())
            .spawn(move || work(&worker, &wake, item_limit))?;
        Ok(PickerWorker { shared })
    }

    fn with<T>(&self, f: impl FnOnce(&mut Slots) -> T) -> T {
        let (lock, ready) = &*self.shared;
        let out = f(&mut lock.lock().unwrap_or_else(PoisonError::into_inner));
        ready.notify_one();
        out
    }

    pub fn submit_match(&self, job: MatchJob) {
        self.with(|s| s.submit(job));
    }

    /// Starts `job`'s walk, replacing any other.
    pub fn submit_walk(&self, job: WalkJob) {
        self.with(|s| {
            s.walk_job = Some(ListJob::Walk(job));
            s.cancel.store(true, Ordering::Release);
        });
    }

    /// Starts `job`'s search, replacing any walk or search.
    pub fn submit_search(&self, job: SearchFilesJob) {
        self.with(|s| {
            s.walk_job = Some(ListJob::Search(job));
            s.cancel.store(true, Ordering::Release);
        });
    }

    /// Reads a preview, replacing one not started.
    pub fn submit_preview(&self, job: PreviewJob) {
        self.with(|s| s.submit_preview(job));
    }

    /// What is waiting, within a frame's amounts (see [`PickerTaken`]).
    pub fn take(&self) -> PickerTaken {
        self.with(Slots::take)
    }

    #[cfg(test)]
    fn pending(&self) -> usize {
        self.with(|s| s.pending)
    }
}

/// The thread: waits for work, does it, sends a wake for each result
/// stored while none is outstanding.
fn work(shared: &Shared, wake: &dyn Fn() -> bool, item_limit: usize) {
    let (lock, ready) = &**shared;
    let mut walking: Option<Listing> = None;
    // Previews are highlighted here (Stage 13e): a parser of its own, its
    // queries compiled on first use.
    let mut syntax = dragon_syntax::Syntax::new();
    loop {
        let next = {
            let mut slots = lock.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if slots.closed {
                    return;
                }
                if walking.as_ref().is_some_and(Listing::stopped) {
                    walking = None;
                }
                if let Some(w) = slots.next_work(walking.is_some()) {
                    break w;
                }
                slots = ready.wait(slots).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let store = |f: &mut dyn FnMut(&mut Slots) -> bool| {
            let send = f(&mut lock.lock().unwrap_or_else(PoisonError::into_inner));
            !send || wake()
        };
        let alive = match next {
            Work::Start(job) => {
                walking = Some(match job {
                    ListJob::Walk(job) => Listing::Files(Walking::start(job, item_limit)),
                    ListJob::Search(job) => Listing::Search(Searching::start(job)),
                });
                true
            }
            Work::Match(job) => {
                let mut done = run_match(&job);
                store(&mut |s| done.take().is_some_and(|d| s.finished(d)))
            }
            Work::Preview(job) => {
                let preview = match &job.text {
                    Some((_, text)) => Preview::Text(text.clone()),
                    None => read_preview(&job.path),
                };
                let cancel = lock
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .start_highlight();
                let (mut done, mut again) = preview_work(&mut syntax, job, preview, &cancel, false);
                store(&mut |s| {
                    if s.preview_job.is_none() {
                        s.again = again.take();
                    }
                    done.take().is_some_and(|d| s.previewed(d))
                })
            }
            Work::Highlight(job, preview) => {
                let cancel = lock
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .start_highlight();
                let (mut done, mut again) = preview_work(&mut syntax, job, preview, &cancel, true);
                store(&mut |s| {
                    if s.preview_job.is_none() {
                        s.again = again.take();
                    }
                    done.take().is_some_and(|d| s.previewed(d))
                })
            }
            Work::Batch(max) => {
                let w = walking
                    .as_mut()
                    .expect("a batch is asked only while walking");
                match w.batch(max) {
                    Some(batch) => {
                        if batch.done {
                            walking = None;
                        }
                        let mut batch = Some(batch);
                        store(&mut |s| batch.take().is_some_and(|b| s.listed(b)))
                    }
                    None => {
                        walking = None;
                        true
                    }
                }
            }
        };
        if !alive {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use dragon_core::picker::{PickTarget, PickerItem};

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
            picker: PickerId(1),
            query_generation: generation,
            items_generation: 0,
            query: query.into(),
            items: vec![items.into()],
            limit: 10,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    fn walk_job(root: &Path) -> WalkJob {
        WalkJob {
            picker: PickerId(1),
            source: 7,
            root: root.to_owned(),
            here: true,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// A tree of `n` empty files, a thousand per directory.
    fn tree(n: usize) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..n {
            let sub = dir.path().join(format!("d{:03}", i / 1000));
            if i % 1000 == 0 {
                fs::create_dir(&sub).unwrap();
            }
            File::create(sub.join(format!("f{i:06}"))).unwrap();
        }
        dir
    }

    fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !ok() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn quiet() -> PickerWorker {
        PickerWorker::spawn(|| true).unwrap()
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
    fn a_walk_yields_to_a_waiting_match() {
        let mut slots = Slots::default();
        assert!(matches!(
            slots.next_work(true),
            Some(Work::Batch(PICKER_BATCH))
        ));
        slots.submit(job("a", 1, &["a"]));
        slots.preview_job = Some(PreviewJob {
            language: None,
            text: None,
            picker: PickerId(1),
            path: "x".into(),
        });
        assert!(matches!(slots.next_work(true), Some(Work::Match(_))));
        assert!(matches!(slots.next_work(true), Some(Work::Preview(_))));
        assert!(matches!(slots.next_work(true), Some(Work::Batch(_))));
        assert!(slots.next_work(false).is_none());
    }

    #[test]
    fn a_take_is_bounded_and_keeps_the_wake_while_items_wait() {
        let mut slots = Slots::default();
        for _ in 0..10 {
            let items = vec![
                PickerItem {
                    label: String::new(),
                    detail: String::new(),
                    target: PickTarget::Command("x".into()),
                };
                PICKER_BATCH
            ];
            slots.listed(ItemBatch {
                picker: PickerId(1),
                source: 1,
                items,
                done: false,
                cut: false,
            });
        }
        let taken = slots.take();
        let n: usize = taken.items.iter().map(|b| b.items.len()).sum();
        assert_eq!(n, PICKER_TAKE_ITEMS);
        assert!(taken.more);
        assert!(!slots.wake_owed(), "the wake stays owed");
        let taken = slots.take();
        assert!(!taken.more);
        assert_eq!(slots.pending, 0);
        assert!(slots.wake_owed());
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

    /// Takes everything the worker lists until its last batch, which
    /// says it is done; nothing comes after it.
    fn collect(worker: &PickerWorker) -> Vec<PickerItem> {
        let mut items = Vec::new();
        let mut done = false;
        wait_until("the walk's end", || {
            for batch in worker.take().items {
                assert!(!done, "a batch after the last");
                assert_eq!((batch.picker, batch.source), (PickerId(1), 7));
                items.extend(batch.items);
                done = batch.done;
            }
            done
        });
        std::thread::sleep(Duration::from_millis(20));
        assert!(worker.take().items.is_empty());
        items
    }

    #[test]
    fn a_walk_lists_files_relative_to_its_root() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub/b.rs"), "").unwrap();
        let odd = dir.path().join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
        fs::write(&odd, "").unwrap();
        let worker = quiet();
        worker.submit_walk(walk_job(dir.path()));
        let items = collect(&worker);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].label, "caf\u{fffd}");
        assert_eq!(items[0].target, PickTarget::Path(odd));
        assert_eq!(items[1].label, "sub/b.rs");
    }

    /// The walk runs on several threads, but lists in the sequential
    /// walk's order (each directory by name, depth first) every time
    /// (review of the performance patch, 2026-12-03).
    #[test]
    fn a_parallel_walk_lists_in_the_sequential_walks_order() {
        let dir = tempfile::tempdir().unwrap();
        for d in ["a", "a.d", "b", "B", "c/d/e"] {
            for f in 0..40 {
                let path = dir.path().join(d).join(format!("f{f}"));
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, "").unwrap();
            }
        }
        fs::write(dir.path().join("a.txt"), "").unwrap();
        let mut want = Vec::new();
        walk::walk(dir.path(), &AtomicBool::new(false), |p| {
            want.push(PickTarget::Path(p));
            true
        });
        assert_eq!(want.len(), 201);
        for _ in 0..5 {
            let worker = quiet();
            worker.submit_walk(walk_job(dir.path()));
            let got: Vec<_> = collect(&worker).into_iter().map(|i| i.target).collect();
            assert!(got == want, "order differs");
        }
    }

    #[test]
    fn the_walk_stops_at_the_item_limit() {
        let dir = tree(10);
        let worker = PickerWorker::spawn_with(|| true, 4).unwrap();
        worker.submit_walk(walk_job(dir.path()));
        assert_eq!(collect(&worker).len(), 4);
    }

    #[test]
    fn pending_items_are_bounded_and_closing_stops_the_walk() {
        let dir = tree(100_000);
        let worker = quiet();
        let walk = walk_job(dir.path());
        let cancel = Arc::clone(&walk.cancel);
        worker.submit_walk(walk);
        // Nothing taken: the walk waits at the bound.
        wait_until("the bound", || worker.pending() == PICKER_PENDING_ITEMS);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(worker.pending(), PICKER_PENDING_ITEMS);
        // A match still runs while the walk waits.
        worker.submit_match(job("a", 1, &["a"]));
        wait_until("the match", || {
            let mut slots = worker.shared.0.lock().unwrap();
            slots.matched.take().is_some()
        });
        // Closed (the editor sets the flag): no item past what was listed.
        cancel.store(true, Ordering::Relaxed);
        let mut taken = 0;
        loop {
            let t = worker.take();
            taken += t.items.iter().map(|b| b.items.len()).sum::<usize>();
            if !t.more {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
        assert!(worker.take().items.is_empty());
        assert!(taken <= PICKER_PENDING_ITEMS + PICKER_BATCH, "{taken}");
    }

    #[test]
    fn a_search_lists_through_the_worker_and_ends() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "one\nneedle\n").unwrap();
        let worker = quiet();
        worker.submit_search(SearchFilesJob {
            picker: PickerId(1),
            source: 7,
            matcher: dragon_core::search::Matcher::new("needle").unwrap(),
            root: dir.path().to_owned(),
            open: Vec::new(),
            limit: 10,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        let items = collect(&worker);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "a:2");
    }

    #[test]
    fn previews_say_too_large_binary_missing_and_directory() {
        let dir = tempfile::tempdir().unwrap();
        let p = |name: &str| dir.path().join(name);
        fs::write(p("text"), "one\ntwo\n").unwrap();
        let big = File::create(p("big")).unwrap();
        big.set_len(PREVIEW_MAX_BYTES + 1).unwrap();
        fs::write(p("edge"), "x".repeat(PREVIEW_MAX_BYTES as usize)).unwrap();
        fs::write(p("nul"), b"ab\0cd").unwrap();
        fs::write(p("latin1"), b"caf\xe9\n").unwrap();
        match read_preview(&p("text")) {
            Preview::Text(t) => assert_eq!(t.to_string(), "one\ntwo\n"),
            other => panic!("{other:?}"),
        }
        assert_eq!(read_preview(&p("big")), Preview::TooLarge);
        assert!(matches!(read_preview(&p("edge")), Preview::Text(_)));
        assert_eq!(read_preview(&p("nul")), Preview::Binary);
        assert_eq!(read_preview(&p("latin1")), Preview::Binary);
        assert_eq!(read_preview(&p("gone")), Preview::NotFound);
        assert_eq!(read_preview(dir.path()), Preview::Directory);
        assert_eq!(read_preview(Path::new("/dev/null")), Preview::NotAFile);
    }

    #[test]
    fn a_fifo_preview_is_refused_without_opening_it() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("fifo");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        // Opening it would wait for a writer: on a thread, with a bound.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(read_preview(&fifo)).unwrap());
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5))
                .expect("the preview returned"),
            Preview::NotAFile
        );
    }

    #[test]
    fn a_preview_comes_back_with_a_wake() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        fs::write(&path, "hi\n").unwrap();
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = Arc::clone(&wakes);
        let worker = PickerWorker::spawn(move || {
            w.fetch_add(1, Ordering::SeqCst);
            true
        })
        .unwrap();
        worker.submit_preview(PreviewJob {
            language: None,
            text: None,
            picker: PickerId(3),
            path: path.clone(),
        });
        wait_until("the wake", || wakes.load(Ordering::SeqCst) == 1);
        let done = worker.take().preview.unwrap();
        assert_eq!((done.picker, done.path), (PickerId(3), path));
    }

    /// Stage 13e: a preview is highlighted in its language, here, with the
    /// real grammars; none for no language, a placeholder or a large text.
    #[test]
    fn a_preview_is_highlighted_in_its_language() {
        let mut syntax = dragon_syntax::Syntax::new();
        let rust: std::sync::Arc<str> = "rust".into();
        let text = Preview::Text(Text::from("fn main() {\n    let x = 1;\n}\n"));
        let never = std::sync::atomic::AtomicBool::new(false);
        let done = preview_syntax(&mut syntax, Some(&rust), &text, &never).expect("highlighted");
        assert_eq!(&*done.language, "rust");
        let first = done.spans.first().expect("spans");
        assert_eq!((first.start, first.end), (0, 2), "{:?}", done.spans);
        let name = &done.captures[first.capture as usize];
        assert!(name.starts_with("keyword"), "{name}");
        // Spans are sorted and disjoint, as the renderer reads them.
        assert!(done.spans.windows(2).all(|w| w[0].end <= w[1].start));
        assert!(preview_syntax(&mut syntax, None, &text, &never).is_none());
        assert!(preview_syntax(&mut syntax, Some(&rust), &Preview::Binary, &never).is_none());
        let big = "x".repeat(dragon_core::picker::PREVIEW_HIGHLIGHT_MAX_BYTES + 1);
        let big = Preview::Text(Text::from(big.as_str()));
        assert!(preview_syntax(&mut syntax, Some(&rust), &big, &never).is_none());
        let unknown: std::sync::Arc<str> = "klingon".into();
        assert!(preview_syntax(&mut syntax, Some(&unknown), &text, &never).is_none());
    }

    /// Review of 13e: newer work cuts a preview's highlighting short. The
    /// file's text is handed over at once, unhighlighted, and highlighted
    /// again after; a second cut hands nothing over twice.
    #[test]
    fn a_cut_highlight_hands_the_text_over_and_is_done_again() {
        use std::sync::atomic::AtomicBool;
        let mut syntax = dragon_syntax::Syntax::new();
        let job = PreviewJob {
            picker: PickerId(1),
            path: PathBuf::from("/w/a.rs"),
            language: Some("rust".into()),
            text: None,
        };
        let text = Preview::Text(Text::from("fn main() {}\n"));
        let cut = AtomicBool::new(true);
        let (done, again) = preview_work(&mut syntax, job.clone(), text.clone(), &cut, false);
        let done = done.expect("the text at once");
        assert_eq!(done.preview, text);
        assert!(done.syntax.is_none());
        let (job2, preview2) = again.expect("to highlight again");
        assert_eq!(
            (job2.path.as_path(), &preview2),
            (job.path.as_path(), &text)
        );
        // Cut again: nothing handed over twice, tried again.
        let (done, again) = preview_work(&mut syntax, job2.clone(), preview2.clone(), &cut, true);
        assert!(done.is_none());
        assert!(again.is_some());
        // Not cut: highlighted.
        let ok = AtomicBool::new(false);
        let (done, again) = preview_work(&mut syntax, job2, preview2, &ok, true);
        assert!(done.unwrap().syntax.is_some());
        assert!(again.is_none());
    }

    /// Newer work cancels a highlight under way; the match runs before
    /// the preview highlighted again, and a newer preview replaces it.
    #[test]
    fn newer_work_cancels_a_highlight_and_runs_first() {
        let mut slots = Slots::default();
        let flag = slots.start_highlight();
        slots.again = Some((
            PreviewJob {
                picker: PickerId(1),
                path: PathBuf::from("/w/a.rs"),
                language: Some("rust".into()),
                text: None,
            },
            Preview::Text(Text::from("x")),
        ));
        slots.submit(job("a", 1, &["a"]));
        assert!(flag.load(Ordering::Acquire), "the match cancels it");
        assert!(matches!(slots.next_work(false), Some(Work::Match(_))));
        assert!(matches!(slots.next_work(false), Some(Work::Highlight(..))));
        let flag = slots.start_highlight();
        assert!(!flag.load(Ordering::Acquire));
        slots.again = Some((
            PreviewJob {
                picker: PickerId(1),
                path: PathBuf::from("/w/a.rs"),
                language: None,
                text: None,
            },
            Preview::Binary,
        ));
        slots.submit_preview(PreviewJob {
            picker: PickerId(1),
            path: PathBuf::from("/w/b.rs"),
            language: None,
            text: None,
        });
        assert!(flag.load(Ordering::Acquire));
        assert!(slots.again.is_none(), "a newer preview replaces it");
    }
}
