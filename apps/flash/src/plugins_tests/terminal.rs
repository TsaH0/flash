//! `ed:terminal`, and the bundled terminal plugin.

use super::*;

/// A session whose plugin `p` (granted `allow`, plus reads of its
/// directory) runs `source`, with a real terminal host; and its channel.
fn terminal_session(
    source: &str,
    allow: &str,
) -> (
    tempfile::TempDir,
    Editor,
    Plugins,
    std::sync::mpsc::Receiver<crate::terminals::TermMsg>,
) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let plugin = t.join("p.luau");
    fs::write(&plugin, source).unwrap();
    let mut ed = editor();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.p]\npath = \"{}\"\nallow = [{allow}\"fs.read:{}\"]\n",
            plugin.display(),
            t.display()
        )),
    );
    assert_eq!(ed.config_errors(), []);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    let (tx, rx) = std::sync::mpsc::channel();
    plugins.set_terminals(crate::terminals::Terminals::new(move |m| {
        tx.send(m).is_ok()
    }));
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: plugin });
    (dir, ed, plugins, rx)
}

/// Pumps plugin work and terminal messages until `done` holds (or 5 s).
fn term_until(
    ed: &mut Editor,
    plugins: &mut Plugins,
    rx: &std::sync::mpsc::Receiver<crate::terminals::TermMsg>,
    done: impl Fn(&Editor) -> bool,
) {
    let start = std::time::Instant::now();
    loop {
        pump(ed, plugins);
        plugins.refresh_terminals(ed);
        if done(ed) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{}; focused terminal:\n{}",
            ed.message(),
            focused_terminal(ed)
        );
        if let Ok(crate::terminals::TermMsg::Exit(doc, code)) =
            rx.recv_timeout(Duration::from_millis(20))
        {
            plugins.terminal_exit(ed, doc, code);
        }
    }
}

/// The text of the terminal shown in the focused pane.
fn focused_terminal(ed: &Editor) -> String {
    let Some(doc) = ed.focus().and_then(|v| ed.view(v)).map(|v| v.doc()) else {
        return String::new();
    };
    ed.terminal_screen(doc).map_or_else(String::new, |s| {
        (0..s.rows).map(|y| s.row_text(y) + "\n").collect()
    })
}

const TERMINAL_PLUGIN: &str = r#"local ed = ...
    ed:command("go", "", function(ed)
        T = ed:terminal({
            cmd = { "sh" },
            env = { PS1 = "$ " },
            on_exit = function(ed, code) ed:notify("exit " .. tostring(code)) end,
        })
        P = ed:panel({ kind = "dock", panes = { { buffer = T } } })
        ed:terminal_enter(ed:panel_pane(P, 1))
    end)
    ed:command("send", "", function(ed) ed:terminal_send(T, "echo sent\r") end)
    ed:command("kill", "", function(ed) ed:terminal_kill(T) end)
    ed:command("steal", "", function(ed)
        local b = ed:buffer({ name = "x" })
        local ok, e = pcall(ed.terminal_send, ed, b, "x")
        ed:notify(tostring(e):match("not a terminal of this plugin's") or tostring(e))
    end)"#;

#[test]
fn terminal_needs_run_grant() {
    let (_d, mut ed, mut plugins, rx) = terminal_session(TERMINAL_PLUGIN, "");
    ed.run_named("go", &Context::default());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        ed.message().starts_with("exit")
    });
    assert_eq!(ed.message(), "exit nil");
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    assert_eq!(ed.terminal_screen(doc).unwrap().exited, Some(None));
}

#[test]
fn keys_and_sends_reach_the_program_and_exit_calls_on_exit() {
    let (_d, mut ed, mut plugins, rx) = terminal_session(TERMINAL_PLUGIN, "\"run:sh\", ");
    ed.run_named("go", &Context::default());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).starts_with('$')
    });
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // Typed keys go to the shell.
    keys(&mut ed, &mut plugins, "e c h o space t y p e d ret");
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).lines().any(|l| l == "typed")
    });
    ed.run_named("send", &Context::default());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).lines().any(|l| l == "sent")
    });
    ed.run_named("steal", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.message(), "not a terminal of this plugin's");
    keys(&mut ed, &mut plugins, "e x i t space 5 ret");
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        ed.message().starts_with("exit")
    });
    assert_eq!(ed.message(), "exit 5");
}

#[test]
fn terminal_kill_ends_the_program_and_keeps_the_buffer() {
    let (_d, mut ed, mut plugins, rx) = terminal_session(TERMINAL_PLUGIN, "\"run:sh\", ");
    ed.run_named("go", &Context::default());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).starts_with('$')
    });
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    ed.run_named("kill", &Context::default());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        ed.message().starts_with("exit")
    });
    assert!(ed.terminal_screen(doc).unwrap().exited.is_some());
    assert!(ed.document(doc).is_some(), "the buffer stays");
}

#[test]
fn unload_kills_terminal() {
    let (_d, mut ed, mut plugins, rx) = terminal_session(TERMINAL_PLUGIN, "\"run:sh\", ");
    ed.run_named("go", &Context::default());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).starts_with('$')
    });
    let owner = plugins.host().unwrap().owner("p").unwrap();
    assert_eq!(plugins.terminals().unwrap().running(owner), 1);
    plugins.serve(
        &mut ed,
        Owner::BUILTIN,
        PluginOp::Unload { name: "p".into() },
    );
    // Its buffer closed with it, and its program goes.
    let start = std::time::Instant::now();
    while plugins.terminals().unwrap().running(owner) > 0 {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "unload kills its terminal"
        );
        if let Ok(crate::terminals::TermMsg::Exit(doc, code)) =
            rx.recv_timeout(Duration::from_millis(20))
        {
            plugins.terminal_exit(&mut ed, doc, code);
        }
    }
}

/// The bundled plugins started in a temporary start directory, with real
/// terminals, `sh` as the shell, and `lazygit` a stub script there: it
/// says so, echoes `esc` as `got-esc`, and exits on `q`.
fn terminal_plugin_session() -> (
    tempfile::TempDir,
    Editor,
    Plugins,
    std::sync::mpsc::Receiver<crate::terminals::TermMsg>,
) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let stub = t.join("lazygit");
    fs::write(
        &stub,
        "#!/bin/sh\nstty -icanon -echo min 1\necho lazygit-stub\nesc=$(printf '\\033')\n\
         while :; do c=$(dd bs=1 count=1 2>/dev/null)\n\
         case \"$c\" in q) exit 0;; \"$esc\") echo got-esc;; esac; done\n",
    )
    .unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    let mut ed = Editor::new(100, 30);
    let doc = ed.open(Text::from("abc"), None);
    ed.open_view(doc).unwrap();
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    plugins.set_shell("sh");
    plugins.which.insert("lazygit".into(), Some(stub));
    let (tx, rx) = std::sync::mpsc::channel();
    plugins.set_terminals(crate::terminals::Terminals::new(move |m| {
        tx.send(m).is_ok()
    }));
    plugins.load_init(&mut ed, None);
    plugins.serve_startup(&mut ed);
    (dir, ed, plugins, rx)
}

/// The panels open, by title.
fn panel_titles(ed: &Editor) -> Vec<String> {
    ed.panels().map(|p| p.title.to_string()).collect()
}

#[test]
fn ctrl_slash_toggles_shell_dock_and_the_same_shell_comes_back() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    keys(&mut ed, &mut plugins, "C-/");
    assert_eq!(panel_titles(&ed), ["terminal"], "{}", ed.message());
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    type_at_prompt(
        &mut ed,
        &mut plugins,
        &rx,
        "x = 4 2 ; e c h o space $ x ret",
    );
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).lines().any(|l| l == "42")
    });
    let shell = ed.view(ed.focus().unwrap()).unwrap().doc();
    // C-_ (what many terminals send for C-/) hides it, from terminal mode.
    keys(&mut ed, &mut plugins, "C-_");
    assert!(panel_titles(&ed).is_empty());
    assert_ne!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // The same shell, its variable still set.
    keys(&mut ed, &mut plugins, "C-/");
    assert_eq!(ed.view(ed.focus().unwrap()).unwrap().doc(), shell);
    type_at_prompt(&mut ed, &mut plugins, &rx, "e c h o space $ x $ x ret");
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).lines().any(|l| l == "4242")
    });
    // `esc esc` leaves terminal mode; `i` goes back in.
    keys(&mut ed, &mut plugins, "esc esc");
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    keys(&mut ed, &mut plugins, "i");
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
}

#[test]
fn shell_exit_closes_dock() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    keys(&mut ed, &mut plugins, "C-/");
    let shell = ed.view(ed.focus().unwrap()).unwrap().doc();
    keys(&mut ed, &mut plugins, "e x i t ret");
    term_until(&mut ed, &mut plugins, &rx, |ed| panel_titles(ed).is_empty());
    assert!(ed.document(shell).is_none(), "its buffer goes");
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    // A new shell next time.
    keys(&mut ed, &mut plugins, "C-/");
    assert_eq!(panel_titles(&ed), ["terminal"]);
    assert_ne!(ed.view(ed.focus().unwrap()).unwrap().doc(), shell);
}

#[test]
fn space_g_opens_lazygit_float_whose_esc_goes_at_once_and_q_closes_it() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    keys(&mut ed, &mut plugins, "space G");
    assert_eq!(panel_titles(&ed), ["lazygit"], "{}", ed.message());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).contains("lazygit-stub")
    });
    // No timeout passes: `esc` is sent as it is pressed.
    keys(&mut ed, &mut plugins, "esc");
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).contains("got-esc")
    });
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    keys(&mut ed, &mut plugins, "q");
    term_until(&mut ed, &mut plugins, &rx, |ed| panel_titles(ed).is_empty());
}

/// The document the focused view shows.
fn focused_doc(ed: &Editor) -> flash_core::DocumentId {
    ed.view(ed.focus().unwrap()).unwrap().doc()
}

/// Types `typed` at the focused shell's prompt, once it shows one. Keys
/// sent sooner are echoed before the prompt is printed, and the command's
/// output then follows the prompt on its line.
fn type_at_prompt(
    ed: &mut Editor,
    plugins: &mut Plugins,
    rx: &std::sync::mpsc::Receiver<crate::terminals::TermMsg>,
    typed: &str,
) {
    term_until(ed, plugins, rx, |ed| {
        focused_terminal(ed).trim_end().ends_with(['$', '#'])
    });
    keys(ed, plugins, typed);
}

/// Pumps terminal messages until the shell in the focused pane printed
/// `line` as a line of its own.
fn shell_printed(
    ed: &mut Editor,
    plugins: &mut Plugins,
    rx: &std::sync::mpsc::Receiver<crate::terminals::TermMsg>,
    line: &str,
) {
    term_until(ed, plugins, rx, |ed| {
        focused_terminal(ed).lines().any(|l| l.trim_end() == line)
    });
}

#[test]
fn alt_t_n_opens_a_shell_tab_that_the_buffer_list_and_tab_keys_come_back_to() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    let file_view = ed.focus().unwrap();
    let file = focused_doc(&ed);
    keys(&mut ed, &mut plugins, "A-t n");
    assert_eq!(
        ed.tiles().len(),
        1,
        "a tab takes the tile: {}",
        ed.message()
    );
    let tab = focused_doc(&ed);
    assert!(ed.is_terminal(tab));
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    type_at_prompt(
        &mut ed,
        &mut plugins,
        &rx,
        "x = 4 2 ; e c h o space $ x ret",
    );
    shell_printed(&mut ed, &mut plugins, &rx, "42");
    // C-\ leaves the terminal mode: keys act on the editor again.
    keys(&mut ed, &mut plugins, "C-\\");
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    // The previous buffer in the tile: the file, in its own view.
    keys(&mut ed, &mut plugins, "A-t h");
    assert_eq!(ed.focus(), Some(file_view));
    assert_eq!(focused_doc(&ed), file);
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    // Back to the tab: the same shell, taking keys at once.
    keys(&mut ed, &mut plugins, "A-t l");
    assert_eq!(focused_doc(&ed), tab);
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    type_at_prompt(&mut ed, &mut plugins, &rx, "e c h o space $ x $ x ret");
    shell_printed(&mut ed, &mut plugins, &rx, "4242");
    // The buffer picker lists it by name.
    keys(&mut ed, &mut plugins, "C-\\ space b");
    let picker = ed.picker().expect("the buffer picker");
    let names: Vec<String> = (0..picker.total())
        .filter_map(|i| picker.item(i).map(|it| it.label.clone()))
        .collect();
    assert!(names.iter().any(|n| n == "terminal 1"), "{names:?}");
    keys(&mut ed, &mut plugins, "esc");
}

#[test]
fn alt_p_n_opens_a_shell_pane_beside_and_alt_keys_move_between_panes() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    let file_view = ed.focus().unwrap();
    // The Ctrl prefixes are not the multiplexer's (Alt).
    keys(&mut ed, &mut plugins, "C-p n C-t n");
    assert_eq!(ed.tiles().len(), 1);
    assert_eq!(ed.focus(), Some(file_view));
    // 100 × 29: wider than twice its height, so beside.
    keys(&mut ed, &mut plugins, "A-p n");
    assert_eq!(ed.tiles().len(), 2, "{}", ed.message());
    let pane = ed.focus().unwrap();
    assert_ne!(pane, file_view);
    let (f, p) = (ed.tiles()[0].1, ed.tiles()[1].1);
    assert!(p.x > f.x && p.y == f.y, "beside: {f:?} {p:?}");
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    type_at_prompt(&mut ed, &mut plugins, &rx, "e c h o space p a n e ret");
    shell_printed(&mut ed, &mut plugins, &rx, "pane");
    // A-h from the terminal: to the file, in normal mode.
    keys(&mut ed, &mut plugins, "A-h");
    assert_eq!(ed.focus(), Some(file_view));
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    // A-l back: the pane takes keys again.
    keys(&mut ed, &mut plugins, "A-l");
    assert_eq!(ed.focus(), Some(pane));
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // A-p h / A-p l do the same.
    keys(&mut ed, &mut plugins, "A-p h");
    assert_eq!(ed.focus(), Some(file_view));
    keys(&mut ed, &mut plugins, "A-p l");
    assert_eq!(ed.focus(), Some(pane));
    // Another pane, from the terminal with A-n: about 50 × 29, so below.
    keys(&mut ed, &mut plugins, "A-n");
    assert_eq!(ed.tiles().len(), 3, "{}", ed.message());
    let below = ed.focus().unwrap();
    let r = ed.tiles().iter().find(|(v, _)| *v == pane).unwrap().1;
    let b = ed.tiles().iter().find(|(v, _)| *v == below).unwrap().1;
    assert!(b.y > r.y && b.x == r.x, "below: {r:?} {b:?}");
    let owner = plugins.host().unwrap().owner("terminal").unwrap();
    assert_eq!(plugins.terminals().unwrap().running(owner), 2);
    // A-p x closes the focused pane, and its shell ends.
    let below_doc = focused_doc(&ed);
    keys(&mut ed, &mut plugins, "A-p x");
    assert_eq!(ed.tiles().len(), 2);
    assert!(ed.document(below_doc).is_none());
    term_until(&mut ed, &mut plugins, &rx, |_| true);
    let start = std::time::Instant::now();
    while plugins.terminals().unwrap().running(owner) > 1 {
        assert!(start.elapsed() < Duration::from_secs(5), "the shell ends");
        if let Ok(crate::terminals::TermMsg::Exit(doc, code)) =
            rx.recv_timeout(Duration::from_millis(20))
        {
            plugins.terminal_exit(&mut ed, doc, code);
        }
    }
}

#[test]
fn a_tab_whose_shell_exits_gives_the_tile_back_and_alt_t_x_closes_one() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    let file_view = ed.focus().unwrap();
    keys(&mut ed, &mut plugins, "A-t n");
    let first = focused_doc(&ed);
    keys(&mut ed, &mut plugins, "e x i t ret");
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        ed.document(first).is_none()
    });
    assert_eq!(ed.focus(), Some(file_view), "the file is shown again");
    assert_eq!(ed.tiles().len(), 1);
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    // A-t x ends a tab from the terminal mode.
    keys(&mut ed, &mut plugins, "A-t n");
    let second = focused_doc(&ed);
    assert_ne!(second, first);
    keys(&mut ed, &mut plugins, "A-t x");
    assert!(ed.document(second).is_none());
    assert_eq!(ed.focus(), Some(file_view));
    // A-t x on a tab in a split keeps the split: the tile shows the
    // previous buffer, as closing a tab (not a pane) should.
    keys(&mut ed, &mut plugins, "A-p r");
    assert_eq!(ed.tiles().len(), 2);
    let pane_shell = focused_doc(&ed);
    keys(&mut ed, &mut plugins, "A-t n");
    let third = focused_doc(&ed);
    keys(&mut ed, &mut plugins, "A-t x");
    assert!(ed.document(third).is_none());
    assert_eq!(ed.tiles().len(), 2, "the tile stays");
    assert_eq!(focused_doc(&ed), pane_shell, "showing the previous buffer");
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // A-p x closes the pane itself.
    keys(&mut ed, &mut plugins, "A-p x");
    assert_eq!(ed.tiles().len(), 1);
    assert_eq!(ed.focus(), Some(file_view));
    // The name is free again: the next tab is "terminal 1".
    keys(&mut ed, &mut plugins, "A-t n");
    assert_eq!(
        ed.document(focused_doc(&ed)).unwrap().name(),
        Some("terminal 1")
    );
}

#[test]
fn the_dock_still_toggles_and_c_backslash_leaves_it() {
    let (_d, mut ed, mut plugins, _rx) = terminal_plugin_session();
    keys(&mut ed, &mut plugins, "C-/");
    assert_eq!(panel_titles(&ed), ["terminal"]);
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    keys(&mut ed, &mut plugins, "C-\\");
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    // A-p x on the dock closes it and its shell.
    keys(&mut ed, &mut plugins, "A-p x");
    assert!(panel_titles(&ed).is_empty());
}

#[test]
fn alt_keys_work_with_alt_held_or_typed_slowly_and_ctrl_hjkl_move_between_panes() {
    let (_d, mut ed, mut plugins, _rx) = terminal_plugin_session();
    let file_view = ed.focus().unwrap();
    // Alt held for the second key too.
    keys(&mut ed, &mut plugins, "A-p A-r");
    assert_eq!(ed.tiles().len(), 2, "{}", ed.message());
    let right = ed.focus().unwrap();
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // C-h / C-l, from the terminal and from normal mode.
    keys(&mut ed, &mut plugins, "C-h");
    assert_eq!(ed.focus(), Some(file_view));
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    keys(&mut ed, &mut plugins, "C-l");
    assert_eq!(ed.focus(), Some(right));
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // A pane below the right one: C-k up to it, C-j down again.
    keys(&mut ed, &mut plugins, "A-p A-d");
    assert_eq!(ed.tiles().len(), 3, "{}", ed.message());
    let below = ed.focus().unwrap();
    keys(&mut ed, &mut plugins, "C-k");
    assert_eq!(ed.focus(), Some(right));
    keys(&mut ed, &mut plugins, "C-j");
    assert_eq!(ed.focus(), Some(below));
    keys(&mut ed, &mut plugins, "A-p A-x");
    assert_eq!(ed.tiles().len(), 2);
    // Tabs with Alt held: new, previous, next, close.
    keys(&mut ed, &mut plugins, "A-t A-n");
    let tab = focused_doc(&ed);
    assert_eq!(ed.tiles().len(), 2, "a tab takes the tile");
    keys(&mut ed, &mut plugins, "A-t A-h");
    assert_ne!(focused_doc(&ed), tab);
    keys(&mut ed, &mut plugins, "A-t A-l");
    assert_eq!(focused_doc(&ed), tab);
    keys(&mut ed, &mut plugins, "A-t A-x");
    assert!(ed.document(tab).is_none());
    assert_eq!(ed.tiles().len(), 2, "the tile stays");
    // From a terminal, a person's pause between `A-p` and `x` (600 ms,
    // over the lone `esc`'s 200) still closes the pane.
    keys(&mut ed, &mut plugins, "C-l");
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    let t0 = ed.now();
    let later = flash_core::Timestamp::from_nanos(t0.as_nanos() + 600_000_000);
    ed.handle_at(
        &flash_core::Event::Key(flash_core::parse_key("A-p").unwrap()),
        t0,
    );
    pump(&mut ed, &mut plugins);
    ed.tick_at(later);
    ed.handle_at(
        &flash_core::Event::Key(flash_core::parse_key("x").unwrap()),
        later,
    );
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.tiles().len(), 1, "{}", ed.message());
    assert_eq!(ed.focus(), Some(file_view));
}

#[test]
fn alt_t_x_on_the_only_buffer_closes_like_a_pane_and_never_leaves_no_view() {
    // Regression: with nothing else for the tile to show, the tab's buffer
    // was closed under its last view, leaving no view at all (and no quit).
    let (_d, mut ed, mut plugins, _rx) = terminal_plugin_session();
    let file = focused_doc(&ed);
    keys(&mut ed, &mut plugins, "A-p r");
    let shell = focused_doc(&ed);
    ed.close_document(file).unwrap();
    assert_eq!(ed.documents().count(), 1, "only the shell is left");
    ed.run_named("terminal-tab-close", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(ed.document(shell).is_none(), "{}", ed.message());
    // As `A-p x` (and `C-w q`) on the last view: Flash quits.
    assert!(ed.should_quit(), "{}", ed.message());
}

#[test]
fn the_alt_keys_work_from_insert_mode_in_a_file() {
    let (_d, mut ed, mut plugins, _rx) = terminal_plugin_session();
    let file_view = ed.focus().unwrap();
    keys(&mut ed, &mut plugins, "i");
    assert_eq!(ed.input_mode(), flash_core::ModeId::INSERT);
    keys(&mut ed, &mut plugins, "A-p r");
    assert_eq!(ed.tiles().len(), 2, "{}", ed.message());
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // Back to the file: it is still in insert mode, and typing edits it.
    keys(&mut ed, &mut plugins, "A-h");
    assert_eq!(ed.focus(), Some(file_view));
    assert_eq!(ed.input_mode(), flash_core::ModeId::INSERT);
    keys(&mut ed, &mut plugins, "z");
    let text = ed.document(focused_doc(&ed)).unwrap().text().to_string();
    assert!(text.starts_with('z'), "{text}");
    // A tab from insert mode, held Alt.
    keys(&mut ed, &mut plugins, "A-t A-n");
    assert!(ed.is_terminal(focused_doc(&ed)));
    assert_eq!(ed.tiles().len(), 2);
}

/// Threads of this process (Linux): printed by the leak test below, for
/// a run of it alone (`--test-threads=1`); other tests' threads make it
/// no assertion.
fn thread_count() -> usize {
    fs::read_dir("/proc/self/task").map_or(0, |d| d.count())
}

#[test]
fn opening_and_closing_many_panes_and_tabs_leaves_nothing_behind() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    // Load the plugin (and its hook) first: the baseline includes it.
    keys(&mut ed, &mut plugins, "A-t n A-t x");
    let owner = plugins.host().unwrap().owner("terminal").unwrap();
    let drain = |ed: &mut Editor, plugins: &mut Plugins| {
        let start = std::time::Instant::now();
        while plugins.terminals().unwrap().running(owner) > 0 {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "every shell ends"
            );
            if let Ok(crate::terminals::TermMsg::Exit(doc, code)) =
                rx.recv_timeout(Duration::from_millis(20))
            {
                plugins.terminal_exit(ed, doc, code);
            }
            pump(ed, plugins);
        }
        // Exits reported after the last one was seen: none are left.
        while let Ok(m) = rx.recv_timeout(Duration::from_millis(50)) {
            if let crate::terminals::TermMsg::Exit(doc, code) = m {
                plugins.terminal_exit(ed, doc, code);
            }
        }
        pump(ed, plugins);
    };
    drain(&mut ed, &mut plugins);
    let views = ed.views().count();
    let docs = ed.documents().count();
    plugins.host().unwrap().collect();
    let heap = plugins.host().unwrap().used_memory();
    let threads = thread_count();
    for _ in 0..25 {
        // A tab closed with A-t x, a pane with A-p x, a pane whose shell
        // exits, and a tab left by A-t h then closed from the buffer.
        keys(&mut ed, &mut plugins, "A-t n A-t x A-p n A-p x A-p r");
        keys(&mut ed, &mut plugins, "e x i t ret");
        keys(&mut ed, &mut plugins, "A-t n C-\\ A-t h A-t l A-t x");
        drain(&mut ed, &mut plugins);
    }
    assert_eq!(plugins.terminals().unwrap().running(owner), 0);
    assert_eq!(ed.views().count(), views, "no view is left behind");
    assert_eq!(ed.documents().count(), docs, "no buffer is left behind");
    assert!(ed.terminal_sizes().is_empty());
    assert_eq!(ed.tiles().len(), 1);
    plugins.host().unwrap().collect();
    let grown = plugins.host().unwrap().used_memory().saturating_sub(heap);
    assert!(grown < 64 * 1024, "the plugin VM grew {grown} bytes");
    // Reader threads end with their programs; kill threads after 1 s.
    std::thread::sleep(crate::terminals::KILL_GRACE + Duration::from_millis(200));
    eprintln!("threads: {threads} before, {} after", thread_count());
}
