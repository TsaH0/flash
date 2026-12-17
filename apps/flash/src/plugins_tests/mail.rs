//! The mail plugin, with a fake notmuch and sendmail.

use super::*;

/// The text of pane `i` of the panel with `panes` panes.
fn panel_text(ed: &Editor, panes: usize, i: usize) -> String {
    let p = ed
        .panels()
        .find(|p| p.panes.len() == panes)
        .expect("the panel");
    let v = p.panes[i - 1].0;
    ed.document(ed.view(v).unwrap().doc())
        .unwrap()
        .text()
        .to_string()
}

/// Another plugin's draft through the `mail` service, with an empty
/// body: it opens, the cursor at the body (its end).
#[test]
fn mail_composes_for_another_plugin_with_an_empty_body() {
    let (_d, t, mut ed, mut plugins) = mail_session();
    let other = t.join("other.luau");
    fs::write(
        &other,
        r#"local ed = ...
        ed:command("other-mail", "", function(ed)
            ed:run("mail-compose")
            ed:service("mail").compose(ed, "a@b", "s", "")
        end)"#,
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: other });
    ed.run_named("other-mail", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.run_named("other-mail", &Context::default());
    pump(&mut ed, &mut plugins);
    let v = ed.focus().unwrap();
    let text = focused_text(&ed);
    assert!(
        text.ends_with("--text follows this line--\n"),
        "{text:?} {}",
        ed.message()
    );
    assert_eq!(ed.cursor_position(v), Some(text.len()), "{}", ed.message());
}

#[test]
fn mail_lists_threads_reads_one_tags_and_replies() {
    let (_d, t, mut ed, mut plugins) = mail_session();
    keys(&mut ed, &mut plugins, "space i");
    let list = panel_text(&ed, 2, 1);
    assert_eq!(
        list,
        "Today 10:00  Alice, Bob           (2) Plans\nYest. 09:00  Carol                Old news  (flagged)",
        "{}",
        ed.message()
    );
    // The thread: both messages, the HTML one as text, its attachment.
    let thread = panel_text(&ed, 2, 2);
    assert!(
        thread.starts_with("From: Alice <alice@x>\nTo: Me <me@here>\n")
            && thread.contains("\nLunch?\n")
            && thread.contains("Yes & noon")
            && thread.ends_with("[attachment: menu.pdf (application/pdf)]"),
        "{thread}"
    );
    let log = || fs::read_to_string(t.join("notmuch.log")).unwrap();
    assert!(
        log().contains(
            "search --format=json --output=summary --sort=newest-first --limit=200 tag:inbox"
        ),
        "{}",
        log()
    );
    // Read: the unread tag goes.
    keys(&mut ed, &mut plugins, "ret");
    assert!(log().contains("tag -unread -- thread:0001"), "{}", log());
    // Reply all from the thread pane: to Bob, Alice and Dan copied, me not.
    keys(&mut ed, &mut plugins, "R");
    let draft = panel_text(&ed, 1, 1);
    assert!(
        draft.starts_with(
            "From: Me <me@here>\nTo: Bob <bob@x>\nCc: alice@x, dan@x\nSubject: Re: Plans\n--text follows this line--\n"
        ),
        "{draft}"
    );
    assert!(
        draft.contains("Bob <bob@x> wrote:\n> Yes & noon"),
        "{draft}"
    );
    // The separator cannot be edited.
    let sep = draft.find("--text").unwrap();
    let v = ed.focus().unwrap();
    ed.set_selection(v, flash_core::Selection::point(sep + 2))
        .unwrap();
    keys(&mut ed, &mut plugins, "i x esc");
    assert!(ed.message().contains("read-only"), "{}", ed.message());
    // Written and sent.
    let body = draft.find("\n\nOn ").unwrap() + 1;
    ed.set_selection(v, flash_core::Selection::point(body))
        .unwrap();
    keys(
        &mut ed,
        &mut plugins,
        "i N o o n space i s space g o o d . esc",
    );
    // Sent twice before the program has run (a slow sendmail, C-c C-c
    // pressed again): it goes once.
    for _ in 0..2 {
        ed.run_named(
            "mail-do",
            &Context {
                arg: Some("send"),
                ..Context::default()
            },
        );
    }
    pump(&mut ed, &mut plugins);
    let sent = fs::read_to_string(t.join("sent.eml")).unwrap();
    assert_eq!(fs::read_to_string(t.join("sendargs")).unwrap(), "-t -i\n");
    for want in [
        "From: Me <me@here>\r\n",
        "To: Bob <bob@x>\r\n",
        "Cc: alice@x, dan@x\r\n",
        "Subject: Re: Plans\r\n",
        "In-Reply-To: <m2@x>\r\n",
        "References: <m1@x> <m2@x>\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n\r\nNoon is good.\r\nOn Tue",
    ] {
        assert!(sent.contains(want), "{want:?} in {sent}");
    }
    assert!(sent.contains("\r\nMessage-ID: <") && sent.contains("\r\nDate: "));
    assert!(log().contains("tag +replied -- id:m2@x"), "{}", log());
    assert_eq!(ed.panels().count(), 1, "the draft closed");
    // Archive the thread from the list.
    let list_view = ed.panels().next().unwrap().panes[0].0;
    ed.set_focus(list_view).unwrap();
    keys(&mut ed, &mut plugins, "a");
    assert!(
        log().contains("tag -inbox -unread -- thread:0001"),
        "{}",
        log()
    );
}

/// A send that ends after another draft was opened leaves that draft open
/// (the send's program is held here until the second draft is open, which a
/// fast fake sendmail never allowed).
#[test]
fn a_send_ending_after_another_draft_opened_leaves_it_open() {
    let (_d, t, mut ed, mut plugins) = mail_session();
    keys(&mut ed, &mut plugins, "space I");
    let v = ed.focus().unwrap();
    let to = panel_text(&ed, 1, 1).find("To: ").unwrap() + 4;
    ed.set_selection(v, flash_core::Selection::point(to))
        .unwrap();
    keys(&mut ed, &mut plugins, "i a @ b esc");
    ed.run_named(
        "mail-do",
        &Context {
            arg: Some("send"),
            ..Context::default()
        },
    );
    plugins.resume_due(&mut ed);
    // The send's program, not run yet.
    let held = ed.take_requests();
    assert!(
        held.iter()
            .any(|r| matches!(r, flash_core::Request::PluginIo { .. })),
        "{held:?}"
    );
    keys(&mut ed, &mut plugins, "space I");
    let draft = panel_text(&ed, 1, 1);
    assert!(draft.contains("To: \n"), "a new, empty draft: {draft}");
    for r in held {
        if let flash_core::Request::PluginIo { by, ticket, op } = r {
            plugins.serve_io(&mut ed, by, ticket, op, None);
        }
    }
    pump(&mut ed, &mut plugins);
    assert!(
        fs::read_to_string(t.join("sent.eml"))
            .unwrap()
            .contains("To: a@b\r\n")
    );
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    assert_eq!(panel_text(&ed, 1, 1), draft, "the new draft stayed");
}

#[test]
fn a_mail_without_a_recipient_is_not_sent() {
    let (_d, t, mut ed, mut plugins) = mail_session();
    keys(&mut ed, &mut plugins, "space I");
    keys(&mut ed, &mut plugins, "C-c C-c");
    assert_eq!(ed.message(), "mail: no To");
    assert!(!t.join("sent.eml").exists());
    // A subject with non-ASCII is an encoded word.
    let v = ed.focus().unwrap();
    let text = panel_text(&ed, 1, 1);
    let to = text.find("To: ").unwrap() + 4;
    ed.set_selection(v, flash_core::Selection::point(to))
        .unwrap();
    keys(&mut ed, &mut plugins, "i a @ b esc");
    let text = panel_text(&ed, 1, 1);
    let subject = text.find("Subject: ").unwrap() + 9;
    ed.set_selection(v, flash_core::Selection::point(subject))
        .unwrap();
    keys(&mut ed, &mut plugins, "i é esc C-c C-c");
    let sent = fs::read_to_string(t.join("sent.eml")).unwrap();
    assert!(sent.contains("To: a@b\r\n"), "{sent}");
    assert!(sent.contains("Subject: =?UTF-8?B?w6k=?=\r\n"), "{sent}");
}

#[test]
fn the_agent_asks_through_its_prompt() {
    let (_d, _t, fake, mut ed, mut plugins, rx) = agent_session();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    keys(&mut ed, &mut plugins, "i");
    assert!(ed.prompt().is_some(), "{}", ed.message());
    keys(&mut ed, &mut plugins, "h i ret");
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("turns")
    });
    assert!(pane(&ed, 1).contains("▶ You"), "{}", pane(&ed, 1));
}
