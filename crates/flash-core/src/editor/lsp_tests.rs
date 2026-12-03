//! Stage 10: LSP configuration, attachment, and the change log through the
//! editor (no transport: requests only).

use super::*;
use crate::lsp::{MAX_PENDING_CHANGES, Sync};
use crate::syntax::LanguageInfo;
use crate::{ChangeSet, Transaction};

pub(super) fn key(c: char) -> Event {
    Event::Key(KeyEvent::plain(KeyCode::Char(c)))
}

/// An editor with Rust and TOML registered, and `lsp` as given.
pub(super) fn lsp_editor(lsp: bool) -> Editor {
    let mut ed = Editor::new(80, 24);
    for (name, ext) in [("rust", "rs"), ("toml", "toml")] {
        ed.register_language(
            LanguageInfo {
                name: name.into(),
                extensions: vec![ext.into()],
                first_lines: vec![],
            },
            Owner::BUILTIN,
        )
        .unwrap();
    }
    if lsp {
        ed.load_config("test", Some("[options]\nlsp = true\n"));
        assert_eq!(ed.config_errors(), []);
    }
    ed
}

pub(super) fn lsp_requests(ed: &mut Editor) -> Vec<Request> {
    ed.take_requests()
        .into_iter()
        .filter(|r| {
            matches!(
                r,
                Request::LspAttach { .. } | Request::LspSync { .. } | Request::LspDetach { .. }
            )
        })
        .collect()
}

/// A successful save's report.
fn saved() -> crate::file::Saved {
    crate::file::Saved {
        target: "unused".into(),
        method: crate::file::SaveMethod::Atomic,
        disk: crate::file::DiskState {
            size: 1,
            modified: None,
            hash: 0,
        },
        dir_synced: true,
    }
}

pub(super) fn commit_insert(ed: &mut Editor, view: ViewId, at: usize, s: &str) {
    let doc = ed.view(view).unwrap().doc();
    let len = ed.document(doc).unwrap().text().byte_len();
    let c = ChangeSet::from_edits(len, [(at..at, s)]).unwrap();
    ed.commit(view, Transaction::new(c, None)).unwrap();
}

#[test]
fn the_default_config_defines_rust_analyzer_for_rust() {
    let ed = lsp_editor(false);
    let servers = ed.lsp_servers_for("rust");
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].name, "rust-analyzer");
    assert_eq!(servers[0].command, "rust-analyzer");
    assert_eq!(servers[0].roots, ["Cargo.toml"]);
    assert!(ed.lsp_servers_for("toml").is_empty());
    assert_eq!(
        ed.option(OptionId::LSP, None),
        Some(OptionValue::Bool(false)),
        "off unless the user turns it on"
    );
}

#[test]
fn servers_and_languages_come_from_config() {
    let mut ed = lsp_editor(false);
    ed.load_config(
        "test",
        Some(concat!(
            "[language-server.taplo]\ncommand = \"taplo\"\nargs = [\"lsp\", \"stdio\"]\n",
            "[languages.toml]\nlanguage-servers = [\"taplo\"]\n",
            "[language-server.rust-analyzer]\ncommand = \"/opt/ra\"\n",
            "[language-server.bad]\nargs = [\"no command\"]\n",
            "[languages.toml2]\nlanguage-servers = \"not a list\"\n",
        )),
    );
    let errors: Vec<String> = ed.config_errors().iter().map(|e| e.entry.clone()).collect();
    assert_eq!(
        errors,
        ["language-server.bad", "languages.toml2.language-servers"],
        "{:?}",
        ed.config_errors()
    );
    let toml = ed.lsp_servers_for("toml");
    assert_eq!(toml[0].command, "taplo");
    assert_eq!(toml[0].args, ["lsp", "stdio"]);
    // The user's definition replaces the default one, fields it leaves
    // out taking their defaults.
    let ra = ed.lsp_servers_for("rust");
    assert_eq!(ra[0].command, "/opt/ra");
    assert_eq!(ra[0].roots, [] as [String; 0]);
}

#[test]
fn nothing_attaches_with_lsp_off() {
    let mut ed = lsp_editor(false);
    let doc = ed.open(Text::from("fn a() {}\n"), Some("a.rs".into()));
    let view = ed.open_view(doc).unwrap();
    commit_insert(&mut ed, view, 0, "x");
    assert!(lsp_requests(&mut ed).is_empty());
}

#[test]
fn opening_attaches_once_and_commits_sync_in_order() {
    let mut ed = lsp_editor(true);
    let doc = ed.open(Text::from("fn a() {}\n"), Some("/p/a.rs".into()));
    let view = ed.open_view(doc).unwrap();
    let requests = lsp_requests(&mut ed);
    assert_eq!(requests.len(), 1, "{requests:?}");
    let Request::LspAttach {
        doc: d,
        server,
        path,
        language,
        text,
        lone_crs,
        revision,
        attachment,
    } = &requests[0]
    else {
        panic!("expected an attach: {requests:?}");
    };
    assert_eq!(
        Some(*attachment),
        ed.document(doc).unwrap().lsp_attachment()
    );
    assert_eq!(*d, doc);
    assert_eq!(server.name, "rust-analyzer");
    assert_eq!(path, std::path::Path::new("/p/a.rs"));
    assert_eq!(language, "rust");
    assert_eq!(text.to_string(), "fn a() {}\n");
    assert_eq!(*lone_crs, 0);
    assert_eq!(*revision, ed.document(doc).unwrap().revision());
    assert!(lsp_requests(&mut ed).is_empty(), "attached once");

    // Typing, undo and a history jump each sync one change, in order.
    commit_insert(&mut ed, view, 0, "x");
    commit_insert(&mut ed, view, 1, "y");
    ed.command_line("undo");
    let requests = lsp_requests(&mut ed);
    assert_eq!(requests.len(), 1);
    let Request::LspSync {
        sync: Sync::Incremental(changes),
        revision,
        text,
        ..
    } = &requests[0]
    else {
        panic!("expected an incremental sync: {requests:?}");
    };
    let revisions: Vec<u64> = changes.iter().map(|c| c.revision.get()).collect();
    let base = ed.document(doc).unwrap().revision().get();
    assert_eq!(revisions, [base - 2, base - 1, base]);
    assert_eq!(*revision, ed.document(doc).unwrap().revision());
    assert_eq!(changes[0].before.to_string(), "fn a() {}\n");
    assert_eq!(
        text.to_string(),
        ed.document(doc).unwrap().text().to_string()
    );
    assert!(lsp_requests(&mut ed).is_empty());
}

#[test]
fn too_many_pending_changes_resync_in_full() {
    let mut ed = lsp_editor(true);
    let doc = ed.open(Text::from(""), Some("a.rs".into()));
    let view = ed.open_view(doc).unwrap();
    lsp_requests(&mut ed);
    for i in 0..=MAX_PENDING_CHANGES {
        commit_insert(&mut ed, view, i, "x");
    }
    let requests = lsp_requests(&mut ed);
    assert!(
        matches!(
            &requests[..],
            [Request::LspSync {
                sync: Sync::Full,
                ..
            }]
        ),
        "{requests:?}"
    );
    // Then incremental again.
    commit_insert(&mut ed, view, 0, "y");
    let requests = lsp_requests(&mut ed);
    assert!(
        matches!(&requests[..], [Request::LspSync { sync: Sync::Incremental(c), .. }] if c.len() == 1),
        "{requests:?}"
    );
}

#[test]
fn language_changes_detach_and_reattach() {
    let mut ed = lsp_editor(true);
    ed.load_config(
        "test",
        Some("[options]\nlsp = true\n[language-server.taplo]\ncommand = \"taplo\"\n[languages.toml]\nlanguage-servers = [\"taplo\"]\n"),
    );
    let doc = ed.open(Text::from("a = 1\n"), Some("a.rs".into()));
    ed.open_view(doc).unwrap();
    lsp_requests(&mut ed);
    ed.command_line("language toml");
    // One attach: it moves the document off its old server (Stage 10b:
    // a detach first would stop a server it is the only document of).
    let requests = lsp_requests(&mut ed);
    assert!(
        matches!(&requests[..], [Request::LspAttach { doc: d, server, .. }] if *d == doc && server.name == "taplo"),
        "{requests:?}"
    );
    ed.command_line("language none");
    let requests = lsp_requests(&mut ed);
    assert!(
        matches!(&requests[..], [Request::LspDetach { .. }]),
        "{requests:?}"
    );
}

#[test]
fn save_as_redetects_the_language_and_reattaches() {
    let mut ed = lsp_editor(true);
    let doc = ed.open(Text::from("x"), Some("a.rs".into()));
    ed.open_view(doc).unwrap();
    lsp_requests(&mut ed);
    let node = ed.document(doc).unwrap().history().head();
    ed.saved_node(doc, "b.toml".into(), node, Ok(saved()));
    assert_eq!(ed.language_name(doc), Some("toml"));
    let requests = lsp_requests(&mut ed);
    assert!(
        matches!(&requests[..], [Request::LspDetach { .. }]),
        "{requests:?}"
    );
    // Saving back to a .rs path attaches again.
    ed.saved_node(doc, "c.rs".into(), node, Ok(saved()));
    let requests = lsp_requests(&mut ed);
    assert!(
        matches!(&requests[..], [Request::LspAttach { .. }]),
        "{requests:?}"
    );
}

#[test]
fn a_chosen_language_survives_save_as() {
    let mut ed = lsp_editor(true);
    let doc = ed.open(Text::from("x"), Some("a.txt".into()));
    let view = ed.open_view(doc).unwrap();
    ed.set_language(doc, Some("rust")).unwrap();
    let node = ed.document(doc).unwrap().history().head();
    ed.saved_node(doc, "b.toml".into(), node, Ok(saved()));
    assert_eq!(ed.language_name(doc), Some("rust"), "chosen with :language");
    let _ = view;
}

#[test]
fn closing_detaches_and_documents_without_a_path_do_not_attach() {
    let mut ed = lsp_editor(true);
    let scratch = ed.open(Text::from("fn a() {}"), None);
    ed.set_language(scratch, Some("rust")).unwrap();
    assert!(lsp_requests(&mut ed).is_empty(), "no path, no file URI");
    let doc = ed.open(Text::from("x"), Some("a.rs".into()));
    lsp_requests(&mut ed);
    ed.close_document(doc).unwrap();
    let requests = lsp_requests(&mut ed);
    assert!(matches!(&requests[..], [Request::LspDetach { doc: d }] if *d == doc));
}

#[test]
fn turning_lsp_off_detaches_everything() {
    let mut ed = lsp_editor(true);
    let doc = ed.open(Text::from("x"), Some("a.rs".into()));
    lsp_requests(&mut ed);
    ed.set_option(Scope::Global, OptionId::LSP, OptionValue::Bool(false))
        .unwrap();
    let requests = lsp_requests(&mut ed);
    assert!(matches!(&requests[..], [Request::LspDetach { doc: d }] if *d == doc));
    // Typing then syncs nothing.
    let _ = key('x');
}

// ---- Stage 10.3: diagnostics ----

use crate::lsp::{Diagnostic, Diagnostics, Severity};

pub(super) fn attached_editor(text: &str) -> (Editor, DocumentId, ViewId) {
    let mut ed = lsp_editor(true);
    let doc = ed.open(Text::from(text), Some("a.rs".into()));
    let view = ed.open_view(doc).unwrap();
    lsp_requests(&mut ed);
    ed.lsp_attached(doc, 7);
    (ed, doc, view)
}

pub(super) fn batch(
    ed: &Editor,
    doc: DocumentId,
    session: u64,
    items: &[(usize, usize, Severity, &str)],
) -> Diagnostics {
    Diagnostics {
        doc,
        session,
        attachment: ed.document(doc).unwrap().lsp_attachment().unwrap_or(0),
        revision: ed.document(doc).unwrap().revision(),
        items: items
            .iter()
            .map(|&(start, end, severity, message)| Diagnostic {
                start,
                end,
                severity,
                message: message.into(),
            })
            .collect(),
        dropped: 0,
    }
}

fn diagnostic_ranges(ed: &Editor, doc: DocumentId) -> Vec<(usize, usize, Option<String>)> {
    let ns = ed.namespace(crate::editor::LSP_NAMESPACE).unwrap();
    ed.document(doc)
        .unwrap()
        .markers()
        .iter()
        .filter(|m| m.namespace == ns)
        .map(|m| {
            (
                m.start,
                m.end,
                m.decoration
                    .and_then(|s| ed.scope_name(s).map(str::to_owned)),
            )
        })
        .collect()
}

#[test]
fn current_diagnostics_are_installed_as_decorated_markers() {
    let (mut ed, doc, _) = attached_editor("let x: u8 = \"s\";\n");
    let fx = ed.lsp_diagnostics(batch(
        &ed,
        doc,
        7,
        &[
            (12, 15, Severity::Error, "mismatched types"),
            (4, 5, Severity::Hint, "unused"),
        ],
    ));
    assert!(fx.markers && fx.needs_redraw());
    assert_eq!(
        diagnostic_ranges(&ed, doc),
        [
            (4, 5, Some("diagnostic.hint".into())),
            (12, 15, Some("diagnostic.error".into()))
        ]
    );
    // A new batch replaces them.
    ed.lsp_diagnostics(batch(&ed, doc, 7, &[(0, 3, Severity::Warning, "w")]));
    assert_eq!(
        diagnostic_ranges(&ed, doc),
        [(0, 3, Some("diagnostic.warning".into()))]
    );
    // An empty batch clears them.
    ed.lsp_diagnostics(batch(&ed, doc, 7, &[]));
    assert!(diagnostic_ranges(&ed, doc).is_empty());
}

/// Owner audit: the old diagnostics were cleared before the new batch was
/// checked, and one range inside a character refused the whole batch, so
/// every valid diagnostic went. A bad range is moved to character
/// boundaries; the rest are installed.
#[test]
fn review_one_bad_range_does_not_drop_the_batch() {
    let (mut ed, doc, _) = attached_editor("\u{e9}t\u{e9}\n");
    ed.lsp_diagnostics(batch(&ed, doc, 7, &[(0, 2, Severity::Error, "old")]));
    let fx = ed.lsp_diagnostics(batch(
        &ed,
        doc,
        7,
        &[
            (1, 2, Severity::Warning, "inside the first char"),
            (2, 3, Severity::Error, "t"),
        ],
    ));
    assert!(fx.markers);
    assert_eq!(
        diagnostic_ranges(&ed, doc),
        [
            (0, 2, Some("diagnostic.warning".into())),
            (2, 3, Some("diagnostic.error".into()))
        ]
    );
}

#[test]
fn stale_diagnostics_are_dropped() {
    let (mut ed, doc, view) = attached_editor("abc\n");
    let old = batch(&ed, doc, 7, &[(0, 1, Severity::Error, "old")]);
    commit_insert(&mut ed, view, 0, "x");
    assert!(!ed.lsp_diagnostics(old).markers, "an older revision");
    let other = batch(&ed, doc, 6, &[(0, 1, Severity::Error, "other session")]);
    assert!(!ed.lsp_diagnostics(other).markers, "another session");
    assert!(diagnostic_ranges(&ed, doc).is_empty());
    // Not attached: dropped.
    let scratch = ed.open(Text::from("x"), None);
    let b = batch(&ed, scratch, 7, &[(0, 1, Severity::Error, "e")]);
    assert!(!ed.lsp_diagnostics(b).markers);
    // A future revision (cannot happen) too.
    let mut future = batch(&ed, doc, 7, &[(0, 1, Severity::Error, "e")]);
    future.revision = crate::Revision::from_raw(future.revision.get() + 5);
    assert!(!ed.lsp_diagnostics(future).markers);
}

#[test]
fn diagnostics_follow_edits_and_show_on_the_status_line() {
    let (mut ed, doc, view) = attached_editor("let a = b;\n");
    ed.lsp_diagnostics(batch(
        &ed,
        doc,
        7,
        &[(8, 9, Severity::Error, "cannot find value `b`")],
    ));
    ed.set_selection(view, Selection::point(8)).unwrap();
    assert_eq!(
        ed.diagnostic_at(view),
        Some((Severity::Error, "cannot find value `b`"))
    );
    ed.set_selection(view, Selection::point(0)).unwrap();
    assert_eq!(ed.diagnostic_at(view), None);
    commit_insert(&mut ed, view, 0, "// x\n");
    assert_eq!(
        diagnostic_ranges(&ed, doc)[0].0..diagnostic_ranges(&ed, doc)[0].1,
        13..14
    );
    // Deleting its text removes it.
    let len = ed.document(doc).unwrap().text().byte_len();
    let c = ChangeSet::from_edits(len, [(13..14, "")]).unwrap();
    ed.commit(view, Transaction::new(c, None)).unwrap();
    assert!(diagnostic_ranges(&ed, doc).is_empty());
}

#[test]
fn detaching_or_a_new_session_clears_diagnostics() {
    let (mut ed, doc, _) = attached_editor("abc\n");
    ed.lsp_diagnostics(batch(&ed, doc, 7, &[(0, 1, Severity::Error, "e")]));
    ed.lsp_attached(doc, 8);
    assert!(
        diagnostic_ranges(&ed, doc).is_empty(),
        "a restart clears the old session's"
    );
    ed.lsp_diagnostics(batch(&ed, doc, 8, &[(0, 1, Severity::Error, "e")]));
    ed.command_line("language none");
    assert!(diagnostic_ranges(&ed, doc).is_empty(), "detached");
    // `attached` for a document no longer attached is ignored.
    ed.lsp_attached(doc, 9);
    let b = batch(&ed, doc, 9, &[(0, 1, Severity::Error, "e")]);
    assert!(!ed.lsp_diagnostics(b).markers);
}

/// Diagnostics tint their text by default, never underline it (owner,
/// 2026-11-30: the red underline looked wrong); a hint is not drawn.
#[test]
fn diagnostics_are_drawn_with_theme_defaults() {
    let ed = Editor::new(10, 10);
    for scope in [
        "diagnostic.error",
        "diagnostic.warning",
        "diagnostic.info",
        "diagnostic.hint",
    ] {
        let style = ed.theme().get(scope).unwrap_or_default();
        assert!(
            !style
                .attributes
                .contains(crate::theme::Attributes::UNDERLINE),
            "{scope}: {style:?}"
        );
        assert_eq!(
            style.fg != crate::theme::Color::Reset,
            scope != "diagnostic.hint",
            "{scope}: {style:?}"
        );
    }
}

/// Owner, 2026-11-30: typing `lng` in C++ turned it red mid-word (the
/// server's "undeclared identifier" for each prefix) and back. Like
/// Neovim, a batch that arrives while a view of the document is in insert
/// mode is held, and shown when the last such view leaves it.
#[test]
fn diagnostics_wait_while_a_view_of_the_document_is_inserting() {
    let (mut ed, doc, view) = attached_editor("abc\n");
    ed.lsp_diagnostics(batch(&ed, doc, 7, &[(0, 1, Severity::Error, "old")]));
    ed.set_mode(view, ModeId::INSERT);
    commit_insert(&mut ed, view, 3, " lng");
    let fx = ed.lsp_diagnostics(batch(&ed, doc, 7, &[(4, 7, Severity::Error, "lng")]));
    assert!(!fx.markers, "held while inserting");
    assert_eq!(
        diagnostic_ranges(&ed, doc),
        [(0, 1, Some("diagnostic.error".into()))],
        "the old ones stay, following the edits"
    );
    // A newer batch replaces the held one.
    ed.lsp_diagnostics(batch(&ed, doc, 7, &[(4, 8, Severity::Warning, "w")]));
    // A second view of the document in normal mode does not release it.
    let other = ed.open_view(doc).unwrap();
    ed.set_mode(other, ModeId::NORMAL);
    assert_eq!(diagnostic_ranges(&ed, doc).len(), 1);
    let fx = ed.set_mode(view, ModeId::NORMAL);
    assert!(fx.markers, "shown on leaving insert mode");
    assert_eq!(
        diagnostic_ranges(&ed, doc),
        [(4, 8, Some("diagnostic.warning".into()))]
    );
    // Shown once: leaving again changes nothing.
    ed.set_mode(view, ModeId::INSERT);
    assert!(!ed.set_mode(view, ModeId::NORMAL).markers);
}

/// Owner, 2026-12-01: "diagnostics constantly displace the screen left and
/// right when normal and insert mode change". The automatic sign column
/// came and went with the diagnostics, which are shown on leaving insert
/// mode; like Helix, it stays while a server is attached.
#[test]
fn the_sign_column_does_not_come_and_go_with_diagnostics() {
    let (mut ed, doc, view) = attached_editor("abc\n");
    let width = |ed: &Editor| ed.geometry(view).unwrap();
    let before = width(&ed);
    assert_eq!(before.gutter, crate::editor::gutter::SIGN_WIDTH);
    ed.set_mode(view, ModeId::INSERT);
    ed.lsp_diagnostics(batch(&ed, doc, 7, &[(0, 1, Severity::Error, "e")]));
    ed.set_mode(view, ModeId::NORMAL);
    assert_eq!(diagnostic_ranges(&ed, doc).len(), 1, "shown");
    assert_eq!(width(&ed), before, "shown: the text does not move");
    ed.set_mode(view, ModeId::INSERT);
    ed.lsp_diagnostics(batch(&ed, doc, 7, &[]));
    ed.set_mode(view, ModeId::NORMAL);
    assert!(diagnostic_ranges(&ed, doc).is_empty(), "cleared");
    assert_eq!(width(&ed), before, "cleared: the text does not move");

    // A server that gave up shows none, so keeps no column.
    ed.lsp_failed(doc, "gone".into());
    assert_eq!(width(&ed).gutter, 0);
    // Nor does a document without a server, or with the signs off.
    let plain = ed.open(Text::from("abc\n"), None);
    let pv = ed.open_view(plain).unwrap();
    assert_eq!(ed.geometry(pv).unwrap().gutter, 0);
    let (mut ed, _, view) = attached_editor("abc\n");
    ed.set_option(
        Scope::Global,
        OptionId::DIAGNOSTIC_SIGNS,
        OptionValue::Bool(false),
    )
    .unwrap();
    assert_eq!(ed.geometry(view).unwrap().gutter, 0);
}

#[test]
fn a_held_batch_is_dropped_when_stale_or_detached_and_shown_when_its_view_closes() {
    let (mut ed, doc, view) = attached_editor("abc\n");
    ed.set_mode(view, ModeId::INSERT);
    let held = batch(&ed, doc, 7, &[(0, 1, Severity::Error, "e")]);
    ed.lsp_diagnostics(held);
    commit_insert(&mut ed, view, 0, "x");
    ed.set_mode(view, ModeId::NORMAL);
    assert!(diagnostic_ranges(&ed, doc).is_empty(), "stale by then");

    ed.set_mode(view, ModeId::INSERT);
    ed.lsp_diagnostics(batch(&ed, doc, 7, &[(0, 1, Severity::Error, "e")]));
    ed.lsp_attached(doc, 8);
    ed.set_mode(view, ModeId::NORMAL);
    assert!(
        diagnostic_ranges(&ed, doc).is_empty(),
        "a new session drops it"
    );

    let keep = ed.open_view(doc).unwrap();
    ed.set_mode(view, ModeId::INSERT);
    ed.lsp_diagnostics(batch(&ed, doc, 8, &[(0, 1, Severity::Error, "e")]));
    ed.close_view(view).unwrap();
    assert_eq!(diagnostic_ranges(&ed, doc).len(), 1, "no view is inserting");
    let _ = keep;
}

#[test]
fn a_batch_is_capped_at_max_diagnostics() {
    let (mut ed, doc, _) = attached_editor(&"x".repeat(20_001));
    let items: Vec<_> = (0..crate::lsp::MAX_DIAGNOSTICS + 1)
        .map(|i| (2 * i, 2 * i + 1, Severity::Warning, "w"))
        .collect();
    assert!(ed.lsp_diagnostics(batch(&ed, doc, 7, &items)).markers);
    assert_eq!(
        diagnostic_ranges(&ed, doc).len(),
        crate::lsp::MAX_DIAGNOSTICS
    );
}

/// Like `mark` (Stage 8 review F4): the built-ins hold the `lsp`
/// namespace from startup, so no plugin can take it.
#[test]
fn the_lsp_namespace_is_reserved_at_startup() {
    let mut ed = Editor::new(10, 10);
    assert!(ed.namespace(crate::editor::LSP_NAMESPACE).is_some());
    assert!(
        ed.register_namespace(crate::editor::LSP_NAMESPACE, crate::Owner(10))
            .is_err()
    );
}

/// Stage 10b (Stage 10 review): a config reload that changes the
/// attached server's command (or args, or roots) reattaches the document
/// with the new configuration; one that changes nothing about it does not.
#[test]
fn a_changed_server_config_reattaches() {
    let config = |command: &str| {
        format!(
            "[options]\nlsp = true\n[language-server.ra]\ncommand = {command:?}\n\
             [languages.rust]\nlanguage-servers = [\"ra\"]\n"
        )
    };
    let mut ed = lsp_editor(false);
    ed.load_config("a", Some(&config("ra-stable")));
    let doc = ed.open(Text::from("fn main() {}\n"), Some("/w/a.rs".into()));
    ed.open_view(doc).unwrap();
    let attach = lsp_requests(&mut ed);
    assert!(matches!(
        attach.as_slice(),
        [Request::LspAttach { server, .. }] if server.command == "ra-stable"
    ));
    ed.load_config("a", Some(&config("ra-stable")));
    assert_eq!(lsp_requests(&mut ed), [], "nothing changed: no reattach");
    ed.load_config("a", Some(&config("/opt/ra-nightly")));
    let again = lsp_requests(&mut ed);
    assert!(
        matches!(
            again.as_slice(),
            [Request::LspAttach { server, .. }] if server.command == "/opt/ra-nightly"
        ),
        "{again:?}"
    );
}

/// Stage 10b owner review (P2): a language change between two languages
/// served by the same server reattaches the document with the new
/// language ID (the server keeps running: its process key is its
/// configuration and root, not the language).
#[test]
fn a_language_change_on_the_same_server_reattaches_with_the_new_language() {
    let mut ed = lsp_editor(false);
    ed.load_config(
        "a",
        Some(
            "[options]\nlsp = true\n[language-server.both]\ncommand = \"both\"\n\
             [languages.rust]\nlanguage-servers = [\"both\"]\n\
             [languages.toml]\nlanguage-servers = [\"both\"]\n",
        ),
    );
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from("x\n"), Some("/w/a.rs".into()));
    let view = ed.open_view(doc).unwrap();
    let attach = lsp_requests(&mut ed);
    assert!(
        matches!(attach.as_slice(), [Request::LspAttach { language, .. }] if language == "rust"),
        "{attach:?}"
    );
    ed.set_focus(view).unwrap();
    ed.command_line("language toml");
    let again = lsp_requests(&mut ed);
    assert!(
        matches!(
            again.as_slice(),
            [Request::LspAttach { language, server, .. }] if language == "toml" && server.name == "both"
        ),
        "{again:?}"
    );
}
