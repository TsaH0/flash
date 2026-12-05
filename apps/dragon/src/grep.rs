//! The global search's file search (Stage 11c-2, DECISIONS 103 decision
//! 5, after Helix 25.07.1's `global_search`): every file the file walk
//! lists under the root, in its order; open documents searched from
//! memory, so unsaved edits are found; other files read as raw bytes
//! (UTF-8, else skipped), with no rope built. A file holding a NUL is
//! binary and skipped. Each matching line is one result, `path:line` with
//! the line's text.
//!
//! The walk and the search run on several threads (the performance
//! patch), but the results are handed over in the sequential walk's order:
//! the parallel walk's files are sorted into it first, and each chunk's
//! results wait until every earlier chunk's are in. A search so lists the
//! same results in the same order every time, and a cut at the limit keeps
//! the first ones (DECISIONS 177). The first result comes once the walk is
//! done (some 100 ms for 84,000 files).

use std::collections::{BTreeMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::time::Duration;

use dragon_core::picker::{OpenText, PickTarget, PickerItem, SearchFilesJob};
use dragon_core::search::Matcher;
use dragon_core::{LineCol, Text};

use crate::walk;

/// A result's line text shown at most this long (bytes, cut at a char).
const DETAIL_MAX: usize = 256;

/// Files a searching thread takes at once: small, so one large file holds
/// back few others.
const CHUNK: usize = 4;

/// Results found but waiting for an earlier chunk's, at most: past it no
/// new chunk is handed out until some are handed over.
const MAX_WAITING: usize = 65_536;

/// Searching threads at most.
const MAX_THREADS: usize = 12;

/// What the walk, the searching threads and [`Searching`] share.
struct Shared {
    /// Set when [`Searching`] is dropped or reached its limit.
    stop: AtomicBool,
    /// The job's own flag (a newer query, the picker closed).
    cancel: Arc<AtomicBool>,
    /// Results sent but not handed over yet.
    waiting: Mutex<usize>,
    moved: Condvar,
}

impl Shared {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.cancel.load(Ordering::Relaxed)
    }

    /// Waits until fewer than [`MAX_WAITING`] results wait; `false` if
    /// stopped.
    fn wait_for_room(&self) -> bool {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        while *waiting >= MAX_WAITING {
            if self.stopped() {
                return false;
            }
            // A timeout too: the job's cancel flag is set without a notify.
            waiting = self
                .moved
                .wait_timeout(waiting, Duration::from_millis(20))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        !self.stopped()
    }

    fn sent(&self, n: usize) {
        *self.waiting.lock().unwrap_or_else(PoisonError::into_inner) += n;
    }

    fn handed(&self, n: usize) {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        *waiting = waiting.saturating_sub(n);
        self.moved.notify_all();
    }

    fn halt(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.moved.notify_all();
    }
}

/// What every searching thread reads.
struct Context {
    root: PathBuf,
    matcher: Matcher,
    open: Vec<OpenText>,
    /// Each open document's file (device, inode), by index into `open`: a
    /// file reached through a link to it is still searched from memory.
    open_ids: Vec<Option<(u64, u64)>>,
    limit: usize,
}

/// A global search under way: the walk numbers chunks of files, threads
/// search them, and the results wait here until every earlier chunk's are
/// in.
pub struct Searching {
    pub job: SearchFilesJob,
    shared: Arc<Shared>,
    rx: mpsc::Receiver<(usize, Vec<PickerItem>)>,
    /// Chunks' results that came before an earlier chunk's, by number.
    early: BTreeMap<usize, Vec<PickerItem>>,
    /// The number of the next chunk to hand over.
    next: usize,
    pending: VecDeque<PickerItem>,
    found: usize,
    done: bool,
}

impl Drop for Searching {
    fn drop(&mut self) {
        self.shared.halt();
    }
}

impl Searching {
    pub fn start(job: SearchFilesJob) -> Searching {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            cancel: Arc::clone(&job.cancel),
            waiting: Mutex::new(0),
            moved: Condvar::new(),
        });
        let ctx = Arc::new(Context {
            root: job.root.clone(),
            matcher: job.matcher.clone(),
            open_ids: job.open.iter().map(|o| file_id(&o.path)).collect(),
            open: job.open.clone(),
            limit: job.limit,
        });
        let threads = std::thread::available_parallelism()
            .map_or(4, std::num::NonZeroUsize::get)
            .clamp(1, MAX_THREADS);
        let (files_tx, files_rx) = mpsc::sync_channel::<(usize, Vec<PathBuf>)>(threads * 2);
        let files_rx = Arc::new(Mutex::new(files_rx));
        let (tx, rx) = mpsc::channel();
        for _ in 0..threads {
            let files_rx = Arc::clone(&files_rx);
            let tx = tx.clone();
            let ctx = Arc::clone(&ctx);
            let shared = Arc::clone(&shared);
            let _ = std::thread::Builder::new()
                .name("dragon-grep".into())
                .spawn(move || search_files(&files_rx, &tx, &ctx, &shared));
        }
        drop(tx);
        let feed = Arc::clone(&shared);
        let root = job.root.clone();
        let _ = std::thread::Builder::new()
            .name("dragon-grep-walk".into())
            .spawn(move || {
                let mut files = Vec::new();
                for path in walk::parallel_walker(&root, Arc::clone(&feed.cancel)) {
                    if feed.stopped() {
                        return;
                    }
                    files.push(path);
                }
                walk::sort_as_walked(&mut files);
                let mut files = files.into_iter().peekable();
                let mut index = 0;
                while files.peek().is_some() {
                    let chunk: Vec<PathBuf> = files.by_ref().take(CHUNK).collect();
                    if !feed.wait_for_room() || files_tx.send((index, chunk)).is_err() {
                        return;
                    }
                    index += 1;
                }
                // Dropping `files_tx` ends the threads once they are done.
            });
        Searching {
            job,
            shared,
            rx,
            early: BTreeMap::new(),
            next: 0,
            pending: VecDeque::new(),
            found: 0,
            done: false,
        }
    }

    pub fn stopped(&self) -> bool {
        self.job.cancel.load(Ordering::Relaxed)
    }

    /// The next at most `max` results, and whether they are the last
    /// (the walk ended, or the limit was reached: then the second flag);
    /// `None` if the search was stopped.
    pub fn batch(&mut self, max: usize) -> Option<(Vec<PickerItem>, bool, bool)> {
        let mut out = Vec::with_capacity(max.min(1_024));
        while out.len() < max {
            if self.stopped() {
                self.shared.halt();
                return None;
            }
            if let Some(item) = self.pending.pop_front() {
                out.push(item);
                continue;
            }
            if self.done || self.found >= self.job.limit {
                break;
            }
            if let Some(items) = self.early.remove(&self.next) {
                self.hand_over(items);
                continue;
            }
            match self.rx.recv() {
                Ok((index, items)) => {
                    self.early.insert(index, items);
                }
                // Every thread ended: what is left (a chunk missing only if
                // a thread died) goes in order.
                Err(_) => {
                    for items in std::mem::take(&mut self.early).into_values() {
                        self.hand_over(items);
                    }
                    self.done = true;
                }
            }
        }
        let cut = self.found >= self.job.limit;
        if cut {
            self.shared.halt();
        }
        let last = self.pending.is_empty() && (self.done || cut);
        Some((out, last, cut && last))
    }

    /// The next chunk's results, up to the limit.
    fn hand_over(&mut self, mut items: Vec<PickerItem>) {
        self.next += 1;
        self.shared.handed(items.len());
        items.truncate(self.job.limit.saturating_sub(self.found));
        self.found += items.len();
        self.pending.extend(items);
    }
}

/// A searching thread: takes numbered chunks until there are none, and
/// sends each one's results, in its files' order (none too, so no number
/// is missing).
fn search_files(
    files: &Mutex<mpsc::Receiver<(usize, Vec<PathBuf>)>>,
    tx: &mpsc::Sender<(usize, Vec<PickerItem>)>,
    ctx: &Context,
    shared: &Shared,
) {
    let mut buf: Vec<u8> = Vec::with_capacity(64 << 10);
    loop {
        let next = files.lock().unwrap_or_else(PoisonError::into_inner).recv();
        let Ok((index, paths)) = next else {
            return;
        };
        let mut items = Vec::new();
        for path in paths {
            if shared.stopped() {
                return;
            }
            items.extend(search_file(&path, ctx, shared, &mut buf));
        }
        shared.sent(items.len());
        if tx.send((index, items)).is_err() {
            return;
        }
    }
}

/// One file's results: from memory if it is open, else from disk.
fn search_file(path: &Path, ctx: &Context, shared: &Shared, buf: &mut Vec<u8>) -> Vec<PickerItem> {
    let mut stopped = || shared.stopped();
    let shown = path
        .strip_prefix(&ctx.root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned();
    let open = ctx.open.iter().position(|o| o.path == path).or_else(|| {
        if ctx.open_ids.iter().all(Option::is_none) {
            return None;
        }
        let id = file_id(path)?;
        ctx.open_ids.iter().position(|o| *o == Some(id))
    });
    if let Some(i) = open {
        let o = &ctx.open[i];
        if is_binary(&o.text) {
            return Vec::new();
        }
        return ctx
            .matcher
            .matching_lines(&o.text, ctx.limit, &mut stopped)
            .into_iter()
            .map(|(line, content)| result(path, &shown, &o.text, Some(o), line, content))
            .collect();
    }
    // Read into the thread's buffer (a NUL found with memchr makes it
    // binary) and searched as bytes, with no rope built.
    buf.clear();
    let Ok((mut file, _)) = dragon_core::file::open_regular(path) else {
        return Vec::new();
    };
    let mut chunk = [0u8; 64 << 10];
    loop {
        if stopped() {
            return Vec::new();
        }
        match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if memchr::memchr(0, &chunk[..n]).is_some() {
                    return Vec::new();
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Vec::new(),
        }
    }
    if std::str::from_utf8(buf).is_err() {
        return Vec::new();
    }
    // A loaded document's text has no BOM: neither does what is searched
    // (`^` matches line 1).
    let body = buf.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(buf);
    ctx.matcher
        .matching_lines_bytes(body, ctx.limit, &mut stopped)
        .into_iter()
        .map(|(line, content)| {
            let text = std::str::from_utf8(&body[content]).unwrap_or("");
            result_str(path, &shown, line, text)
        })
        .collect()
}

/// A result's line text from a UTF-8 slice: trimmed, at most [`DETAIL_MAX`]
/// bytes (cut at a char).
fn detail_str(line: &str) -> String {
    let trimmed = line.trim_start();
    let capped = if trimmed.len() > DETAIL_MAX {
        let mut end = DETAIL_MAX;
        while !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        &trimmed[..end]
    } else {
        trimmed
    };
    capped.trim_end().to_owned()
}

/// A result's line text: `content` trimmed, at most [`DETAIL_MAX`] bytes
/// (cut at a char). Copies at most that much past leading whitespace, so a
/// match on a long minified line does not copy the line.
fn detail(text: &Text, content: std::ops::Range<usize>) -> String {
    let mut out = String::new();
    let Ok(slice) = text.slice(content) else {
        return out;
    };
    let mut started = false;
    for chunk in slice.chunks() {
        let chunk = if started { chunk } else { chunk.trim_start() };
        if chunk.is_empty() {
            continue;
        }
        started = true;
        let room = DETAIL_MAX - out.len();
        if chunk.len() >= room {
            let mut end = room;
            while !chunk.is_char_boundary(end) {
                end -= 1;
            }
            out.push_str(&chunk[..end]);
            break;
        }
        out.push_str(chunk);
    }
    // Trailing whitespace goes, also before a cut at the cap.
    let kept = out.trim_end().len();
    out.truncate(kept);
    out
}

/// The file `path` names, links followed: its device and inode.
fn file_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

/// Whether `text` holds a NUL (Helix's `BinaryDetection::quit(b'\0')`).
fn is_binary(text: &Text) -> bool {
    text.byte_chunks(0..text.byte_len())
        .any(|chunk| memchr::memchr(0, chunk).is_some())
}

fn result_str(path: &Path, shown: &str, line: usize, content: &str) -> PickerItem {
    PickerItem {
        label: format!("{shown}:{}", line + 1),
        detail: detail_str(content),
        target: PickTarget::Place {
            path: PathBuf::from(path),
            open: None,
            range: 0..0,
            line_col: Some(LineCol {
                line: u32::try_from(line + 1).unwrap_or(u32::MAX),
                col: None,
            }),
        },
    }
}

/// The result for line `line` (its content `content`) of `path`: in an
/// open document, a place converted against its revision (the whole line
/// with its break, as Helix selects); else the line, converted once the
/// file is loaded.
fn result(
    path: &Path,
    shown: &str,
    text: &Text,
    open: Option<&OpenText>,
    line: usize,
    content: std::ops::Range<usize>,
) -> PickerItem {
    let detail = detail(text, content);
    let target = match open {
        Some(o) => PickTarget::Place {
            path: PathBuf::from(path),
            open: Some((o.doc, o.revision)),
            range: text.line_range_with_terminator(line).unwrap_or(0..0),
            line_col: None,
        },
        None => PickTarget::Place {
            path: PathBuf::from(path),
            open: None,
            range: 0..0,
            line_col: Some(LineCol {
                line: u32::try_from(line + 1).unwrap_or(u32::MAX),
                col: None,
            }),
        },
    };
    PickerItem {
        label: format!("{shown}:{}", line + 1),
        detail,
        target,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use dragon_core::DocumentId;
    use dragon_core::picker::PickerId;
    use dragon_core::search::{Matcher, smart_case};

    use super::*;

    fn job(root: &Path, pattern: &str, open: Vec<OpenText>, limit: usize) -> SearchFilesJob {
        SearchFilesJob {
            picker: PickerId(1),
            source: 1,
            matcher: Matcher::new(&smart_case(pattern)).unwrap(),
            root: root.to_owned(),
            open,
            limit,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Every result's label and detail, and the last batch's cut flag.
    fn run(job: SearchFilesJob) -> (Vec<(String, String)>, bool) {
        let mut s = Searching::start(job);
        let mut out = Vec::new();
        loop {
            let (items, last, cut) = s.batch(2).expect("not stopped");
            out.extend(items.into_iter().map(|i| (i.label, i.detail)));
            if last {
                return (out, cut);
            }
        }
    }

    fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect()
    }

    #[test]
    fn files_are_searched_line_by_line_in_walk_order() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("b.txt"),
            "Needle here\nnone\n  needle twice needle\n",
        )
        .unwrap();
        fs::create_dir(dir.path().join("a")).unwrap();
        fs::write(dir.path().join("a/x.txt"), "needle\n").unwrap();
        let (found, cut) = run(job(dir.path(), "needle", vec![], 100));
        let b_lines: Vec<_> = found
            .iter()
            .filter(|(k, _)| k.starts_with("b.txt:"))
            .cloned()
            .collect();
        assert_eq!(
            b_lines,
            pairs(&[
                ("b.txt:1", "Needle here"),
                ("b.txt:3", "needle twice needle")
            ])
        );
        assert_eq!(
            found,
            pairs(&[
                ("a/x.txt:1", "needle"),
                ("b.txt:1", "Needle here"),
                ("b.txt:3", "needle twice needle"),
            ])
        );
        assert!(!cut);
    }

    #[test]
    fn open_documents_are_searched_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "old line\n").unwrap();
        let open = OpenText {
            path: path.clone(),
            doc: DocumentId::default(),
            revision: dragon_core::Revision::ZERO,
            text: Text::from("unsaved needle\n"),
        };
        let mut s = Searching::start(job(dir.path(), "needle", vec![open], 100));
        let (items, last, _) = s.batch(10).unwrap();
        assert!(last);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].detail, "unsaved needle");
        // Converted against the open document, the whole line selected.
        match &items[0].target {
            PickTarget::Place {
                open: Some((_, r)),
                range,
                ..
            } => assert_eq!((*r, range.clone()), (dragon_core::Revision::ZERO, 0..15)),
            other => panic!("{other:?}"),
        }
        assert!(
            run(job(dir.path(), "old", vec![s.job.open[0].clone()], 100))
                .0
                .is_empty()
        );
    }

    #[test]
    fn an_open_document_reached_through_a_link_is_searched_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("a.txt"), "on disk\n").unwrap();
        let root = dir.path().join("search");
        fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(real.join("a.txt"), root.join("alias.txt")).unwrap();
        // Open by its real path, edited, not saved.
        let open = OpenText {
            path: real.join("a.txt"),
            doc: DocumentId::default(),
            revision: dragon_core::Revision::ZERO,
            text: Text::from("unsaved needle\n"),
        };
        let (found, _) = run(job(&root, "needle", vec![open.clone()], 100));
        assert_eq!(found, pairs(&[("alias.txt:1", "unsaved needle")]));
        assert!(run(job(&root, "disk", vec![open], 100)).0.is_empty());
    }

    #[test]
    fn binary_and_non_utf8_files_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("bin"), b"needle\0rest\n").unwrap();
        fs::write(dir.path().join("latin1"), b"needle caf\xe9\n").unwrap();
        fs::write(dir.path().join("text"), "needle\n").unwrap();
        let (found, _) = run(job(dir.path(), "needle", vec![], 100));
        assert_eq!(found, pairs(&[("text:1", "needle")]));
    }

    #[test]
    fn a_nul_past_the_first_read_still_makes_a_file_binary() {
        let dir = tempfile::tempdir().unwrap();
        let mut bytes = b"needle\n".to_vec();
        bytes.extend(std::iter::repeat_n(b'a', 200 << 10));
        bytes.extend(b"\0\n");
        fs::write(dir.path().join("late-nul"), bytes).unwrap();
        fs::write(dir.path().join("text"), "needle\n").unwrap();
        let (found, _) = run(job(dir.path(), "needle", vec![], 100));
        assert_eq!(found, pairs(&[("text:1", "needle")]));
    }

    #[test]
    fn a_detail_is_the_trimmed_line_cut_at_the_cap() {
        // The whole-line copy it replaces, as the reference.
        fn reference(line: &str) -> String {
            let s = line.trim();
            let mut end = s.len().min(DETAIL_MAX);
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            s[..end].trim_end().to_owned()
        }
        let long_indent = format!("{}x = 1;  ", " ".repeat(5_000));
        let minified = format!("  {}", "é".repeat(100_000));
        let cut_in_space = format!("{} {}", "a".repeat(DETAIL_MAX - 1), "b".repeat(10));
        for line in [
            "",
            "   ",
            "  hi  ",
            "plain",
            &long_indent,
            &minified,
            &cut_in_space,
        ] {
            let text = Text::from(format!("first\n{line}\nlast\n"));
            let range = text.line_range(1).unwrap();
            assert_eq!(detail(&text, range), reference(line), "{line:.40?}");
        }
    }

    /// Files are searched in parallel, but results come in the walk's
    /// order (path, then line) every time, and a cut keeps the first ones
    /// in that order (review of the performance patch, 2026-12-03).
    #[test]
    fn many_files_come_in_walk_order_and_the_cut_keeps_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let mut want = Vec::new();
        for d in 0..10 {
            let sub = dir.path().join(format!("d{d}"));
            fs::create_dir(&sub).unwrap();
            for f in 0..20 {
                // Uneven sizes, so threads finish files out of order.
                let lines = 1 + (d * 7 + f * 13) % 40;
                let text: String = (1..=lines).map(|l| format!("x {l}\n")).collect();
                fs::write(sub.join(format!("f{f:02}.txt")), text).unwrap();
                for l in 1..=lines {
                    want.push((format!("d{d}/f{f:02}.txt:{l}"), format!("x {l}")));
                }
            }
        }
        for _ in 0..5 {
            let (found, cut) = run(job(dir.path(), "x", vec![], 100_000));
            assert!(!cut);
            assert!(found == want, "order differs");
            let (found, cut) = run(job(dir.path(), "x", vec![], 500));
            assert!(cut);
            assert!(found[..] == want[..500], "the cut kept other results");
        }
    }

    /// More results than may wait for an earlier chunk's: the feed waits
    /// for room, and nothing is lost or reordered.
    #[test]
    fn more_results_than_may_wait_are_neither_lost_nor_reordered() {
        let dir = tempfile::tempdir().unwrap();
        let per_file = 2_000;
        let files = MAX_WAITING / per_file + 8;
        let text: String = (1..=per_file).map(|l| format!("x{l}\n")).collect();
        for f in 0..files {
            fs::write(dir.path().join(format!("f{f:03}")), &text).unwrap();
        }
        let (found, cut) = run(job(dir.path(), "x", vec![], usize::MAX));
        assert!(!cut);
        assert_eq!(found.len(), files * per_file);
        let want = (0..files).flat_map(|f| (1..=per_file).map(move |l| format!("f{f:03}:{l}")));
        assert!(
            found.iter().map(|(l, _)| l.clone()).eq(want),
            "order differs"
        );
    }

    #[test]
    fn the_search_stops_at_its_limit_and_when_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "x\nx\nx\n").unwrap();
        fs::write(dir.path().join("b"), "x\nx\n").unwrap();
        let (found, cut) = run(job(dir.path(), "x", vec![], 4));
        let labels: Vec<&str> = found.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, ["a:1", "a:2", "a:3", "b:1"]);
        assert!(cut);
        let j = job(dir.path(), "x", vec![], 100);
        j.cancel.store(true, Ordering::Relaxed);
        assert!(Searching::start(j).batch(10).is_none());
    }
}
