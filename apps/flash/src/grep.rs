//! The global search's file search (Stage 11c-2, DECISIONS 103 decision
//! 5, after Helix 25.07.1's `global_search`): walks and searches files in
//! parallel across `ignore`'s worker threads directly on reusable raw byte
//! buffers (no rope construction per file), while searching open documents
//! from memory so unsaved edits are found; a file holding a NUL is binary
//! and skipped. Each matching line is one result, `path:line` with the
//! line's text.

use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};

use flash_core::picker::{OpenText, PickTarget, PickerItem, SearchFilesJob};
use flash_core::{LineCol, Text};
use ignore::types::TypesBuilder;
use ignore::{WalkBuilder, WalkState};

use crate::walk;

/// A result's line text shown at most this long (bytes, cut at a char).
const DETAIL_MAX: usize = 256;

/// Directories that mark a workspace root, and are never listed.
const VCS_DIRS: [&str; 5] = [".git", ".pijul", ".jj", ".hg", ".svn"];

/// Archives the editor does not open (Helix's `compressed` type).
const COMPRESSED: &str = "*.{zip,gz,bz2,zst,lzo,sz,tgz,tbz2,lz,lz4,lzma,lzo,z,Z,xz,7z,rar,cab}";

/// A global search under way: parallel worker threads stream matching
/// [`PickerItem`]s over a bounded channel.
pub struct Searching {
    pub job: SearchFilesJob,
    rx: mpsc::Receiver<PickerItem>,
    stop: Arc<AtomicBool>,
    pending: VecDeque<PickerItem>,
    found: usize,
    done: bool,
}

impl Drop for Searching {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Searching {
    pub fn start(job: SearchFilesJob) -> Searching {
        let open_ids: Arc<Vec<Option<(u64, u64)>>> =
            Arc::new(job.open.iter().map(|o| file_id(&o.path)).collect());
        let open_docs: Arc<Vec<OpenText>> = Arc::new(job.open.clone());
        let root = job.root.clone();
        let absolute = root.canonicalize().unwrap_or_else(|_| root.clone());
        let matcher = job.matcher.clone();
        let cancel = Arc::clone(&job.cancel);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let limit = job.limit;
        let total_found = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = mpsc::sync_channel::<PickerItem>(1_024);

        let _ = std::thread::Builder::new()
            .name("flash-grep".into())
            .spawn(move || {
                let mut types = TypesBuilder::new();
                types
                    .add("compressed", COMPRESSED)
                    .expect("the compressed type is valid");
                types.negate("all");
                let types = types.build().expect("the excluded types build");
                let walker = WalkBuilder::new(&root)
                    .hidden(true)
                    .parents(true)
                    .ignore(true)
                    .follow_links(true)
                    .git_ignore(true)
                    .git_global(true)
                    .git_exclude(true)
                    .filter_entry(move |entry| {
                        if entry.depth() == 0 {
                            return true;
                        }
                        if entry
                            .file_name()
                            .to_str()
                            .is_some_and(|name| VCS_DIRS.contains(&name))
                        {
                            return false;
                        }
                        if entry.path_is_symlink() {
                            return entry
                                .path()
                                .canonicalize()
                                .is_ok_and(|path| !path.starts_with(&absolute));
                        }
                        true
                    })
                    .types(types)
                    .build_parallel();

                walker.run(|| {
                    let tx = tx.clone();
                    let root = root.clone();
                    let open_docs = Arc::clone(&open_docs);
                    let open_ids = Arc::clone(&open_ids);
                    let matcher = matcher.clone();
                    let cancel = Arc::clone(&cancel);
                    let stop = Arc::clone(&stop_bg);
                    let total_found = Arc::clone(&total_found);
                    let mut buf: Vec<u8> = Vec::with_capacity(64 << 10);

                    Box::new(move |entry| {
                        if cancel.load(Ordering::Relaxed)
                            || stop.load(Ordering::Relaxed)
                            || total_found.load(Ordering::Relaxed) >= limit
                        {
                            return WalkState::Quit;
                        }
                        let Some(path) = walk::file_of(entry) else {
                            return WalkState::Continue;
                        };
                        let remaining = limit.saturating_sub(total_found.load(Ordering::Relaxed));
                        if remaining == 0 {
                            return WalkState::Quit;
                        }
                        let is_stopped =
                            || cancel.load(Ordering::Relaxed) || stop.load(Ordering::Relaxed);
                        let open_idx =
                            open_docs.iter().position(|o| o.path == path).or_else(|| {
                                if open_ids.iter().all(Option::is_none) {
                                    return None;
                                }
                                let id = file_id(&path)?;
                                open_ids.iter().position(|o| *o == Some(id))
                            });
                        let shown = path
                            .strip_prefix(&root)
                            .unwrap_or(&path)
                            .to_string_lossy()
                            .into_owned();

                        if let Some(i) = open_idx {
                            let o = &open_docs[i];
                            if is_binary(&o.text) {
                                return WalkState::Continue;
                            }
                            let lines =
                                matcher.matching_lines(&o.text, remaining, &mut || is_stopped());
                            for (line, content) in lines {
                                if total_found.fetch_add(1, Ordering::Relaxed) >= limit {
                                    return WalkState::Quit;
                                }
                                let item = result(&path, &shown, &o.text, Some(o), line, content);
                                if tx.send(item).is_err() {
                                    return WalkState::Quit;
                                }
                            }
                            return WalkState::Continue;
                        }

                        // Non-open file: read directly into reusable thread-local byte
                        // buffer (checking for NUL bytes via SIMD memchr) and scan
                        // without building a Text rope.
                        buf.clear();
                        let Ok((mut file, _)) = flash_core::file::open_regular(&path) else {
                            return WalkState::Continue;
                        };
                        let mut chunk = [0u8; 64 << 10];
                        loop {
                            if is_stopped() {
                                return WalkState::Quit;
                            }
                            match file.read(&mut chunk) {
                                Ok(0) => break,
                                Ok(n) => {
                                    if memchr::memchr(0, &chunk[..n]).is_some() {
                                        return WalkState::Continue;
                                    }
                                    buf.extend_from_slice(&chunk[..n]);
                                }
                                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                                Err(_) => return WalkState::Continue,
                            }
                        }
                        if std::str::from_utf8(&buf).is_err() {
                            return WalkState::Continue;
                        }
                        // A loaded document's text has no BOM: neither
                        // does what is searched (`^` matches line 1).
                        let body = buf.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&buf);
                        let lines =
                            matcher.matching_lines_bytes(body, remaining, &mut || is_stopped());
                        for (line, content) in lines {
                            if total_found.fetch_add(1, Ordering::Relaxed) >= limit {
                                return WalkState::Quit;
                            }
                            let line_str = std::str::from_utf8(&body[content]).unwrap_or("");
                            let item = result_str(&path, &shown, line, line_str);
                            if tx.send(item).is_err() {
                                return WalkState::Quit;
                            }
                        }
                        WalkState::Continue
                    })
                });
            });

        Searching {
            job,
            rx,
            stop,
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
                self.stop.store(true, Ordering::Relaxed);
                return None;
            }
            if let Some(item) = self.pending.pop_front() {
                out.push(item);
                continue;
            }
            if self.done || self.found >= self.job.limit {
                break;
            }
            match self.rx.recv() {
                Ok(item) => {
                    self.found += 1;
                    out.push(item);
                }
                Err(_) => {
                    self.done = true;
                    break;
                }
            }
        }
        let cut = self.found >= self.job.limit;
        if cut {
            self.stop.store(true, Ordering::Relaxed);
        }
        let last = self.pending.is_empty() && (self.done || cut);
        Some((out, last, cut && last))
    }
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

    use flash_core::DocumentId;
    use flash_core::picker::PickerId;
    use flash_core::search::{Matcher, smart_case};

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
        let (mut found, cut) = run(job(dir.path(), "needle", vec![], 100));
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
        found.sort();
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
            revision: flash_core::Revision::ZERO,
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
            } => assert_eq!((*r, range.clone()), (flash_core::Revision::ZERO, 0..15)),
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
            revision: flash_core::Revision::ZERO,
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

    #[test]
    fn the_search_stops_at_its_limit_and_when_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "x\nx\nx\n").unwrap();
        fs::write(dir.path().join("b"), "x\nx\n").unwrap();
        let (found, cut) = run(job(dir.path(), "x", vec![], 4));
        assert_eq!(found.len(), 4);
        assert!(cut);
        let j = job(dir.path(), "x", vec![], 100);
        j.cancel.store(true, Ordering::Relaxed);
        assert!(Searching::start(j).batch(10).is_none());
    }
}
