//! Per-view plugin state, the acting owner, and owned pending work
//! (Stage 12a T4, DECISIONS 126–127).

use std::any::Any;
use std::sync::Arc;

use super::lsp_calls_tests::reply;
use super::lsp_tests::attached_editor;
use super::*;
use crate::lsp::{CallKind, Location, ReplyBody, ReplyOutcome};
use crate::picker::{PickTarget, PickerItem, PickerKind};
use crate::{Selection, Text};

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn value(n: u32) -> Arc<dyn Any> {
    Arc::new(n)
}

#[test]
fn view_state_goes_with_its_view_and_its_owner() {
    let (mut ed, v1) = editor("abc");
    let doc = ed.view(v1).unwrap().doc();
    let v2 = ed.open_view(doc).unwrap();
    let o = ed.new_owner("p").unwrap();
    let (a, b) = (value(1), value(2));
    assert!(
        ed.set_view_state(v1, o, "k", Arc::clone(&a))
            .unwrap()
            .is_none()
    );
    ed.set_view_state(v2, o, "k", Arc::clone(&b)).unwrap();
    let got = ed.view_state(v1, o, "k").unwrap();
    assert_eq!(got.downcast_ref::<u32>(), Some(&1));
    assert!(ed.view_state(v1, o, "other").is_none());
    // Replacing returns the old value.
    let old = ed.set_view_state(v1, o, "k", value(3)).unwrap().unwrap();
    assert!(Arc::ptr_eq(&old, &a));
    drop(old);
    assert_eq!(Arc::strong_count(&a), 1);
    ed.close_view(v1).unwrap();
    assert!(ed.view_state(v1, o, "k").is_none());
    assert_eq!(Arc::strong_count(&b), 2);
    ed.remove_owner(o);
    assert!(ed.view_state(v2, o, "k").is_none());
    assert_eq!(Arc::strong_count(&b), 1);
    assert_eq!(
        ed.set_view_state(v2, o, "k", value(4)).unwrap_err(),
        ViewStateError::Retired(o)
    );
    assert_eq!(
        ed.set_view_state(v1, Owner::CONFIG, "k", value(4))
            .unwrap_err(),
        ViewStateError::NoView
    );
    let back = ed.set_view_state(v2, Owner::CONFIG, "k", value(5)).unwrap();
    assert!(back.is_none());
    assert!(ed.remove_view_state(v2, Owner::CONFIG, "k").is_some());
    assert!(ed.remove_view_state(v2, Owner::CONFIG, "k").is_none());
}

#[test]
fn view_state_is_capped_per_owner() {
    let (mut ed, v) = editor("");
    let (o, other) = (ed.new_owner("p").unwrap(), ed.new_owner("q").unwrap());
    for i in 0..256 {
        ed.set_view_state(v, o, &format!("k{i}"), value(i)).unwrap();
    }
    assert_eq!(
        ed.set_view_state(v, o, "one-more", value(0)).unwrap_err(),
        ViewStateError::TooMany
    );
    // Replacing a key is not a new one; another owner has its own room.
    ed.set_view_state(v, o, "k0", value(9)).unwrap();
    ed.set_view_state(v, other, "k0", value(9)).unwrap();
}

#[test]
fn acting_as_nests_and_restores() {
    let mut ed = Editor::new(80, 24);
    let (a, b) = (ed.new_owner("a").unwrap(), ed.new_owner("b").unwrap());
    assert_eq!(ed.acting(), Owner::BUILTIN);
    let seen = ed.acting_as(a, |ed| {
        let inner = ed.acting_as(b, |ed| ed.acting());
        (ed.acting(), inner)
    });
    assert_eq!(seen, (a, b));
    assert_eq!(ed.acting(), Owner::BUILTIN);
}

#[test]
fn a_plugins_compile_is_stopped_when_it_is_removed() {
    let (mut ed, _) = editor("");
    let o = ed.new_owner("p").unwrap();
    // A plugin's shell commands need the user's grant (owner review of 12c).
    ed.set_plugin_source(o, "/cfg/p.luau");
    ed.apply_config(
        Owner::CONFIG,
        "config.toml",
        "[plugins.p]\npath = \"/cfg/p.luau\"\nallow = [\"shell\"]\n",
    );
    ed.acting_as(o, |ed| ed.compile_command("make"));
    let id = ed
        .take_requests()
        .into_iter()
        .find_map(|r| match r {
            Request::Compile(job) => Some(job.id),
            _ => None,
        })
        .expect("a compile");
    ed.remove_owner(o);
    assert!(ed.take_requests().contains(&Request::StopRun(id)));
    // Removing it again stops nothing more.
    ed.remove_owner(o);
    assert!(!ed.take_requests().contains(&Request::StopRun(id)));
}

#[test]
fn a_compile_started_by_the_user_is_not_the_plugins() {
    let (mut ed, _) = editor("");
    let o = ed.new_owner("p").unwrap();
    ed.compile_command("make");
    ed.take_requests();
    ed.remove_owner(o);
    assert!(
        !ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::StopRun(_)))
    );
}

#[test]
fn a_reply_to_a_removed_plugins_call_is_dropped() {
    let (mut ed, doc, view) = attached_editor("fn a() {}\nfn b() { a() }\n");
    ed.set_selection(view, Selection::point(19)).unwrap();
    let o = ed.new_owner("p").unwrap();
    ed.acting_as(o, |ed| ed.lsp_request(view, CallKind::Definition));
    let call = super::lsp_calls_tests::calls(&mut ed)
        .pop()
        .expect("a call");
    ed.remove_owner(o);
    let revision = ed.document(doc).unwrap().revision();
    let (_, outcome) = ed.lsp_reply_outcome(reply(
        &call,
        ReplyBody::Definition(Some(Location {
            path: "a.rs".into(),
            open: Some((doc, revision, 3)),
            line: 0,
            character: 3,
            utf16: true,
            end: None,
        })),
    ));
    assert_eq!(outcome, ReplyOutcome::Stale);
    assert_eq!(ed.cursor_position(view), Some(19), "no jump");
}

#[test]
fn a_plugins_picker_closes_with_it() {
    let (mut ed, _) = editor("");
    let o = ed.new_owner("p").unwrap();
    let item = PickerItem {
        label: "x".into(),
        detail: String::new(),
        target: PickTarget::Command("x".into()),
    };
    ed.acting_as(o, |ed| {
        ed.open_picker(PickerKind::Commands, vec![item.clone()])
    });
    assert!(ed.picker().is_some());
    ed.remove_owner(o);
    assert!(ed.picker().is_none());
    // The user's picker is not the plugin's.
    ed.open_picker(PickerKind::Commands, vec![item]);
    ed.remove_owner(o);
    assert!(ed.picker().is_some());
}

#[test]
fn a_plugins_deadline_goes_with_it() {
    let (mut ed, view) = editor("abc");
    let o = ed.new_owner("p").unwrap();
    assert_eq!(ed.deadline(), None);
    // A yank flashes the yanked text until a deadline.
    ed.acting_as(o, |ed| ed.run_named("copy", &Context::default()));
    assert!(ed.deadline().is_some(), "the yank flash is due");
    ed.remove_owner(o);
    assert_eq!(ed.deadline(), None);
    // The user's own yank keeps its flash.
    let _ = view;
    ed.run_named("copy", &Context::default());
    ed.remove_owner(o);
    assert!(ed.deadline().is_some());
}

#[test]
fn a_save_started_by_a_plugin_still_completes() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc"), Some("/w/a.txt".into()));
    let view = ed.open_view(doc).unwrap();
    let typed = {
        let d = ed.view_document(view).unwrap().1;
        crate::Transaction::insert(d.text(), ed.selection(view).unwrap(), "x").unwrap()
    };
    ed.commit(view, typed).unwrap();
    assert!(ed.document(doc).unwrap().is_modified());
    let o = ed.new_owner("p").unwrap();
    // Saving its own file needs the user's grant (owner review of 12c).
    ed.set_plugin_source(o, "/cfg/p.luau");
    ed.apply_config(
        Owner::CONFIG,
        "config.toml",
        "[plugins.p]\npath = \"/cfg/p.luau\"\nallow = [\"save\"]\n",
    );
    ed.acting_as(o, |ed| ed.run_named("save", &Context::default()));
    let path = ed
        .take_requests()
        .into_iter()
        .find_map(|r| match r {
            Request::Save { path, .. } => Some(path),
            _ => None,
        })
        .expect("a save");
    ed.remove_owner(o);
    let saved = crate::file::Saved {
        target: path.clone(),
        method: crate::file::SaveMethod::Atomic,
        disk: crate::file::DiskState {
            size: 4,
            modified: None,
            hash: 0,
        },
        dir_synced: true,
    };
    ed.saved(doc, path, Ok(saved));
    assert!(!ed.document(doc).unwrap().is_modified());
}

#[test]
fn a_cloned_editor_shares_view_state_values() {
    let (mut ed, v) = editor("");
    let o = ed.new_owner("p").unwrap();
    ed.set_view_state(v, o, "k", value(1)).unwrap();
    let copy = ed.clone();
    assert!(Arc::ptr_eq(
        ed.view_state(v, o, "k").unwrap(),
        copy.view_state(v, o, "k").unwrap()
    ));
}

// ---- the 12a gate review's findings ----

#[test]
fn a_picker_the_user_reopens_is_the_users() {
    let (mut ed, _) = editor("");
    let o = ed.new_owner("p").unwrap();
    let item = PickerItem {
        label: "x".into(),
        detail: String::new(),
        target: PickTarget::Command("x".into()),
    };
    ed.acting_as(o, |ed| ed.open_picker(PickerKind::Commands, vec![item]));
    ed.run_named("picker-close", &Context::default());
    assert!(ed.picker().is_none());
    ed.run_named("picker-last", &Context::default());
    assert!(ed.picker().is_some(), "reopened by the user");
    ed.remove_owner(o);
    assert!(ed.picker().is_some(), "not closed with the plugin");
}

#[test]
fn closing_a_document_drops_its_views_state() {
    let (mut ed, v) = editor("abc");
    let doc = ed.view(v).unwrap().doc();
    let o = ed.new_owner("p").unwrap();
    let kept = value(1);
    ed.set_view_state(v, o, "k", Arc::clone(&kept)).unwrap();
    ed.close_document(doc).unwrap();
    assert_eq!(Arc::strong_count(&kept), 1, "the view's state went with it");
}

#[test]
fn a_removed_owner_cannot_apply_a_config() {
    let (mut ed, _) = editor("");
    let o = ed.new_owner("p").unwrap();
    ed.remove_owner(o);
    let errors = ed.apply_config(o, "plugin", "[keys.normal]\nq = \"move-left\"\n");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].reason.contains("removed"), "{errors:?}");
    let q = crate::parse_sequence("q").unwrap();
    assert!(
        ed.keymap()
            .bindings(ModeId::NORMAL)
            .iter()
            .all(|(keys, a)| *keys != q
                || ed.commands().info(a.command).unwrap().name != "move-left"),
        "no layer was set"
    );
}

// ---- Stage 13a-2 T4: default grants ----

fn explorer_defaults() -> Vec<Capability> {
    ["fs.read:~", "open:~"]
        .iter()
        .map(|s| Capability::from_name(s).unwrap())
        .collect()
}

#[test]
fn a_bundled_default_applies_until_the_config_replaces_it() {
    let (mut ed, _) = editor("abc");
    ed.set_bundled_defaults("explorer", explorer_defaults());
    let p = ed.new_owner("explorer").unwrap();
    ed.set_plugin_source(p, "bundled:explorer");
    let g = ed.plugin_grants(p);
    assert_eq!((g.caps, g.default), (explorer_defaults(), true));
    ed.load_config("test", Some("[plugins.explorer]\nallow = []\n"));
    assert_eq!(ed.config_errors(), []);
    let g = ed.plugin_grants(p);
    assert_eq!((g.caps.len(), g.default), (0, false), "allow = [] revokes");
    ed.load_config("test", Some("[plugins.explorer]\nallow = [\"open:~\"]\n"));
    let g = ed.plugin_grants(p);
    assert_eq!(
        (g.caps, g.default),
        (vec![Capability::from_name("open:~").unwrap()], false)
    );
    // A grant for another file of that name leaves the default.
    ed.load_config(
        "test",
        Some("[plugins.explorer]\npath = \"/cfg/explorer.luau\"\nallow = []\n"),
    );
    assert!(ed.plugin_grants(p).default);
}

#[test]
fn a_user_file_shadowing_a_bundled_name_gets_no_defaults() {
    let (mut ed, _) = editor("abc");
    ed.set_bundled_defaults("explorer", explorer_defaults());
    let p = ed.new_owner("explorer").unwrap();
    ed.set_plugin_source(p, "/home/u/.config/dragon/plugins/explorer");
    let g = ed.plugin_grants(p);
    assert_eq!((g.caps.len(), g.default), (0, false));
    // Nor a plugin with no source at all.
    let q = ed.new_owner("explorer").unwrap();
    assert!(ed.plugin_grants(q).caps.is_empty());
}

#[test]
fn a_run_grant_names_a_program_or_a_directory_of_them() {
    for ok in [
        "run:git",
        "run:/usr/bin/git",
        "run:./problems/",
        "run:~/bin/",
        "run:/opt/x/",
    ] {
        assert!(Capability::from_name(ok).is_some(), "{ok}");
    }
    for bad in [
        "run:",
        "run:./x",
        "run:a b",
        "run:../x/",
        "run:./../x/",
        "run:rel/",
    ] {
        assert!(Capability::from_name(bad).is_none(), "{bad}");
    }
    assert_eq!(
        Capability::from_name("run:./problems/").unwrap().run_dir(),
        Some(GrantDir::Start("problems".into()))
    );
    assert_eq!(Capability::from_name("run:git").unwrap().run_dir(), None);
}
