//! Reloading a document from its file (Stage 14a; Emacs's
//! `revert-buffer`): `reload` and `reload-force` for the focused document
//! or the one at the argument's path, `reload-all` for every unmodified
//! file document. An agent or another program changed the file; the
//! buffer takes its text.
//!
//! The new text goes in as one undoable edit of the part that differs
//! (the common start and end kept), so cursors, marks and diagnostics
//! outside it stay where they were, and `u` brings the old text back. The
//! document is then unmodified at the file's new disk state. A document
//! with unsaved changes is reloaded only by `reload-force`.

use std::path::{Path, PathBuf};

use super::{DocumentId, Editor, Effects, Request};
use crate::file::{LoadError, Loaded};
use crate::{ChangeSet, Transaction};

/// The bytes `a` and `b` share at their start, then at their end (not
/// overlapping the start), each on a character boundary of both.
fn common_ends(a: &str, b: &str) -> (usize, usize) {
    let mut pre = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    while !(a.is_char_boundary(pre) && b.is_char_boundary(pre)) {
        pre -= 1;
    }
    let most = a.len().min(b.len()) - pre;
    let mut suf = a
        .bytes()
        .rev()
        .zip(b.bytes().rev())
        .take(most)
        .take_while(|(x, y)| x == y)
        .count();
    while !(a.is_char_boundary(a.len() - suf) && b.is_char_boundary(b.len() - suf)) {
        suf -= 1;
    }
    (pre, suf)
}

impl Editor {
    /// Asks the frontend to read `doc`'s file again. With `force`, a
    /// document with unsaved changes is reloaded too.
    pub(crate) fn request_reload(&mut self, doc: DocumentId, force: bool) -> Effects {
        let Some(d) = self.documents.get(doc) else {
            return Effects::default();
        };
        let Some(path) = d.path().map(Path::to_path_buf) else {
            return self.notify("this buffer has no file to reload");
        };
        if d.is_modified() && !force {
            return self.notify(format_args!(
                "{} has unsaved changes; reload-force discards them",
                path.display()
            ));
        }
        self.request(Request::Reload { doc, path, force });
        Effects {
            requests: true,
            ..Effects::default()
        }
    }

    /// The document `reload` acts on: the one at `arg`'s path if given,
    /// else the focused one.
    pub(crate) fn reload_target(&self, arg: Option<&str>) -> Result<DocumentId, String> {
        match arg.filter(|a| !a.is_empty()) {
            Some(path) => self
                .document_at(&PathBuf::from(path))
                .ok_or_else(|| format!("{path} is not open")),
            None => self
                .focus
                .and_then(|v| self.views.get(v))
                .map(|v| v.doc)
                .ok_or_else(|| "no document".to_owned()),
        }
    }

    /// `reload-all`: every document with a file and no unsaved changes;
    /// how many were asked for is said.
    pub(crate) fn reload_all(&mut self) -> Effects {
        let docs: Vec<DocumentId> = self
            .documents
            .iter()
            .filter(|(_, d)| d.path().is_some() && !d.is_modified() && !d.is_read_only())
            .map(|(id, _)| id)
            .collect();
        let mut fx = Effects::default();
        for &doc in &docs {
            fx = fx.or(self.request_reload(doc, false));
        }
        fx.or(self.notify(format_args!("reloading {} documents", docs.len())))
    }

    /// The outcome of a [`Request::Reload`] of `doc`: its text replaced by
    /// the file's as one undoable edit of what differs, then marked saved
    /// at the file's disk state. A document edited since the request is
    /// left alone unless `force`.
    pub fn reloaded(
        &mut self,
        doc: DocumentId,
        path: PathBuf,
        force: bool,
        result: Result<Loaded, LoadError>,
    ) -> Effects {
        let Some(d) = self.documents.get(doc) else {
            return Effects::default();
        };
        let name = path.display().to_string();
        let loaded = match result {
            Ok(l) => l,
            Err(e) => return self.notify(format_args!("{name}: {e}")),
        };
        // A `:cd` asked after the reload anchored the document's path; the
        // reply still names it relative to the directory it was read from,
        // which is still `working_dir` (the worker runs jobs in order).
        let same_file = d.path() == Some(path.as_path())
            || (path.is_relative()
                && self.working_dir.as_deref().is_some_and(|base| {
                    d.path() == Some(base.join(&path).components().collect::<PathBuf>().as_path())
                }));
        if !same_file {
            return Effects::default();
        }
        if d.is_modified() && !force {
            return self.notify(format_args!(
                "{name} has unsaved changes; reload-force discards them"
            ));
        }
        let old = d.text().to_string();
        let new = loaded.text.to_string();
        let view = self
            .views
            .iter()
            .find(|(_, v)| v.doc == doc)
            .map(|(id, _)| id);
        let mut fx = Effects::default();
        if old != new {
            // A document opened with no view (`Editor::open`) gets one, not
            // shown, to commit through: the edit needs a view's history.
            let view = match view {
                Some(v) => v,
                None => match self.new_view(doc) {
                    Ok(v) => v,
                    Err(e) => return self.notify(format_args!("{name}: {e}")),
                },
            };
            let (pre, suf) = common_ends(&old, &new);
            let changes = ChangeSet::from_edits(
                old.len(),
                [(pre..old.len() - suf, &new[pre..new.len() - suf])],
            );
            let txn = match changes {
                Ok(c) => Transaction::new(c, None),
                Err(e) => return self.notify(format_args!("{name}: {e}")),
            };
            match self.commit(view, txn) {
                Ok(_) => {
                    fx = Effects {
                        text: true,
                        selection: true,
                        scroll: true,
                        ..Effects::default()
                    };
                }
                Err(e) => {
                    let why = match e {
                        super::EditorError::Commit(c) => self.commit_error_text(view, &c),
                        other => other.to_string(),
                    };
                    return self.notify(format_args!("{name}: {why}"));
                }
            }
        }
        if let Some(d) = self.documents.get_mut(doc) {
            d.mark_saved(path, loaded.disk);
            d.set_file_format(loaded.bom, loaded.line_ending);
        }
        fx.or(self.notify(format_args!("reloaded {name}")))
    }
}

#[cfg(test)]
mod tests {
    use super::common_ends;
    use crate::editor::{Context, Editor, Request};
    use crate::file::{DiskState, Loaded};
    use crate::{LineEnding, Selection, Text};

    fn loaded(s: &str, hash: u64) -> Loaded {
        Loaded {
            text: Text::from(s),
            bom: false,
            lone_crs: 0,
            crs: 0,
            line_ending: LineEnding::Lf,
            disk: DiskState {
                size: s.len() as u64,
                modified: None,
                hash,
            },
        }
    }

    /// The reloads `ed` asks for: (doc, path, force).
    fn reloads(ed: &mut Editor) -> Vec<(crate::DocumentId, std::path::PathBuf, bool)> {
        ed.take_requests()
            .into_iter()
            .filter_map(|r| match r {
                Request::Reload { doc, path, force } => Some((doc, path, force)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn reload_takes_the_files_text_as_one_undoable_edit() {
        let mut ed = Editor::new(80, 24);
        ed.opened("a.txt".into(), Ok(loaded("one\ntwo\nthree\n", 1)));
        let view = ed.focus().unwrap();
        let doc = ed.view(view).unwrap().doc();
        // The cursor on "three", after the part that changes.
        ed.set_selection(view, Selection::point(8)).unwrap();
        ed.run_named("reload", &Context::default());
        let Ok::<[_; 1], _>([(d, path, false)]) = reloads(&mut ed).try_into() else {
            panic!("one reload");
        };
        assert_eq!(d, doc);
        let fx = ed.reloaded(
            doc,
            path.clone(),
            false,
            Ok(loaded("one\nTWO!\nthree\n", 2)),
        );
        assert!(fx.text);
        let d = ed.document(doc).unwrap();
        assert_eq!(d.text().to_string(), "one\nTWO!\nthree\n");
        assert!(!d.is_modified(), "saved at the file's state");
        assert_eq!(d.disk().map(|s| s.hash), Some(2));
        assert_eq!(ed.cursor_position(view), Some(9), "moved with its text");
        assert_eq!(ed.message(), "reloaded a.txt");
        // Undo brings the old text back.
        ed.undo(view).unwrap();
        assert_eq!(
            ed.document(doc).unwrap().text().to_string(),
            "one\ntwo\nthree\n"
        );
    }

    #[test]
    fn a_document_replaced_in_its_window_still_reloads() {
        let mut ed = Editor::new(80, 24);
        ed.opened("a.txt".into(), Ok(loaded("a\n", 1)));
        let a = ed.view(ed.focus().unwrap()).unwrap().doc();
        // b.txt opens in the same window: a.txt is no longer on screen.
        ed.opened("b.txt".into(), Ok(loaded("b\n", 1)));
        assert_ne!(ed.view(ed.focus().unwrap()).unwrap().doc(), a);
        ed.run_named("reload-all", &Context::default());
        let a_reload = reloads(&mut ed)
            .into_iter()
            .find(|(d, _, _)| *d == a)
            .expect("a.txt asked for");
        ed.reloaded(a, a_reload.1, false, Ok(loaded("A\n", 2)));
        assert_eq!(
            ed.document(a).unwrap().text().to_string(),
            "A\n",
            "{}",
            ed.message()
        );
        assert!(!ed.document(a).unwrap().is_modified());
    }

    #[test]
    fn a_document_with_no_view_reloads() {
        let mut ed = Editor::new(80, 24);
        let doc = ed.open(Text::from("a\n"), Some("a.txt".into()));
        let fx = ed.reloaded(doc, "a.txt".into(), false, Ok(loaded("A\n", 2)));
        assert!(fx.text, "{}", ed.message());
        assert_eq!(ed.document(doc).unwrap().text().to_string(), "A\n");
    }

    #[test]
    fn reload_takes_the_files_bom_and_line_ending() {
        let mut ed = Editor::new(80, 24);
        ed.opened("a.txt".into(), Ok(loaded("a\n", 1)));
        let view = ed.focus().unwrap();
        let doc = ed.view(view).unwrap().doc();
        ed.run_named("reload", &Context::default());
        let Ok::<[_; 1], _>([(_, path, _)]) = reloads(&mut ed).try_into() else {
            panic!("one reload");
        };
        let mut l = loaded("a\r\n", 2);
        l.bom = true;
        l.crs = 1;
        l.line_ending = LineEnding::Crlf;
        ed.reloaded(doc, path, false, Ok(l));
        let d = ed.document(doc).unwrap();
        assert!(d.bom(), "the next save writes the BOM the file has now");
        assert_eq!(d.line_ending(), LineEnding::Crlf);
        assert!(!d.is_modified());
    }

    #[test]
    fn unsaved_changes_are_kept_unless_forced_and_reload_all_skips_them() {
        let mut ed = Editor::new(80, 24);
        ed.opened("a.txt".into(), Ok(loaded("a\n", 1)));
        let a = ed.focus().unwrap();
        ed.opened("b.txt".into(), Ok(loaded("b\n", 1)));
        let b_doc = ed.view(ed.focus().unwrap()).unwrap().doc();
        ed.set_focus(a).unwrap();
        for k in crate::parse_sequence("i x esc").unwrap() {
            ed.handle(&crate::Event::Key(k));
        }
        ed.run_named("reload", &Context::default());
        assert!(reloads(&mut ed).is_empty());
        assert!(ed.message().contains("unsaved changes"), "{}", ed.message());
        ed.run_named("reload-all", &Context::default());
        let all = reloads(&mut ed);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].0, b_doc);
        ed.run_named("reload-force", &Context::default());
        let Ok::<[_; 1], _>([(doc, path, true)]) = reloads(&mut ed).try_into() else {
            panic!("a forced reload");
        };
        ed.reloaded(doc, path, true, Ok(loaded("a\n", 3)));
        assert_eq!(ed.document(doc).unwrap().text().to_string(), "a\n");
        // By path, for a document not focused; a path not open says so.
        ed.run_named(
            "reload",
            &Context {
                arg: Some("b.txt"),
                ..Context::default()
            },
        );
        assert_eq!(reloads(&mut ed).len(), 1);
        ed.run_named(
            "reload",
            &Context {
                arg: Some("c.txt"),
                ..Context::default()
            },
        );
        assert_eq!(ed.message(), "c.txt is not open");
    }

    #[test]
    fn common_ends_keep_character_boundaries_and_do_not_overlap() {
        assert_eq!(common_ends("abcdef", "abXdef"), (2, 3));
        assert_eq!(common_ends("aaa", "aaaa"), (3, 0));
        assert_eq!(common_ends("", "x"), (0, 0));
        // "é" is two bytes sharing a first byte with "è".
        assert_eq!(common_ends("aé", "aè"), (1, 0));
        assert_eq!(common_ends("same", "same"), (4, 0));
    }
}
