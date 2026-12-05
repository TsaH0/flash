//! End-to-end integration and latency tests for Dragon's WebAssembly
//! plugin-first architecture (ABI v2) alongside the retained Luau plugin
//! runtime.

use std::time::Instant;

use dragon_app::wasm_plugins::WasmPlugins;
use dragon_core::{
    Context, Document, Editor, Event, KeyCode, KeyEvent, Modifiers, PromptKind, StatuslineContext, Text,
    parse_sequence,
};
use dragon_plugin::{Host as LuauHost, Limits as LuauLimits};

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), Modifiers::NONE)
}

fn send_keys(ed: &mut Editor, keys: &str) {
    for ch in keys.chars() {
        let ev = match ch {
            ' ' => KeyEvent::new(KeyCode::Char(' '), Modifiers::NONE),
            _ => key(ch),
        };
        let _ = ed.handle(&Event::Key(ev));
    }
}

/// Presses a key sequence in config syntax (`"C-k"`, `"C-x 2"`).
fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        let _ = ed.handle(&Event::Key(k));
    }
}

fn text(ed: &Editor) -> String {
    let view = ed.focus().unwrap();
    ed.view_document(view).unwrap().1.text().to_string()
}

fn switch_keymap(ed: &mut Editor, to: &str) {
    let _ = ed.run_named(
        "wasm-switch-keymap",
        &Context {
            arg: Some(to),
            ..Context::default()
        },
    );
}

#[test]
fn minimal_core_has_no_modal_or_ui_plugins_until_wasm_boots() {
    let mut ed = Editor::new_minimal(100, 30);
    ed.open_document(Document::new(Text::from("hello world\nsecond line\n"), None));

    // Before WASM boots: no statusline provider, no cmdline provider, no Helix `w`/`d`
    assert!(!ed.has_statusline_provider());
    assert!(!ed.has_cmdline_provider());
    assert!(ed.commands().id("helix-mode").is_none());
    assert!(ed.commands().id("qf-run").is_none());
    assert!(ed.commands().id("pick-files").is_none());
    assert!(ed.commands().id("workbench-buffer-menu").is_none());

    // Insert mode typing works directly in minimal core
    send_keys(&mut ed, "i");
    let _ = ed.handle(&Event::Key(key('X')));
    let _ = ed.handle(&Event::Key(KeyEvent::new(KeyCode::Esc, Modifiers::NONE)));
    let view = ed.focus().unwrap();
    let (_, doc) = ed.view_document(view).unwrap();
    assert!(doc.text().to_string().starts_with("Xhello"));
}

#[test]
fn minimal_core_keeps_default_theme_and_language_servers() {
    let ed = Editor::new_minimal(100, 30);
    let standard = Editor::new(100, 30);
    assert_eq!(ed.lsp_servers_for("rust"), standard.lsp_servers_for("rust"));
    assert_eq!(ed.theme().get("ui.selection"), standard.theme().get("ui.selection"));
}

#[test]
fn startup_resolves_config_bindings_to_wasm_commands() {
    let mut ed = Editor::new_minimal(100, 30);
    ed.open_document(ed.new_document(None));
    ed.load_config("test", Some("[keys.normal]\nF7 = 'pick-commands'\n"));
    assert_eq!(ed.config_errors().len(), 1);

    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    assert!(ed.config_errors().is_empty(), "{:?}", ed.config_errors());
    ed.handle(&Event::Key(KeyEvent::new(KeyCode::F(7), Modifiers::NONE)));
    assert!(ed.picker().is_some());
}

#[test]
fn disk_overrides_do_not_get_embedded_quickfix_key_authority() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("quickfix.wasm"),
        include_bytes!("../../../wasm-plugins/prebuilt/quickfix.wasm"),
    )
    .unwrap();
    let keys = parse_sequence("] q").unwrap();
    for path in [None, Some(dir.path().to_owned())] {
        let is_override = path.is_some();
        let mut ed = Editor::new_minimal(100, 30);
        let mut wasm = WasmPlugins::new(Default::default(), path);
        wasm.boot(&mut ed);
        let mode = ed.modes().id("normal").unwrap();
        let action = ed.keymap().lookup(mode, &keys).unwrap();
        assert_eq!(action.acting.is_some(), is_override);
        wasm.unload(&mut ed, "quickfix").unwrap();
        assert!(ed.keymap().lookup(mode, &keys).is_none());
    }
}

#[test]
fn wasm_plugins_power_the_full_abi_v2_stack_and_swap_keymaps() {
    let mut ed = Editor::new_minimal(100, 30);
    ed.open_document(Document::new(
        Text::from("alpha beta gamma\n// TODO: check performance\nthird line\n"),
        None,
    ));

    let t_boot = Instant::now();
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    let boot_us = t_boot.elapsed().as_micros();

    let loaded: Vec<String> = wasm.loaded().into_iter().map(|p| p.name).collect();
    assert!(loaded.contains(&"helix-mode".to_owned()));
    assert!(loaded.contains(&"workbench".to_owned()));
    assert!(!loaded.contains(&"chord-mode".to_owned()), "optional keymaps stay unloaded");
    assert!(loaded.contains(&"quickfix".to_owned()));
    assert!(loaded.contains(&"pickers".to_owned()));
    assert!(loaded.contains(&"statusline".to_owned()));
    assert!(loaded.contains(&"cmdline".to_owned()));
    assert!(ed.has_statusline_provider());
    assert!(ed.has_cmdline_provider());

    // 1. Helix mode (WASM): `w` moves to next word, `x` selects line, `d` deletes
    send_keys(&mut ed, "x");
    send_keys(&mut ed, "d");
    let view = ed.focus().unwrap();
    let text_after_helix_delete = ed.view_document(view).unwrap().1.text().to_string();
    assert!(
        text_after_helix_delete.starts_with("// TODO: check performance"),
        "expected Helix x+d to delete first line, got: {text_after_helix_delete:?}"
    );
    // Undo via Helix `u`
    send_keys(&mut ed, "u");
    let text_after_undo = ed.view_document(view).unwrap().1.text().to_string();
    assert!(text_after_undo.starts_with("alpha beta gamma"));

    // 2. Swap Helix mode -> Neovim mode LIVE via WASM!
    let _ = ed.run_named(
        "wasm-switch-keymap",
        &Context {
            arg: Some("neovim-mode"),
            ..Context::default()
        },
    );
    assert!(wasm.host().is_loaded("neovim-mode"));
    assert!(!wasm.host().is_loaded("helix-mode"));

    // Test Neovim `dd` (WASM command chaining core primitives)
    let t_cmd = Instant::now();
    send_keys(&mut ed, "dd");
    let dd_us = t_cmd.elapsed().as_micros();
    let text_after_dd = ed.view_document(view).unwrap().1.text().to_string();
    assert!(
        text_after_dd.starts_with("// TODO: check performance"),
        "expected Neovim dd to delete first line, got: {text_after_dd:?}"
    );
    send_keys(&mut ed, "u");

    // 3. Neovim mode -> chord-mode LIVE, driven by its own key bindings.
    switch_keymap(&mut ed, "chord-mode");
    assert!(wasm.host().is_loaded("chord-mode"));
    assert!(!wasm.host().is_loaded("neovim-mode"));
    let _ = ed.run_named("goto-file-start", &Context::default());
    press(&mut ed, "C-k");
    assert!(text(&ed).starts_with('\n'), "C-k kills to end of line: {:?}", text(&ed));
    press(&mut ed, "C-y");
    assert!(text(&ed).starts_with("alpha beta gamma\n"), "C-y yanks it back: {:?}", text(&ed));

    // Back to Helix mode.
    switch_keymap(&mut ed, "helix-mode");
    assert!(wasm.host().is_loaded("helix-mode"));
    assert!(!wasm.host().is_loaded("chord-mode"));

    // 4. Workbench (ABI v2): overlays, buffer-local vars/keymaps, custom
    //    picker and minibuffer input answered through `pump()`.
    let _ = ed.run_named("workbench-highlight-todos", &Context::default());
    assert!(ed.message().contains("highlighted 1"), "{:?}", ed.message());
    let _ = ed.run_named("workbench-clear-todos", &Context::default());
    assert!(ed.message().contains("cleared 1"), "{:?}", ed.message());
    let _ = ed.run_named("workbench-toggle-local-keys", &Context::default());
    assert!(ed.message().contains("ON"), "{:?}", ed.message());

    let _ = ed.open_document(Document::new(Text::from("second buffer\n"), None));
    let _ = ed.run_named("workbench-buffer-menu", &Context::default());
    assert!(ed.picker().is_some(), "expected workbench buffer menu picker to open");
    assert_eq!(ed.picker_title(), "Dragon Buffers");
    let _ = ed.handle(&Event::Key(KeyEvent::new(KeyCode::Esc, Modifiers::NONE)));
    wasm.pump(&mut ed);
    assert!(ed.picker().is_none(), "picker should close after Esc");

    let _ = ed.run_named("workbench-insert-header", &Context::default());
    assert!(ed.prompt().is_some(), "expected minibuffer prompt for header");
    send_keys(&mut ed, "Section A");
    let _ = ed.handle(&Event::Key(KeyEvent::new(KeyCode::Enter, Modifiers::NONE)));
    wasm.pump(&mut ed);
    assert!(text(&ed).contains("// === Section A ==="), "{:?}", text(&ed));

    // 5. Quickfix WASM plugin: opens a real bottom dock panel!
    let _ = ed.run_named("qf-panel", &Context::default());
    assert!(ed.panels().next().is_some(), "expected quickfix WASM plugin to open a panel");
    // Toggle closed
    let _ = ed.run_named("qf-panel", &Context::default());
    assert!(ed.panels().next().is_none(), "expected quickfix panel to toggle closed");

    // 6. Pickers WASM plugin: buffer picker & command palette open cleanly
    let _ = ed.run_named("pick-buffers", &Context::default());
    assert!(ed.picker().is_some(), "expected pickers WASM plugin to open buffer picker");
    let _ = ed.run_named("picker-close", &Context::default());
    let _ = ed.run_named("pick-commands", &Context::default());
    assert!(ed.picker().is_some(), "expected pickers WASM plugin to open command picker");
    let _ = ed.run_named("picker-close", &Context::default());

    // 7. Statusline WASM plugin: renders 3-zone styled layout & switches themes live
    let ctx = StatuslineContext {
        mode: "normal".into(),
        pending: String::new(),
        recording: None,
        count: None,
        document: "main.rs".into(),
        modified: true,
        line: 12,
        column: 5,
        cursors: 1,
        latency_us: Some(120),
        errors: 1,
        warnings: 2,
        message: "Ready".into(),
        language: Some("rust".into()),
        segments: vec!["main +3".into()],
        width: 100,
    };
    let t_sl = Instant::now();
    let layout = ed
        .render_statusline_layout(&ctx)
        .expect("statusline WASM plugin should return layout");
    let sl_us = t_sl.elapsed().as_micros();
    assert!(!layout.left.is_empty());
    assert!(!layout.right.is_empty());
    assert!(layout.left.iter().any(|s| s.text.contains("NORMAL")));
    assert!(layout.left.iter().any(|s| s.text.contains("main.rs")));

    let _ = ed.run_named(
        "statusline-theme",
        &Context {
            arg: Some("minimal"),
            ..Context::default()
        },
    );
    let min_layout = ed.render_statusline_layout(&ctx).unwrap();
    assert!(min_layout.right.len() < layout.right.len());

    // 8. Command line WASM plugin: customizes appearance & switches themes live
    let _ = ed.run_named("command-line", &Context::default());
    let prompt = ed.prompt().expect("command prompt should be open");
    assert_eq!(prompt.kind(), &PromptKind::Command);
    let t_cl = Instant::now();
    let app = ed
        .cmdline_appearance(prompt)
        .expect("cmdline WASM plugin should return appearance");
    let cl_us = t_cl.elapsed().as_micros();
    assert_eq!(app.title.as_deref(), Some(" Dragon Command "));
    assert_eq!(app.prefix.as_deref(), Some("❯ "));

    let _ = ed.run_named("prompt-cancel", &Context::default());
    let _ = ed.run_named(
        "cmdline-theme",
        &Context {
            arg: Some("minimal"),
            ..Context::default()
        },
    );
    let _ = ed.run_named("command-line", &Context::default());
    let min_app = ed.cmdline_appearance(ed.prompt().unwrap()).unwrap();
    assert_eq!(min_app.style.as_deref(), Some("minimal"));
    let _ = ed.run_named("prompt-cancel", &Context::default());

    // 9. Luau plugin runtime works side-by-side with WASM plugins!
    let mut luau = LuauHost::new(LuauLimits::default()).expect("Luau VM should start");
    luau.load(
        &mut ed,
        "quick-luau",
        r#"
        local ed = ...
        ed:command("luau-ping", "Quick Luau command", function(ed)
            ed:notify("pong from Luau!")
        end)
        "#,
    )
    .expect("Luau plugin should load alongside WASM plugins");
    let _ = ed.run_named("luau-ping", &Context::default());
    assert_eq!(ed.message(), "pong from Luau!");

    // 10. Steady state: an unchanged frame reuses the memoized layout; a
    //     changed one (the cursor moved) calls the plugin.
    let iters = 1000u32;
    let _ = ed.render_statusline_layout(&ctx);
    let t_sl_cached = Instant::now();
    for _ in 0..iters {
        let _ = ed.render_statusline_layout(&ctx);
    }
    let sl_cached_avg_us = t_sl_cached.elapsed().as_secs_f64() * 1e6 / f64::from(iters);

    let mut moving = ctx.clone();
    let t_sl_uncached = Instant::now();
    for i in 0..iters {
        moving.line = i as usize + 1;
        let _ = ed.render_statusline_layout(&moving);
    }
    let sl_avg_us = t_sl_uncached.elapsed().as_secs_f64() * 1e6 / f64::from(iters);

    let _ = ed.run_named("command-line", &Context::default());
    let prompt = ed.prompt().unwrap();
    let _ = ed.cmdline_appearance(prompt);
    let t_cl_cached = Instant::now();
    for _ in 0..iters {
        let _ = ed.cmdline_appearance(prompt);
    }
    let cl_cached_avg_us = t_cl_cached.elapsed().as_secs_f64() * 1e6 / f64::from(iters);

    println!("=== DRAGON WASM PERFORMANCE RESULTS ===");
    println!("6-plugin WASM boot time:             {boot_us} µs");
    println!("Neovim `dd` (WASM command):          {dd_us} µs");
    println!("Statusline render (1st call):        {sl_us} µs");
    println!("Statusline render (1k uncached avg): {sl_avg_us:.2} µs");
    println!("Statusline render (1k cached avg):   {sl_cached_avg_us:.3} µs");
    println!("Cmdline render (1st call):           {cl_us} µs");
    println!("Cmdline render (1k cached avg):      {cl_cached_avg_us:.3} µs");
}

#[test]
fn chord_mode_binds_every_key_to_a_live_command() {
    let mut ed = Editor::new_minimal(100, 30);
    ed.open_document(Document::new(Text::from("abc\n"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    switch_keymap(&mut ed, "chord-mode");
    assert!(wasm.host().is_loaded("chord-mode"), "{}", ed.message());

    let normal = ed.modes().id("normal").unwrap();
    let insert = ed.modes().id("insert").unwrap();
    for (mode, keys) in [
        (normal, "C-f"),
        (normal, "C-b"),
        (normal, "C-a"),
        (normal, "C-e"),
        (normal, "C-k"),
        (normal, "C-y"),
        (normal, "A-x"),
        (normal, "C-x 2"),
        (normal, "C-x s"),
        (normal, "C-x b"),
        (insert, "C-a"),
        (insert, "C-g"),
    ] {
        let seq = parse_sequence(keys).unwrap();
        assert!(ed.keymap().lookup(mode, &seq).is_some(), "{keys} is unbound");
    }

    // Without `workbench`, only its one binding goes, not the keymap.
    wasm.unload(&mut ed, "workbench").unwrap();
    switch_keymap(&mut ed, "helix-mode");
    switch_keymap(&mut ed, "chord-mode");
    let seq = |k| parse_sequence(k).unwrap();
    assert!(ed.keymap().lookup(normal, &seq("C-x b")).is_none());
    assert!(ed.keymap().lookup(normal, &seq("C-k")).is_some());
}

#[test]
fn chord_kill_line_kills_to_line_end_then_the_line_break() {
    let mut ed = Editor::new_minimal(100, 30);
    ed.open_document(Document::new(Text::from("héllo wörld\nnext\n"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    switch_keymap(&mut ed, "chord-mode");

    // From mid-line (after a multi-byte character) to the line's end.
    press(&mut ed, "C-f C-f");
    press(&mut ed, "C-k");
    assert_eq!(text(&ed), "hé\nnext\n");
    // At the line's end, the line break: the next line joins.
    press(&mut ed, "C-k");
    assert_eq!(text(&ed), "hénext\n");
    // The last kill comes back.
    press(&mut ed, "C-y");
    assert_eq!(text(&ed), "hé\nnext\n");
}

#[test]
fn switching_to_an_unknown_keymap_keeps_the_current_one() {
    let mut ed = Editor::new_minimal(100, 30);
    ed.open_document(Document::new(Text::from("abc\n"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    switch_keymap(&mut ed, "no-such-keymap");
    assert!(wasm.host().is_loaded("helix-mode"), "the running keymap stays");
    assert!(ed.message().contains("failed"), "{}", ed.message());

    let _ = ed.run_named(
        "wasm-reload",
        &Context {
            arg: Some("no-such-plugin"),
            ..Context::default()
        },
    );
    assert!(ed.message().contains("aborted"), "{}", ed.message());
}
