//! Owners, retirement, and registries that reuse their slots (Stage 12a
//! T1, DECISIONS 122–123).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::*;
use crate::syntax::LanguageInfo;

fn plugin(ed: &mut Editor, name: &str) -> Owner {
    ed.new_owner(name).unwrap()
}

fn language(name: &str) -> LanguageInfo {
    LanguageInfo {
        name: name.to_owned(),
        extensions: vec![format!("{name}x")],
        first_lines: vec![],
    }
}

fn nothing(_: &mut Editor, _: &Context<'_>) -> Effects {
    Effects::default()
}

/// The six registries' slot counts.
fn capacities(ed: &Editor) -> [usize; 6] {
    [
        ed.commands.capacity(),
        ed.hooks.capacity(),
        ed.modes.capacity(),
        ed.options.capacity(),
        ed.namespaces.capacity(),
        ed.languages.capacity(),
    ]
}

#[test]
fn owners_are_allocated_named_and_never_reused() {
    let mut ed = Editor::new(80, 24);
    let a = plugin(&mut ed, "spell");
    let b = plugin(&mut ed, "git");
    assert!(a.get() >= 3 && b.get() > a.get());
    assert_eq!(ed.owner_name(a), Some("spell"));
    assert_eq!(ed.owner_name(Owner::BUILTIN), Some("builtin"));
    ed.remove_owner(a);
    assert_eq!(ed.owner_name(a), None, "retired");
    let c = plugin(&mut ed, "spell");
    assert!(
        c.get() > b.get(),
        "a retired owner's number is not handed out"
    );
}

#[test]
fn a_retired_owner_cannot_register() {
    let mut ed = Editor::new(80, 24);
    let o = plugin(&mut ed, "p");
    ed.remove_owner(o);
    assert_eq!(
        ed.register_command("c", o, "", nothing).unwrap_err(),
        CommandError::Retired(o)
    );
    assert_eq!(
        ed.register_mode("m", o, ModeFlags::default(), CursorShape::Bar)
            .unwrap_err(),
        ModeError::Retired(o)
    );
    assert_eq!(
        ed.register_option("o", o, "", OptionKind::Bool, OptionValue::Bool(true))
            .unwrap_err(),
        OptionError::Retired(o)
    );
    assert_eq!(
        ed.register_namespace("n", o).unwrap_err(),
        MarkerApiError::Retired(o)
    );
    assert_eq!(
        ed.register_language(language("l"), o).unwrap_err(),
        OwnerError::Retired(o)
    );
    assert_eq!(
        ed.subscribe(EventKinds::ALL, o, |_, _| Effects::default())
            .unwrap_err(),
        OwnerError::Retired(o)
    );
    assert_eq!(ed.commands().id("c"), None);
    assert_eq!(ed.modes().id("m"), None);
}

#[test]
fn reloading_a_plugin_a_thousand_times_keeps_capacity_bounded() {
    let mut ed = Editor::new(80, 24);
    let before = capacities(&ed);
    // Per cycle: 3 commands, 2 hooks, 1 mode, 2 options (one of its own,
    // the mode's cursor shape), 1 namespace, 1 language.
    let per_cycle = [3, 2, 1, 2, 1, 1];
    for _ in 0..1000 {
        let o = plugin(&mut ed, "reloaded");
        for name in ["a", "b", "c"] {
            ed.register_command(name, o, "", nothing).unwrap();
        }
        for _ in 0..2 {
            ed.subscribe(EventKinds::ALL, o, |_, _| Effects::default())
                .unwrap();
        }
        ed.register_mode("pm", o, ModeFlags::default(), CursorShape::Bar)
            .unwrap();
        ed.register_option("po", o, "", OptionKind::Bool, OptionValue::Bool(true))
            .unwrap();
        ed.register_namespace("pn", o).unwrap();
        ed.register_language(language("pl"), o).unwrap();
        ed.remove_owner(o);
    }
    let after = capacities(&ed);
    for i in 0..6 {
        assert!(
            after[i] <= before[i] + per_cycle[i],
            "registry {i}: {} slots, from {}",
            after[i],
            before[i]
        );
    }
}

#[test]
fn a_stale_id_never_reaches_a_reused_slot() {
    let mut ed = Editor::new(80, 24);
    let a = plugin(&mut ed, "a");
    let old_cmd = ed.register_command("x", a, "", nothing).unwrap();
    let old_mode = ed
        .register_mode("xm", a, ModeFlags::default(), CursorShape::Bar)
        .unwrap();
    let old_lang = ed.register_language(language("xl"), a).unwrap();
    ed.remove_owner(a);

    let b = plugin(&mut ed, "b");
    let ran = Rc::new(Cell::new(false));
    let r = Rc::clone(&ran);
    let new_cmd = ed
        .register_command("y", b, "", move |_, _| {
            r.set(true);
            Effects::default()
        })
        .unwrap();
    let flags = ModeFlags {
        extend: true,
        ..ModeFlags::default()
    };
    let new_mode = ed.register_mode("ym", b, flags, CursorShape::Bar).unwrap();
    let new_lang = ed.register_language(language("yl"), b).unwrap();
    assert_eq!(new_cmd.0.index, old_cmd.0.index, "the slot was reused");
    assert_eq!(new_mode.0.index, old_mode.0.index);
    assert_eq!(new_lang.0.index, old_lang.0.index);

    assert!(ed.commands().info(old_cmd).is_none());
    let fx = ed.run(old_cmd, &Context::default());
    assert!(!ran.get(), "the new occupant did not run");
    assert!(
        fx.message && ed.message().contains("no command"),
        "{}",
        ed.message()
    );
    assert!(ed.modes().info(old_mode).is_none());
    assert_eq!(ed.modes().flags(old_mode), ed.modes().flags(ModeId::NORMAL));
    assert!(ed.language_info(old_lang).is_none());
}

#[test]
fn hooks_deliver_in_subscription_order_across_slot_reuse() {
    let mut ed = Editor::new(80, 24);
    let o = plugin(&mut ed, "p");
    let log = Rc::new(RefCell::new(Vec::new()));
    let sub = |ed: &mut Editor, name: &'static str| {
        let l = Rc::clone(&log);
        ed.subscribe(EventKinds::ALL, o, move |_, _| {
            l.borrow_mut().push(name);
            Effects::default()
        })
        .unwrap()
    };
    let h1 = sub(&mut ed, "h1");
    sub(&mut ed, "h2");
    sub(&mut ed, "h3");
    assert!(ed.unsubscribe(h1));
    let h4 = sub(&mut ed, "h4");
    assert_eq!(h4.0.index, h1.0.index, "h4 took h1's slot");
    let doc = ed.open(Text::from(""), None);
    ed.open_view(doc).unwrap();
    ed.flush_events();
    assert_eq!(*log.borrow(), ["h2", "h3", "h4"]);
}

#[test]
fn a_hook_changing_subscriptions_mid_batch_is_delivered_once() {
    let mut ed = Editor::new(80, 24);
    let o = plugin(&mut ed, "p");
    let log = Rc::new(RefCell::new(Vec::new()));
    let h2_id: Rc<Cell<Option<HookId>>> = Rc::default();
    let (l, h2) = (Rc::clone(&log), Rc::clone(&h2_id));
    let once = Cell::new(true);
    ed.subscribe(EventKinds::ALL, o, move |ed, _| {
        l.borrow_mut().push("h1");
        if once.replace(false) {
            ed.unsubscribe(h2.get().unwrap());
            let l5 = Rc::clone(&l);
            ed.subscribe(EventKinds::ALL, o, move |_, _| {
                l5.borrow_mut().push("h5");
                Effects::default()
            })
            .unwrap();
        }
        Effects::default()
    })
    .unwrap();
    let l = Rc::clone(&log);
    h2_id.set(Some(
        ed.subscribe(EventKinds::ALL, o, move |_, _| {
            l.borrow_mut().push("h2");
            Effects::default()
        })
        .unwrap(),
    ));
    let doc = ed.open(Text::from(""), None);
    let view = ed.open_view(doc).unwrap();
    ed.flush_events();
    assert_eq!(*log.borrow(), ["h1"], "h2 removed, h5 not in this batch");
    log.borrow_mut().clear();
    ed.close_view(view).unwrap();
    ed.flush_events();
    assert_eq!(*log.borrow(), ["h1", "h5"]);
}

#[test]
fn removing_its_own_owner_inside_its_command_finishes_cleanly() {
    let mut ed = Editor::new(80, 24);
    let o = plugin(&mut ed, "p");
    let refused = Rc::new(Cell::new(None));
    let r = Rc::clone(&refused);
    let c = ed
        .register_command("c", o, "", move |ed, _| {
            ed.remove_owner(o);
            r.set(Some(ed.register_command("again", o, "", nothing).is_err()));
            Effects::default()
        })
        .unwrap();
    ed.run(c, &Context::default());
    assert_eq!(refused.get(), Some(true));
    assert_eq!(ed.commands().id("c"), None);
    assert_eq!(ed.commands().id("again"), None);
}

#[test]
fn delivery_cost_does_not_grow_with_removed_hooks() {
    let mut ed = Editor::new(80, 24);
    let o = plugin(&mut ed, "p");
    for _ in 0..3 {
        ed.subscribe(EventKinds::ALL, o, |_, _| Effects::default())
            .unwrap();
    }
    for _ in 0..10_000 {
        let h = ed
            .subscribe(EventKinds::ALL, o, |_, _| Effects::default())
            .unwrap();
        ed.unsubscribe(h);
    }
    let doc = ed.open(Text::from(""), None);
    ed.open_view(doc).unwrap();
    ed.flush_events();
    // The editor's own view hook, and the three.
    assert_eq!(ed.hooks.live(), 4);
    assert_eq!(ed.hooks.scanned, 4, "only live subscribers are scanned");
    assert!(ed.hooks.capacity() <= 5);
}

#[test]
fn a_plugin_binds_keys_by_command_name_until_it_is_removed() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc"), None);
    let view = ed.open_view(doc).unwrap();
    let o = plugin(&mut ed, "p");
    let hit = Rc::new(Cell::new(0));
    let h = Rc::clone(&hit);
    ed.register_command("ping", o, "", move |_, cx| {
        h.set(h.get() + cx.count());
        Effects::default()
    })
    .unwrap();
    ed.bind_keys(o, ModeId::NORMAL, &[("Q", "ping"), ("g Q", "ping")])
        .unwrap();
    crate::editor::test_keys::press(&mut ed, "Q 3 g Q");
    assert_eq!(hit.get(), 4, "one, then three");
    assert!(matches!(
        ed.bind_keys(o, ModeId::NORMAL, &[("Q", "no-such-command")]),
        Err(BindError::UnknownCommand(_))
    ));
    assert!(matches!(
        ed.bind_keys(o, ModeId::NORMAL, &[("not a key!", "ping")]),
        Err(BindError::Keys { .. })
    ));
    ed.remove_owner(o);
    crate::editor::test_keys::press(&mut ed, "Q");
    assert_eq!(hit.get(), 4, "the layer went with its owner");
    assert_eq!(
        ed.bind_keys(o, ModeId::NORMAL, &[("Q", "move-left")]),
        Err(BindError::Retired(o))
    );
    assert!(ed.view(view).is_some());
}
