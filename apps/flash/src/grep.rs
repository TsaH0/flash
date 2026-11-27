//! The global search's file search (Stage 11c-2, DECISIONS 103 decision
//! 5, after Helix 25.07.1's `global_search`): every file the file walk
//! lists under the root, read as a document is loaded (UTF-8, else
//! skipped), or an open document's text from memory, so unsaved edits are
//! found; a file holding a NUL is binary and skipped. Each matching line
//! is one result, `path:line` with the line's text.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use flash_core::picker::{OpenText, PickTarget, PickerItem, SearchFilesJob};
use flash_core::{LineCol, Text};

use crate::walk;

/// A result's line text shown at most this long (bytes, cut at a char).
const DETAIL_MAX: usize = 256;

/// A global search under way: the walk, the results found but not handed
/// over, and how many were found.
pub struct Searching {
    pub job: SearchFilesJob,
    /// Each open document's file (device, inode), by index into
    /// `job.open`: a file reached through a link to it is still searched
    /// from memory.
    open_ids: Vec<Option<(u64, u64)>>,
    entries: ignore::Walk,
    pending: VecDeque<PickerItem>,
    found: usize,
    done: bool,
}

impl Searching {
    pub fn start(job: SearchFilesJob) -> Searching {
        Searching {
            open_ids: job.open.iter().map(|o| file_id(&o.path)).collect(),
            entries: walk::walker(&job.root),
            pending: VecDeque::new(),
            found: 0,
            done: false,
            job,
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
                return None;
            }
            if let Some(item) = self.pending.pop_front() {
                out.push(item);
                continue;
            }
            if self.done || self.found >= self.job.limit {
                break;
            }
            let Some(entry) = self.entries.next() else {
                self.done = true;
                break;
            };
            if let Some(path) = walk::file_of(entry) {
                self.search_file(&path);
            }
        }
        let cut = self.found >= self.job.limit;
        let last = self.pending.is_empty() && (self.done || cut);
        Some((out, last, cut && last))
    }

    /// Searches `path` (from memory if it is open), queueing its results.
    fn search_file(&mut self, path: &Path) {
        // By path, else by the file a link names (one stat, only while
        // documents are open).
        let open = self
            .job
            .open
            .iter()
            .position(|o| o.path == path)
            .or_else(|| {
                if self.open_ids.iter().all(Option::is_none) {
                    return None;
                }
                let id = file_id(path)?;
                self.open_ids.iter().position(|o| *o == Some(id))
            });
        let open = open.map(|i| &self.job.open[i]);
        let cancel = &self.job.cancel;
        let loaded;
        let text = match open {
            Some(o) => {
                if is_binary(&o.text) {
                    return;
                }
                &o.text
            }
            // Read in chunks: a stop ends a large file's read, and a NUL
            // (binary) ends it early.
            None => match flash_core::file::read_text(path, &mut |chunk| {
                !cancel.load(Ordering::Relaxed) && !chunk.contains(&0)
            }) {
                Ok(t) => {
                    loaded = t;
                    &loaded
                }
                Err(_) => return,
            },
        };
        let lines = self
            .job
            .matcher
            .matching_lines(text, self.job.limit - self.found, &mut || {
                cancel.load(Ordering::Relaxed)
            });
        self.found += lines.len();
        let shown = path
            .strip_prefix(&self.job.root)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned();
        for (line, content) in lines {
            self.pending
                .push_back(result(path, &shown, text, open, line, content));
        }
    }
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
        .any(|chunk| chunk.contains(&0))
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
        let (found, cut) = run(job(dir.path(), "needle", vec![], 100));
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
