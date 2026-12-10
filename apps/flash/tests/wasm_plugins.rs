//! End-to-end integration and latency tests for Flash's WebAssembly
//! plugin-first architecture (ABI v2) alongside the retained Luau plugin
//! runtime.

use std::time::Instant;

use flash_app::wasm_plugins::WasmPlugins;
use flash_core::{
    Context, Document, Editor, Event, KeyCode, KeyEvent, Modifiers, PromptKind, StatuslineContext, Text,
    parse_sequence,
};
use flash_plugin::{Host as LuauHost, Limits as LuauLimits};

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
    assert_eq!(ed.picker_title(), "Flash Buffers");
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
        vars: Default::default(),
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

    // 8. Command line WASM plugin: the provider answers; as shipped it changes nothing (one default look)
    let _ = ed.run_named("command-line", &Context::default());
    let prompt = ed.prompt().expect("command prompt should be open");
    assert_eq!(prompt.kind(), &PromptKind::Command);
    let t_cl = Instant::now();
    let app = ed
        .cmdline_appearance(prompt)
        .expect("cmdline WASM plugin should return appearance");
    let cl_us = t_cl.elapsed().as_micros();
    assert_eq!(app, flash_core::CmdlineAppearance::default());
    assert!(ed.commands().id("cmdline-theme").is_none(), "no preset switcher");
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

    println!("=== FLASH WASM PERFORMANCE RESULTS ===");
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

/// A key of a bundled keymap is the user's: its built-in commands run
/// as the user, so `g d` to a definition in a file not open yet may open
/// it (a plugin may not). A disk override of the keymap does not get this.
#[test]
fn bundled_keymaps_run_their_built_in_commands_as_the_user() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("helix-mode.wasm"),
        include_bytes!("../../../wasm-plugins/prebuilt/helix_mode.wasm"),
    )
    .unwrap();
    for path in [None, Some(dir.path().to_owned())] {
        let is_override = path.is_some();
        let mut ed = Editor::new_minimal(100, 30);
        let mut wasm = WasmPlugins::new(Default::default(), path);
        wasm.boot(&mut ed);
        let normal = ed.modes().id("normal").unwrap();
        let extend = ed.modes().id("extend").unwrap();
        for (mode, keys) in [(normal, "g d"), (normal, "g r"), (extend, "g d"), (normal, "x")] {
            let action = ed.keymap().lookup(mode, &parse_sequence(keys).unwrap()).unwrap();
            assert_eq!(action.acting.is_some(), is_override, "{keys} (override: {is_override})");
        }
    }
    // The other bundled keymaps too.
    for keymap in ["neovim-mode", "chord-mode"] {
        let mut ed = Editor::new_minimal(100, 30);
        let mut wasm = WasmPlugins::new(Default::default(), None);
        wasm.boot(&mut ed);
        switch_keymap(&mut ed, keymap);
        let normal = ed.modes().id("normal").unwrap();
        let bound: Vec<_> = ed
            .keymap()
            .bindings(normal)
            .into_iter()
            .filter(|(_, a)| ed.commands().info(a.command).is_some_and(|i| i.owner == flash_core::Owner::BUILTIN))
            .collect();
        assert!(!bound.is_empty(), "{keymap}");
        assert!(bound.iter().all(|(_, a)| a.acting.is_none()), "{keymap}: {bound:?}");
    }
}

#[test]
fn helix_mode_half_pages_with_c_d_and_c_u() {
    let lines: String = (0..200).map(|i| format!("line {i}\n")).collect();
    let mut ed = Editor::new_minimal(80, 24);
    ed.open_document(Document::new(Text::from(lines.as_str()), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    let line = |ed: &Editor| {
        let view = ed.focus().unwrap();
        let at = ed.cursor_position(view).unwrap();
        ed.view_document(view)
            .unwrap()
            .1
            .text()
            .line_of_offset(at)
            .unwrap()
    };
    assert_eq!(line(&ed), 0);
    press(&mut ed, "C-d");
    let down = line(&ed);
    assert!(down > 5, "C-d moves half a page down: line {down}");
    press(&mut ed, "C-u");
    assert_eq!(line(&ed), 0, "C-u moves back up");
}

#[test]
fn helix_mode_finds_label_the_further_matches() {
    let mut ed = Editor::new_minimal(80, 24);
    ed.open_document(Document::new(Text::from("a.b.c.d\n"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    press(&mut ed, "A-f .");
    let view = ed.focus().unwrap();
    let doc = ed.view_document(view).unwrap().1;
    let cells = ed.jump_labels().expect("labels after A-f").cells(doc.text());
    assert_eq!(cells, [(3, 's'), (5, 'g')]);
    press(&mut ed, "g");
    assert!(ed.jump_labels().is_none());
    assert_eq!(ed.cursor_position(view), Some(5), "on the labeled `.`");
}

/// Plain `f` puts no labels up, so the next key keeps its meaning:
/// `f a g r` lists references instead of jumping to a label `g`.
#[test]
fn helix_mode_plain_find_leaves_the_next_key_alone() {
    let mut ed = Editor::new_minimal(80, 24);
    ed.open_document(Document::new(Text::from("fn alpha() {}
fn beta() { alpha(); alpha(); }
"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    let view = ed.focus().unwrap();
    press(&mut ed, "g g f a");
    assert!(ed.jump_labels().is_none(), "plain f puts no labels up");
    let at = ed.cursor_position(view);
    press(&mut ed, "w");
    assert_ne!(ed.cursor_position(view), at, "`w` moves a word");
    assert!(ed.jump_labels().is_none());
}

/// A binding table's `(keys, command)` rows.
type Rows = Vec<(String, String)>;

/// The `("keys", "command")` tables of a plugin's source, by mode: a
/// `const` whose name has `EXTEND` binds extend mode, `SHARED` both modes,
/// every other table normal mode.
fn binding_tables(source: &str) -> Vec<(&'static str, Rows)> {
    let unescape = |s: &str| s.replace("\\\"", "\"").replace("\\\\", "\\");
    let mut tables = Vec::new();
    let mut current: Option<(&'static [&'static str], Rows)> = None;
    for line in source.lines() {
        let line = line.trim();
        if line.starts_with("const ") && line.contains("&[(&str, &str)]") {
            let modes: &'static [&'static str] = if line.contains("SHARED") {
                &["normal", "extend"]
            } else if line.contains("EXTEND") {
                &["extend"]
            } else {
                &["normal"]
            };
            current = Some((modes, Vec::new()));
        } else if line == "];" {
            if let Some((modes, binds)) = current.take() {
                tables.extend(modes.iter().map(|&m| (m, binds.clone())));
            }
        } else if let Some((_, binds)) = current.as_mut()
            && let Some(rest) = line.strip_prefix("(\"")
            && let Some((keys, cmd)) = rest.split_once("\", \"")
            && let Some(cmd) = cmd.strip_suffix("\"),")
        {
            binds.push((unescape(keys), cmd.to_owned()));
        }
    }
    tables
}

/// `bind_keys` is all-or-nothing per layer: one misspelt command name or
/// key would silently drop every binding of a mode. Every row of the
/// shipped tables must therefore resolve to the command it names, and no
/// other plugin's layer may shadow it.
#[test]
fn modal_keymaps_bind_every_key_to_the_command_they_name() {
    for (plugin, source) in [
        ("helix-mode", include_str!("../../../wasm-plugins/helix-mode/src/lib.rs")),
        ("neovim-mode", include_str!("../../../wasm-plugins/neovim-mode/src/lib.rs")),
    ] {
        let mut ed = Editor::new_minimal(100, 30);
        ed.open_document(Document::new(Text::from("abc\n"), None));
        let mut wasm = WasmPlugins::new(Default::default(), None);
        wasm.boot(&mut ed);
        switch_keymap(&mut ed, plugin);
        assert!(wasm.host().is_loaded(plugin), "{plugin}: {}", ed.message());

        let tables = binding_tables(source);
        assert!(!tables.is_empty(), "{plugin}: no binding tables found");
        for (mode_name, binds) in tables {
            let mode = ed.modes().id(mode_name).unwrap();
            assert!(!binds.is_empty(), "{plugin}: empty {mode_name} table");
            for (keys, cmd) in binds {
                let name = cmd.split_whitespace().next().unwrap();
                let want = ed.commands().base(name);
                assert!(want.is_some(), "{plugin}: {mode_name} `{keys}` names unknown command {name:?}");
                let seq = parse_sequence(&keys).unwrap_or_else(|e| panic!("{plugin}: bad keys {keys:?}: {e}"));
                let got = ed.keymap().lookup(mode, &seq).map(|a| a.command);
                assert_eq!(got, want, "{plugin}: {mode_name} `{keys}` should run {cmd:?}");
            }
        }
    }
}

fn mode_name(ed: &Editor) -> String {
    ed.modes().info(ed.input_mode()).unwrap().name.to_owned()
}

#[test]
fn neovim_visual_mode_moves_acts_and_escapes() {
    let mut ed = Editor::new_minimal(80, 24);
    ed.open_document(Document::new(Text::from("abcdef\nnext\n"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    switch_keymap(&mut ed, "neovim-mode");

    // `v` then `esc` comes back: extend mode has keys of its own.
    press(&mut ed, "v");
    assert_eq!(mode_name(&ed), "extend");
    press(&mut ed, "esc");
    assert_eq!(mode_name(&ed), "normal");

    // `v l l d` deletes the three characters it covers, back in normal mode.
    press(&mut ed, "v l l d");
    assert_eq!(text(&ed), "def\nnext\n");
    assert_eq!(mode_name(&ed), "normal");

    // `v l y` yanks and leaves visual mode; `P` puts it back.
    press(&mut ed, "v l y");
    assert_eq!(mode_name(&ed), "normal");
    press(&mut ed, "P");
    assert_eq!(text(&ed), "dedef\nnext\n");
}

#[test]
fn neovim_cc_empties_the_line_but_keeps_it() {
    let mut ed = Editor::new_minimal(80, 24);
    ed.open_document(Document::new(Text::from("first\n    second\nthird\n"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    switch_keymap(&mut ed, "neovim-mode");

    press(&mut ed, "j l l c c");
    assert_eq!(mode_name(&ed), "insert");
    assert_eq!(text(&ed), "first\n    \nthird\n", "indent kept, line kept");
    send_keys(&mut ed, "X");
    assert_eq!(text(&ed), "first\n    X\nthird\n");
    // One undo restores the line.
    press(&mut ed, "esc u");
    assert_eq!(text(&ed), "first\n    second\nthird\n");
}

#[test]
fn quickfix_panel_reopens_after_its_pane_was_closed_directly() {
    let mut ed = Editor::new_minimal(100, 30);
    ed.open_document(Document::new(Text::from("abc\n"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);

    for round in 0..2 {
        let _ = ed.run_named("qf-panel", &Context::default());
        assert!(ed.panels().next().is_some(), "round {round}: one toggle opens the panel");
        // The panel took the focus; closing its pane closes the panel.
        let _ = ed.run_named("close-view", &Context::default());
        assert!(ed.panels().next().is_none(), "round {round}: closing the pane closes it");
    }
    // And the toggle still closes a panel it opened.
    let _ = ed.run_named("qf-panel", &Context::default());
    let _ = ed.run_named("qf-panel", &Context::default());
    assert!(ed.panels().next().is_none());
}

#[test]
fn unknown_theme_names_keep_the_current_theme() {
    let mut ed = Editor::new_minimal(100, 30);
    ed.open_document(Document::new(Text::from("abc\n"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    let run = |ed: &mut Editor, cmd: &str, arg: &str| {
        let _ = ed.run_named(cmd, &Context { arg: Some(arg), ..Context::default() });
    };

    let ctx = StatuslineContext {
        mode: "normal".into(),
        pending: String::new(),
        recording: None,
        count: None,
        document: "x".into(),
        modified: false,
        line: 1,
        column: 1,
        cursors: 1,
        latency_us: None,
        errors: 0,
        warnings: 0,
        message: String::new(),
        language: None,
        segments: Vec::new(),
        width: 80,
        vars: Default::default(),
    };
    run(&mut ed, "statusline-theme", "minimal");
    let minimal = ed.render_statusline_layout(&ctx).unwrap().right.len();
    run(&mut ed, "statusline-theme", "minimall");
    assert!(ed.message().contains("unknown"), "{}", ed.message());
    assert_eq!(ed.render_statusline_layout(&ctx).unwrap().right.len(), minimal);
}

#[test]
fn workbench_local_keys_follow_the_pane_whose_toggle_set_them() {
    let mut ed = Editor::new_minimal(100, 30);
    ed.open_document(Document::new(Text::from("TODO one\n"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    let toggle = |ed: &mut Editor| {
        let _ = ed.run_named("workbench-toggle-local-keys", &Context::default());
        ed.message().to_owned()
    };

    let a = ed.focus().unwrap();
    assert!(toggle(&mut ed).contains("ON"));
    // The same buffer in a second pane: its toggle is its own.
    let _ = ed.run_named("vsplit", &Context::default());
    let b = ed.focus().unwrap();
    assert_ne!(a, b);
    assert!(toggle(&mut ed).contains("ON"), "b's first toggle turns b's keys on");
    assert!(toggle(&mut ed).contains("OFF"));

    // Pane `a` still has the keys its own toggle turned on.
    ed.set_focus(a).unwrap();
    press(&mut ed, "C-c t");
    assert!(ed.message().contains("highlighted"), "{}", ed.message());
    assert!(toggle(&mut ed).contains("OFF"));
}

#[test]
fn a_keymap_that_fails_to_load_leaves_the_previous_one_running() {
    let dir = tempfile::tempdir().unwrap();
    let broken = dir.path().join("broken-keymap.wasm");
    std::fs::write(&broken, b"\0asm not really").unwrap();

    let mut ed = Editor::new_minimal(100, 30);
    ed.open_document(Document::new(Text::from("abc\n"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    let normal = ed.modes().id("normal").unwrap();
    let w = parse_sequence("w").unwrap();

    // A module that does not compile, then a plugin that is no keymap
    // (and already loaded): each fails, and helix-mode keeps running.
    for target in [broken.to_str().unwrap(), "workbench"] {
        switch_keymap(&mut ed, target);
        assert!(ed.message().contains("failed"), "{target}: {}", ed.message());
        assert!(wasm.host().is_loaded("helix-mode"), "{target}: helix-mode restored");
        assert!(ed.keymap().lookup(normal, &w).is_some(), "{target}: its keys are back");
    }
    // A later switch still replaces the restored keymap.
    switch_keymap(&mut ed, "neovim-mode");
    assert!(wasm.host().is_loaded("neovim-mode"));
    assert!(!wasm.host().is_loaded("helix-mode"));
}

#[test]
fn helix_select_mode_keeps_the_non_motion_keys() {
    let mut ed = Editor::new_minimal(80, 24);
    ed.open_document(Document::new(Text::from("one two three\n"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);

    // `v` then `:` opens the command line, as in normal mode.
    press(&mut ed, "v");
    assert_eq!(mode_name(&ed), "extend");
    press(&mut ed, ":");
    assert!(ed.prompt().is_some(), "`:` works in select mode");
    let _ = ed.run_named("prompt-cancel", &Context::default());

    // `f` extends to the char (no labels in select mode), `d` deletes
    // what it covers, `u` takes it back.
    press(&mut ed, "esc v f t d");
    assert_eq!(text(&ed), "wo three\n");
    press(&mut ed, "u");
    assert_eq!(text(&ed), "one two three\n");
}

/// A notebook with what its cell text cannot hold: cell ids, metadata,
/// an attachment, and an image output.
const NOTEBOOK: &str = r##"{
 "cells": [
  {
   "cell_type": "markdown",
   "id": "intro",
   "metadata": {"tags": ["title"]},
   "attachments": {"a.png": {"image/png": "iVBORw0KGgo="}},
   "source": ["# Title\n", "Some text"]
  },
  {
   "cell_type": "code",
   "execution_count": 3,
   "id": "plot",
   "metadata": {"scrolled": true},
   "outputs": [
    {"output_type": "stream", "name": "stdout", "text": ["hi\n"]},
    {"output_type": "display_data", "data": {"image/png": "iVBORw0KGgo=", "text/plain": ["<Figure>"]}, "metadata": {}}
   ],
   "source": ["print('hi')\n", "plot()"]
  }
 ],
 "metadata": {"kernelspec": {"name": "python3", "display_name": "Python 3", "language": "python"}},
 "nbformat": 4,
 "nbformat_minor": 5
}
"##;

/// Loads the bundled jupyter plugin (off by default) as `:wasm-load` does.
fn load_jupyter(ed: &mut Editor) {
    let _ = ed.run_named(
        "wasm-load",
        &Context {
            arg: Some("jupyter"),
            ..Context::default()
        },
    );
}

/// Lets `ms` pass on the editor's clock and serves the WASM plugins'
/// timers and answers, as a few turns of the event loop do (a timer may
/// set another, due at once).
fn wait_ms(ed: &mut Editor, wasm: &WasmPlugins, ms: u64) {
    let now = ed.now().saturating_add(std::time::Duration::from_millis(ms));
    for _ in 0..3 {
        let _ = ed.tick_at(now);
        let _ = wasm.pump(ed);
        let _ = ed.flush_events();
    }
}

fn notebook_saved(ed: &mut Editor, doc: flash_core::DocumentId) -> serde_json::Value {
    let text = ed
        .save_text(doc)
        .expect("open")
        .expect("the plugin gives the JSON")
        .expect("the notebook's saves are claimed");
    serde_json::from_str(&text.to_string()).expect("a save writes notebook JSON")
}

fn cell_ids(nb: &serde_json::Value) -> Vec<String> {
    nb["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap_or("").to_owned())
        .collect()
}

/// A `.ipynb` opened in the cell view still saves as notebook JSON from
/// every save (here the synchronous one `:w` would do), keeping what the
/// cells do not show; ids and outputs follow cells inserted, moved and
/// deleted.
#[test]
fn a_notebook_in_the_cell_view_saves_as_its_json() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nb.ipynb");
    std::fs::write(&path, NOTEBOOK).unwrap();

    let mut ed = Editor::new_minimal(100, 30);
    let view = ed.open_document(Document::new(Text::from(NOTEBOOK), Some(path.clone())));
    let doc = ed.view(view).unwrap().doc();
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    load_jupyter(&mut ed);
    let _ = ed.run_named("nb-open", &Context::default());
    assert!(text(&ed).starts_with("# %% [markdown]\n# # Title\n# Some text\n"), "{}", text(&ed));
    assert!(text(&ed).contains("# %% [code] [3]\nprint('hi')\nplot()\n"), "{}", text(&ed));

    let original: serde_json::Value = serde_json::from_str(NOTEBOOK).unwrap();
    let saved = notebook_saved(&mut ed, doc);
    assert_eq!(saved["nbformat_minor"], 5);
    assert_eq!(saved["metadata"], original["metadata"]);
    for (got, want) in saved["cells"].as_array().unwrap().iter().zip(original["cells"].as_array().unwrap()) {
        for key in ["cell_type", "id", "metadata", "source", "attachments", "outputs", "execution_count"] {
            assert_eq!(got[key], want[key], "cell {} {key}", want["id"]);
        }
    }

    // A new cell above the code cell: it gets a fresh id; the code cell
    // keeps its id and outputs.
    let code_at = text(&ed).find("print").unwrap();
    ed.set_selection(view, flash_core::Selection::point(code_at)).unwrap();
    let _ = ed.run_named("nb-new-cell-above", &Context::default());
    let saved = notebook_saved(&mut ed, doc);
    assert_eq!(cell_ids(&saved), ["intro", "flash-1", "plot"]);
    assert_eq!(saved["cells"][2]["outputs"], original["cells"][1]["outputs"]);
    assert_eq!(saved["cells"][1]["outputs"], serde_json::json!([]));
    // The id given is kept from save to save.
    assert_eq!(cell_ids(&notebook_saved(&mut ed, doc)), ["intro", "flash-1", "plot"]);

    // Moved down past the code cell, then deleted: the code cell's state
    // moves with it each time.
    let _ = ed.run_named("nb-move-cell-down", &Context::default());
    assert_eq!(cell_ids(&notebook_saved(&mut ed, doc)), ["intro", "plot", "flash-1"]);
    let _ = ed.run_named("nb-delete-cell", &Context::default());
    let saved = notebook_saved(&mut ed, doc);
    assert_eq!(cell_ids(&saved), ["intro", "plot"]);
    assert_eq!(saved["cells"][1]["outputs"], original["cells"][1]["outputs"]);

    // The editor's own save writes the JSON to the file, and the buffer
    // counts as saved. (Forced: the test's document was not read from
    // the file, so the file counts as changed on disk.)
    let request = flash_core::Request::Save {
        doc,
        path: path.clone(),
        force: true,
    };
    let mut out = Vec::new();
    flash_app::requests::execute(&mut ed, request, &mut out, &Default::default()).unwrap();
    let on_disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(on_disk, saved);
    assert!(!ed.document(doc).unwrap().is_modified(), "{}", ed.message());
}

/// A plain `.py` file in `# %%` form gets the cell view, but its saves stay
/// its own text.
#[test]
fn a_percent_script_in_the_cell_view_saves_as_text() {
    let mut ed = Editor::new_minimal(100, 30);
    let body = "# %% [code]\nx = 1\n";
    let view = ed.open_document(Document::new(Text::from(body), Some("cells.py".into())));
    let doc = ed.view(view).unwrap().doc();
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    load_jupyter(&mut ed);
    let _ = ed.run_named("nb-open", &Context::default());
    assert_eq!(text(&ed), body);
    assert!(ed.save_text(doc).unwrap().unwrap().is_none(), "not claimed");
}

/// Opening a `.ipynb` shows its cells at once, with its saves claimed;
/// undoing back to the JSON saves that JSON as it is.
#[test]
fn opening_a_notebook_shows_its_cells_and_undo_keeps_it_valid() {
    let mut ed = Editor::new_minimal(100, 30);
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    load_jupyter(&mut ed);
    let view = ed.open_document(Document::new(Text::from(NOTEBOOK), Some("nb.ipynb".into())));
    let doc = ed.view(view).unwrap().doc();
    let _ = ed.flush_events();
    // Shown as cells from a timer due at once (the event's own fuel is
    // for a frame, not a notebook).
    wait_ms(&mut ed, &wasm, 0);
    assert!(text(&ed).starts_with("# %% [markdown]"), "{}", text(&ed));
    assert!(ed.saves_claimed(doc));

    let _ = ed.run_named("undo", &Context::default());
    assert_eq!(text(&ed), NOTEBOOK);
    let saved = ed.save_text(doc).unwrap().unwrap().unwrap();
    assert_eq!(saved.to_string(), NOTEBOOK, "notebook JSON is written as it is");
}

/// The notebook plugins are bundled but off: they boot only when the
/// config enables them (ADR-012), and the keymap's notebook keys follow.
#[test]
fn jupyter_and_colab_boot_only_when_the_config_enables_them() {
    let mut ed = Editor::new_minimal(100, 30);
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    assert!(ed.commands().id("nb-open").is_none(), "jupyter is off by default");
    assert!(ed.commands().id("colab-menu").is_none(), "colab is off by default");

    let mut ed = Editor::new_minimal(100, 30);
    ed.load_config(
        "config.toml",
        Some("[plugins]\nenabled = [\"jupyter\", \"colab\"]\n"),
    );
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    assert!(ed.commands().id("nb-open").is_some());
    assert!(ed.commands().id("colab-menu").is_some());
    // Booted after the keymap, their keys are bound.
    ed.open_document(Document::new(Text::from("# %% [code]\nx = 1\n"), Some("n.py".into())));
    let _ = ed.run_named("nb-open", &Context::default());
    press(&mut ed, "space n n");
    assert_eq!(text(&ed).matches("# %%").count(), 2, "{}", text(&ed));
}

/// Loaded after the keymap (`:wasm-load jupyter`), the notebook keys work.
#[test]
fn notebook_keys_work_when_jupyter_loads_after_the_keymap() {
    let mut ed = Editor::new_minimal(100, 30);
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    load_jupyter(&mut ed);
    let view = ed.open_document(Document::new(Text::from("# %% [code]\nx = 1\n"), Some("n.py".into())));
    let _ = ed.run_named("nb-open", &Context::default());
    let before = text(&ed);
    press(&mut ed, "space n n");
    assert_ne!(text(&ed), before, "space n n inserted a cell");
    assert_eq!(text(&ed).matches("# %%").count(), 2, "{}", text(&ed));
    let _ = view;
}

/// Review of the notebook plugin: its keys are bound in every buffer, and
/// the cell commands edited whatever buffer had the focus. In a plain
/// file, `space n d` replaced the whole file with an empty cell, `space n
/// t` commented every line out, and `space n n` added a `# %%` line. They
/// leave a buffer that is not a notebook as it is now.
#[test]
fn notebook_cell_commands_leave_other_buffers_alone() {
    let mut ed = Editor::new_minimal(100, 30);
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    load_jupyter(&mut ed);
    let body = "fn main() {\n    println!(\"hi\");\n}\n";
    ed.open_document(Document::new(Text::from(body), Some("main.rs".into())));
    for keys in ["space n d", "space n t", "space n n", "space n N", "space n m", "] x", "[ x"] {
        press(&mut ed, keys);
        assert_eq!(text(&ed), body, "{keys}");
    }
    for cmd in [
        "nb-delete-cell",
        "nb-toggle-cell-type",
        "nb-new-cell-below",
        "nb-new-cell-above",
        "nb-new-markdown-cell",
        "nb-move-cell-up",
        "nb-move-cell-down",
        "nb-clear-outputs",
    ] {
        let _ = ed.run_named(cmd, &Context::default());
        assert_eq!(text(&ed), body, "{cmd}");
    }
    assert!(ed.message().contains("Not a notebook"), "{}", ed.message());
}

/// Types `s` in insert mode (a `\n` is Enter).
fn type_text(ed: &mut Editor, s: &str) {
    for ch in s.chars() {
        let k = match ch {
            '\n' => KeyEvent::new(KeyCode::Enter, Modifiers::NONE),
            c => key(c),
        };
        let _ = ed.handle(&Event::Key(k));
    }
}

/// The saved notebook's cells as (id, has attachments, outputs).
fn saved_cells(nb: &serde_json::Value) -> Vec<(String, bool, usize)> {
    nb["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["id"].as_str().unwrap_or("").to_owned(),
                c.get("attachments").is_some(),
                c["outputs"].as_array().map_or(0, Vec::len),
            )
        })
        .collect()
}

/// Review of the notebook plugin: what the cell text does not hold (a
/// cell's id, metadata, attachments and outputs) was kept by the cell's
/// position, and only the plugin's own cell commands moved it. An undo of
/// a cell's delete or move, or a `# %%` header typed by hand, left it on
/// the wrong cells, and the next save wrote it there: the code cell's
/// outputs and id on the Markdown cell, the attachments on the wrong cell.
/// It follows the cells' text now.
#[test]
fn cell_ids_and_outputs_follow_their_cells_through_undo_and_typing() {
    let mut ed = Editor::new_minimal(100, 30);
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    load_jupyter(&mut ed);
    let view = ed.open_document(Document::new(Text::from(NOTEBOOK), Some("nb.ipynb".into())));
    let doc = ed.view(view).unwrap().doc();
    let _ = ed.flush_events();
    wait_ms(&mut ed, &wasm, 0);
    let both = vec![("intro".to_owned(), true, 0), ("plot".to_owned(), false, 2)];
    assert_eq!(saved_cells(&notebook_saved(&mut ed, doc)), both);

    // The Markdown cell deleted, then the delete undone.
    ed.set_selection(view, flash_core::Selection::point(3)).unwrap();
    let _ = ed.run_named("nb-delete-cell", &Context::default());
    wait_ms(&mut ed, &wasm, 200);
    assert_eq!(saved_cells(&notebook_saved(&mut ed, doc)), [("plot".to_owned(), false, 2)]);
    let _ = ed.run_named("undo", &Context::default());
    wait_ms(&mut ed, &wasm, 200);
    assert_eq!(saved_cells(&notebook_saved(&mut ed, doc)), both, "undo of a delete");

    // The code cell moved up, then the move undone; saved at once, before
    // the cells are redrawn.
    let code_at = text(&ed).find("print").unwrap();
    ed.set_selection(view, flash_core::Selection::point(code_at)).unwrap();
    let _ = ed.run_named("nb-move-cell-up", &Context::default());
    let moved = vec![("plot".to_owned(), false, 2), ("intro".to_owned(), true, 0)];
    assert_eq!(saved_cells(&notebook_saved(&mut ed, doc)), moved);
    let _ = ed.run_named("undo", &Context::default());
    assert_eq!(saved_cells(&notebook_saved(&mut ed, doc)), both, "undo of a move");

    // A cell typed in by hand above the others.
    ed.set_selection(view, flash_core::Selection::point(0)).unwrap();
    press(&mut ed, "i");
    type_text(&mut ed, "# %% [code]\nz = 1\n\n");
    press(&mut ed, "esc");
    let saved = notebook_saved(&mut ed, doc);
    let cells = saved_cells(&saved);
    assert_eq!(cells.len(), 3, "{saved:#}");
    assert!(!cells[0].1, "{saved:#}");
    assert_eq!(cells[0].2, 0);
    assert_eq!(cells[1..], both[..], "{saved:#}");
    assert_eq!(saved["cells"][0]["source"], serde_json::json!(["z = 1"]));
    assert_ne!(cells[0].0, "intro");
    assert_ne!(cells[0].0, "plot");
}

/// Review of the notebook plugin: opening a notebook set the kernel
/// label back to the local Python, though `:colab-use-as-kernel` had
/// put the notebooks' kernel on Colab: the statusline said ` py:python3 `
/// while cells ran on Colab. The label stays as the kernel is now.
#[test]
fn opening_a_notebook_keeps_the_colab_kernel_label() {
    let mut ed = Editor::new_minimal(100, 30);
    register_languages(&mut ed);
    ed.load_config("config.toml", Some("[plugins]\nenabled = [\"jupyter\", \"colab\"]\n"));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    let _ = ed.run_named("colab-use-as-kernel", &Context::default());
    assert_eq!(ed.get_global_var("jupyter.kernel"), Some("Colab:Colab"));
    ed.open_document(Document::new(Text::from(NOTEBOOK), Some("nb.ipynb".into())));
    let _ = ed.flush_events();
    wait_ms(&mut ed, &wasm, 0);
    assert!(text(&ed).starts_with("# %% [markdown]"), "{}", text(&ed));
    assert_eq!(ed.get_global_var("jupyter.kernel"), Some("Colab:Colab"));
    assert_eq!(ed.get_global_var("jupyter.backend"), Some("colab:default"));
    assert!(status_row(&ed).contains(" py:Colab:Colab "), "{}", status_row(&ed));
    // The output panel names it too.
    let _ = ed.run_named("nb-toggle-output", &Context::default());
    let panel = ed
        .documents()
        .find(|(_, d)| d.text().to_string().starts_with("Jupyter Outputs"))
        .map(|(_, d)| d.text().to_string())
        .expect("the output panel's text");
    assert!(panel.contains("(kernel: Colab:Colab)"), "{panel}");
}

/// Opens [`NOTEBOOK`] as cells, jupyter loaded.
fn open_notebook(ed: &mut Editor, wasm: &mut WasmPlugins) -> (flash_core::ViewId, flash_core::DocumentId) {
    wasm.boot(ed);
    load_jupyter(ed);
    let view = ed.open_document(Document::new(Text::from(NOTEBOOK), Some("nb.ipynb".into())));
    let doc = ed.view(view).unwrap().doc();
    let _ = ed.flush_events();
    wait_ms(ed, wasm, 0);
    assert!(text(ed).starts_with("# %% [markdown]"), "{}", text(ed));
    (view, doc)
}

/// Review of the notebook plugin: text typed above the first `# %%`
/// header belonged to no cell, and a save dropped it from the `.ipynb`
/// without a word; with a `{` first (a dict, a set), every save failed.
/// It is a code cell of its own now, which gets a header when a cell
/// goes above it or it moves down.
#[test]
fn text_above_the_first_cell_header_is_saved_as_a_cell() {
    let mut ed = Editor::new_minimal(100, 30);
    let mut wasm = WasmPlugins::new(Default::default(), None);
    let (view, doc) = open_notebook(&mut ed, &mut wasm);
    ed.set_selection(view, flash_core::Selection::point(0)).unwrap();
    press(&mut ed, "i");
    type_text(&mut ed, "import os\n\n");
    press(&mut ed, "esc");
    let saved = notebook_saved(&mut ed, doc);
    let cells = saved_cells(&saved);
    assert_eq!(cells.len(), 3, "{saved:#}");
    assert_eq!(saved["cells"][0]["cell_type"], "code");
    assert_eq!(saved["cells"][0]["source"], serde_json::json!(["import os"]));
    assert_eq!(cells[1..], [("intro".to_owned(), true, 0), ("plot".to_owned(), false, 2)]);
    let id = cells[0].0.clone();

    // Moved down below the Markdown cell, it gets a header and keeps its id.
    ed.set_selection(view, flash_core::Selection::point(0)).unwrap();
    let _ = ed.run_named("nb-move-cell-down", &Context::default());
    assert!(text(&ed).starts_with("# %% [markdown]"), "{}", text(&ed));
    assert!(text(&ed).contains("# %% [code]\nimport os\n"), "{}", text(&ed));
    let saved = notebook_saved(&mut ed, doc);
    assert_eq!(saved["cells"][1]["source"], serde_json::json!(["import os"]), "{saved:#}");
    assert_eq!(saved_cells(&saved)[1].0, id);
    assert_eq!(saved["cells"].as_array().unwrap().len(), 3);

    // A first cell that starts with `{` saves too; a cell inserted above
    // it leaves it a cell of its own.
    let mut ed = Editor::new_minimal(100, 30);
    let mut wasm = WasmPlugins::new(Default::default(), None);
    let (view, doc) = open_notebook(&mut ed, &mut wasm);
    ed.set_selection(view, flash_core::Selection::point(0)).unwrap();
    press(&mut ed, "i");
    type_text(&mut ed, "{1, 2}\n");
    press(&mut ed, "esc");
    let saved = notebook_saved(&mut ed, doc);
    assert_eq!(saved["cells"][0]["source"], serde_json::json!(["{1, 2}"]), "{saved:#}");
    assert_eq!(saved["cells"].as_array().unwrap().len(), 3);
    ed.set_selection(view, flash_core::Selection::point(0)).unwrap();
    let _ = ed.run_named("nb-new-cell-above", &Context::default());
    let saved = notebook_saved(&mut ed, doc);
    let sources: Vec<_> = saved["cells"].as_array().unwrap().iter().map(|c| c["source"].clone()).collect();
    assert_eq!(sources[..2], [serde_json::json!([]), serde_json::json!(["{1, 2}"])], "{saved:#}");
    assert_eq!(sources.len(), 4);
}

/// Review of the notebook plugin: on a blank line above the first cell
/// header (in no cell), the redraw showed the first cell active, but the
/// cell commands acted on the last one: `space n d` there deleted the
/// last cell. They act on the cell the redraw shows, the first.
#[test]
fn cell_commands_above_the_first_header_act_on_the_first_cell() {
    let mut ed = Editor::new_minimal(100, 30);
    let mut wasm = WasmPlugins::new(Default::default(), None);
    let (view, _doc) = open_notebook(&mut ed, &mut wasm);
    ed.set_selection(view, flash_core::Selection::point(0)).unwrap();
    press(&mut ed, "i");
    type_text(&mut ed, "\n\n");
    press(&mut ed, "esc");
    wait_ms(&mut ed, &wasm, 200);
    ed.set_selection(view, flash_core::Selection::point(0)).unwrap();
    let _ = ed.run_named("nb-delete-cell", &Context::default());
    let now = text(&ed);
    assert!(now.contains("print('hi')"), "the last cell stays:\n{now}");
    assert!(!now.contains("# Title"), "the first cell goes:\n{now}");
}

/// Review of the notebook plugin: a cell header's kind was its first
/// word, so a code cell's title made it another kind: `# %% raw data
/// cleanup` (as VS Code and Spyder percent scripts title cells) was a Raw
/// cell, `# %% markdown export` a Markdown one, and a save wrote the code
/// as text that never runs. The kind is a `[tag]` now, also after a
/// title (`# %% Notes [markdown]`, as jupytext writes it), or the whole
/// header's one word.
#[test]
fn a_cell_title_does_not_change_the_cell_kind() {
    let mut ed = Editor::new_minimal(100, 30);
    let mut wasm = WasmPlugins::new(Default::default(), None);
    let (view, doc) = open_notebook(&mut ed, &mut wasm);
    let end = text(&ed).chars().count();
    ed.set_selection(view, flash_core::Selection::point(end)).unwrap();
    press(&mut ed, "i");
    type_text(
        &mut ed,
        "\n# %% raw data cleanup\nx = 1\n\n# %% markdown export\ny = 2\n\n# %% Notes [markdown]\n# hello\n\n# %% md\n# bye\n",
    );
    press(&mut ed, "esc");
    let saved = notebook_saved(&mut ed, doc);
    let cells: Vec<(String, serde_json::Value)> = saved["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["cell_type"].as_str().unwrap().to_owned(), c["source"].clone()))
        .collect();
    let cell = |kind: &str, src: &str| (kind.to_owned(), serde_json::json!([src]));
    assert_eq!(
        cells[2..],
        [cell("code", "x = 1"), cell("code", "y = 2"), cell("markdown", "hello"), cell("markdown", "bye")],
        "{saved:#}"
    );
}

/// The file named on the command line opens before the plugins boot: a
/// notebook there is shown as cells once jupyter loads.
#[test]
fn a_notebook_opened_before_jupyter_loads_is_shown_as_cells() {
    let mut ed = Editor::new_minimal(100, 30);
    let view = ed.open_document(Document::new(Text::from(NOTEBOOK), Some("nb.ipynb".into())));
    let doc = ed.view(view).unwrap().doc();
    let _ = ed.flush_events();
    ed.load_config("config.toml", Some("[plugins]\nenabled = [\"jupyter\"]\n"));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    assert!(text(&ed).starts_with("# %% [markdown]"), "{}", text(&ed));
    assert!(ed.saves_claimed(doc));
}

/// The programs the plugins asked to run since the last call: who asked,
/// the ticket, the command and its stdin. Nothing runs: the test answers
/// with [`finish_run`].
fn asked_runs(ed: &mut Editor) -> Vec<(flash_core::Owner, u64, Vec<String>, Option<String>)> {
    asked_run_jobs(ed)
        .into_iter()
        .map(|(by, ticket, job)| (by, ticket, job.cmd, job.stdin))
        .collect()
}

/// [`asked_runs`], each with all of its job (its directory too).
fn asked_run_jobs(ed: &mut Editor) -> Vec<(flash_core::Owner, u64, flash_core::procjob::RunJob)> {
    ed.take_requests()
        .into_iter()
        .filter_map(|r| match r {
            flash_core::Request::PluginIo {
                by,
                ticket,
                op: flash_core::PluginIoOp::Run(job),
            } => Some((by, ticket, *job)),
            _ => None,
        })
        .collect()
}

/// The lines of the focused buffer that are cell headers.
fn header_lines(ed: &Editor) -> Vec<usize> {
    text(ed)
        .lines()
        .enumerate()
        .filter(|(_, l)| l.starts_with("# %%"))
        .map(|(i, _)| i)
        .collect()
}

/// The `*notebook-output*` panel's text.
fn output_panel(ed: &Editor) -> String {
    ed.documents()
        .map(|(_, d)| d.text().to_string())
        .find(|t| t.starts_with("Jupyter Outputs"))
        .unwrap_or_default()
}

/// Review of the notebook plugin's runs:
/// - A cell ran in the directory Flash started in, not the notebook's: a
///   notebook in a subdirectory that reads a file beside it (as Jupyter
///   runs it) failed. It runs in the notebook's directory now, when that
///   is inside Flash's (where the plugin may run programs).
/// - With two cells running, the first to finish took the running sign
///   off the other, which still ran.
/// - A cell deleted while it ran left its output on no cell: the output
///   panel listed it under a cell that no longer was, and an undo of
///   the delete put it on whatever cell came back there. It is dropped.
#[test]
fn notebook_runs_go_to_their_cells() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir(root.join("sub")).unwrap();
    let path = root.join("sub/nb.ipynb");
    std::fs::write(&path, NOTEBOOK).unwrap();
    let mut ed = Editor::new_minimal(100, 30);
    ed.set_working_dir(Some(root.clone()));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    load_jupyter(&mut ed);
    let view = ed.open_document(Document::new(Text::from(NOTEBOOK), Some(path.clone())));
    let _ = ed.flush_events();
    wait_ms(&mut ed, &wasm, 0);
    let _ = ed.take_requests();

    // A second code cell below the first.
    let code_at = text(&ed).find("print").unwrap();
    ed.set_selection(view, flash_core::Selection::point(code_at)).unwrap();
    let _ = ed.run_named("nb-new-cell-below", &Context::default());
    press(&mut ed, "i");
    type_text(&mut ed, "1 + 1");
    press(&mut ed, "esc");
    wait_ms(&mut ed, &wasm, 200);
    let _ = ed.take_requests();

    // Both run at once, in the notebook's directory.
    ed.set_selection(view, flash_core::Selection::point(code_at)).unwrap();
    let _ = ed.run_named("nb-run-cell", &Context::default());
    let second_at = text(&ed).find("1 + 1").unwrap();
    ed.set_selection(view, flash_core::Selection::point(second_at)).unwrap();
    let _ = ed.run_named("nb-run-cell", &Context::default());
    let runs = asked_run_jobs(&mut ed);
    assert_eq!(runs.len(), 2);
    for (_, _, job) in &runs {
        assert_eq!(job.cwd.as_deref(), Some(root.join("sub").as_path()));
    }
    let headers = header_lines(&ed);
    assert_eq!(headers.len(), 3);
    assert_eq!(sign_on(&ed, headers[1]), Some('⟳'));
    assert_eq!(sign_on(&ed, headers[2]), Some('⟳'));

    // The first finishes: the second still shows it runs.
    let (by, first, _) = runs[0].clone();
    finish_run(&mut ed, &wasm, by, first, 0, "A-OUT\n");
    assert_ne!(sign_on(&ed, headers[1]), Some('⟳'));
    assert_eq!(sign_on(&ed, headers[2]), Some('⟳'), "the second cell still runs");

    // The second cell deleted while it runs: its output goes nowhere,
    // not even after an undo brings the cell back.
    let _ = ed.run_named("nb-delete-cell", &Context::default());
    let (by, second, _) = runs[1].clone();
    finish_run(&mut ed, &wasm, by, second, 0, "B-OUT\n");
    assert!(output_panel(&ed).contains("A-OUT"), "{}", output_panel(&ed));
    assert!(!output_panel(&ed).contains("B-OUT"), "{}", output_panel(&ed));
    let _ = ed.run_named("undo", &Context::default());
    wait_ms(&mut ed, &wasm, 200);
    let doc = ed.view(view).unwrap().doc();
    let saved = notebook_saved(&mut ed, doc);
    assert!(!saved.to_string().contains("B-OUT"), "{saved:#}");
    assert!(saved.to_string().contains("A-OUT"), "{saved:#}");
}

/// Answers a run [`asked_runs`] saw: it exited with `code`, printing
/// `stdout`.
fn finish_run(ed: &mut Editor, wasm: &WasmPlugins, by: flash_core::Owner, ticket: u64, code: i32, stdout: &str) {
    let out = flash_core::procjob::RunOutput {
        code: Some(code),
        signal: None,
        stdout: stdout.to_owned(),
        stderr: String::new(),
        timed_out: false,
        truncated: false,
        ms: 5,
    };
    ed.deliver_plugin_io(by, ticket, flash_core::IoAnswer::Run(Ok(out)));
    let _ = wasm.pump(ed);
    let _ = ed.flush_events();
}

/// Review of the colab plugin: `:colab-stop <name>` of a session other
/// than the active one cleared the active runtime (the statusline's
/// ` Colab:… ` went) and moved the notebooks' kernel off it, though that
/// runtime still ran. Only a stop of the active session does now.
#[test]
fn stopping_another_colab_session_keeps_the_active_one() {
    let mut ed = Editor::new_minimal(100, 30);
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    let _ = ed.run_named("wasm-load", &Context { arg: Some("colab"), ..Context::default() });
    let _ = ed.run_named("colab-use-as-kernel", &Context::default());
    assert_eq!(ed.get_global_var("jupyter.backend"), Some("colab:default"));
    let var = |ed: &Editor, k: &str| ed.get_global_var(k).unwrap_or("").to_owned();

    let _ = ed.run_named("colab-stop", &Context { arg: Some("other"), ..Context::default() });
    let runs = asked_runs(&mut ed);
    assert_eq!(runs.len(), 1);
    let (by, ticket, cmd, _) = runs[0].clone();
    assert_eq!(cmd, ["colab", "stop", "-s", "other"]);
    finish_run(&mut ed, &wasm, by, ticket, 0, "stopped\n");
    assert_eq!(var(&ed, "colab.active_session"), "default", "the active session stays");
    assert_eq!(var(&ed, "colab.active_hw"), "Colab");
    assert_eq!(var(&ed, "jupyter.backend"), "colab:default", "the kernel stays on it");

    // The active session's own stop clears it, and the kernel goes back
    // to the local Python.
    let _ = ed.run_named("colab-stop", &Context::default());
    let (by, ticket, cmd, _) = asked_runs(&mut ed).remove(0);
    assert_eq!(cmd, ["colab", "stop"]);
    finish_run(&mut ed, &wasm, by, ticket, 0, "");
    assert_eq!(var(&ed, "colab.active_session"), "");
    assert_eq!(var(&ed, "colab.active_hw"), "");
    assert_eq!(var(&ed, "jupyter.backend"), "python3");
    assert_eq!(var(&ed, "jupyter.kernel"), "python3");
}

/// Review of the colab plugin: `:colab-run-selection` with no selection
/// runs the cursor's line. Under the helix keymap the cursor is a
/// one-character selection, which it ran instead: `x`.
#[test]
fn colab_run_selection_runs_the_line_under_a_bare_cursor() {
    let mut ed = Editor::new_minimal(100, 30);
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    let _ = ed.run_named("wasm-load", &Context { arg: Some("colab"), ..Context::default() });
    ed.open_document(Document::new(Text::from("x = 1\ny = 2\n"), Some("s.py".into())));
    press(&mut ed, "j");
    let _ = ed.take_requests();
    let _ = ed.run_named("colab-run-selection", &Context::default());
    let runs = asked_runs(&mut ed);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].3.as_deref(), Some("y = 2"), "{:?}", runs[0]);
    // A selection runs as it is.
    press(&mut ed, "x");
    let _ = ed.run_named("colab-run-selection", &Context::default());
    let runs = asked_runs(&mut ed);
    assert_eq!(runs[0].3.as_deref(), Some("y = 2\n"), "{:?}", runs[0]);
}

/// The statusline row of `ed`'s frame, as the terminal draws it.
/// Review of the notebook plugin's environment picker: it listed the
/// Python on `PATH` by its real path, past every symlink. A venv's
/// `bin/python3` is a symlink to the Python it was made from, so with
/// Flash started in an activated venv, picking "python3 (PATH)" ran
/// cells on the base Python, without the venv's packages. It lists the
/// path `PATH` finds now.
#[test]
fn the_environment_picker_keeps_a_venvs_python() {
    let Some(python) = flash_app::procs::find_on_path("python3") else {
        eprintln!("no python3 on PATH: skipped");
        return;
    };
    let mut ed = Editor::new_minimal(100, 30);
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    load_jupyter(&mut ed);
    let _ = ed.take_requests();
    let _ = ed.run_named("nb-pick-env", &Context::default());
    let runs = asked_runs(&mut ed);
    assert_eq!(runs.len(), 1);
    let (by, ticket, cmd, _) = runs[0].clone();
    assert_eq!(cmd[..2], ["python3", "-c"]);

    // The script, run as from an activated venv: `PATH` finds the venv's
    // python3, a symlink.
    let dir = tempfile::tempdir().unwrap();
    let venv_bin = dir.path().join("venv/bin");
    std::fs::create_dir_all(&venv_bin).unwrap();
    std::os::unix::fs::symlink(std::fs::canonicalize(&python).unwrap(), venv_bin.join("python3")).unwrap();
    let out = std::process::Command::new(&python)
        .arg("-I")
        .arg("-c")
        .arg(&cmd[2])
        .current_dir(dir.path())
        .env("PATH", &venv_bin)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let venv_python = venv_bin.join("python3").display().to_string();
    let line = stdout
        .lines()
        .find(|l| l.starts_with("python3\t"))
        .unwrap_or_else(|| panic!("{stdout}"));
    assert_eq!(line.rsplit('\t').next(), Some(venv_python.as_str()), "{stdout}");

    // Picked, cells run on it.
    finish_run(&mut ed, &wasm, by, ticket, 0, &stdout);
    rank_picker(&mut ed);
    let chosen = stdout.lines().position(|l| l.starts_with("python3\t")).unwrap();
    for _ in 0..chosen {
        press(&mut ed, "down");
    }
    press(&mut ed, "ret");
    let _ = wasm.pump(&mut ed);
    assert_eq!(ed.get_global_var("jupyter.backend"), Some(venv_python.as_str()));
}

/// Ranks the open picker's items, as the frontend's picker worker does.
fn rank_picker(ed: &mut Editor) {
    for request in ed.take_requests() {
        if let flash_core::Request::PickerMatch(job) = request
            && let Some(done) = flash_app::picker::run_match(&job)
        {
            let _ = ed.picker_matched(done);
        }
    }
}

/// Registers the languages the app does at startup (a notebook's buffer
/// is Python).
fn register_languages(ed: &mut Editor) {
    for info in flash_syntax::languages() {
        ed.register_language(info, flash_core::Owner::BUILTIN).unwrap();
    }
}

fn status_row(ed: &Editor) -> String {
    let mut renderer = flash_term::Renderer::new();
    let (grid, _) = renderer.compose_grid(ed, 0, true).expect("a screen");
    let last = grid.height() - 1;
    grid.row(last).iter().map(|c| c.symbol.as_str()).collect()
}

/// Owner, follow-up to the notebook plugin: the statusline never showed
/// the notebook's kernel (` py:… `) or Colab runtime (` Colab:… `). The
/// statusline plugin read them with `get_global_var` while rendering,
/// when the editor is not reachable, so it always found nothing. They
/// come in the render's context now, and a change renders again.
#[test]
fn the_statusline_shows_the_notebook_kernel_and_colab_runtime() {
    let mut ed = Editor::new_minimal(200, 30);
    register_languages(&mut ed);
    ed.load_config("config.toml", Some("[plugins]\nenabled = [\"jupyter\"]\n"));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    assert!(!status_row(&ed).contains(" py:"), "{}", status_row(&ed));
    ed.open_document(Document::new(Text::from(NOTEBOOK), Some("nb.ipynb".into())));
    let _ = ed.flush_events();
    wait_ms(&mut ed, &wasm, 0);
    assert!(status_row(&ed).contains(" py:python3 "), "{}", status_row(&ed));

    // A variable set later (as colab does on connecting) shows at the
    // next frame.
    ed.set_global_var("colab.active_hw", "T4").unwrap();
    assert!(status_row(&ed).contains(" Colab:T4 "), "{}", status_row(&ed));
    ed.set_global_var("colab.active_hw", "").unwrap();
    assert!(!status_row(&ed).contains("Colab:"), "{}", status_row(&ed));
}

/// Review of the statusline plugin: once a notebook had opened, every
/// buffer showed its kernel (` py:python3 `), a Rust file's or a
/// Markdown note's too, though the kernel runs only Python cells. It
/// shows in Python buffers now, notebooks among them.
#[test]
fn the_notebook_kernel_shows_only_in_python_buffers() {
    let mut ed = Editor::new_minimal(200, 30);
    register_languages(&mut ed);
    ed.load_config("config.toml", Some("[plugins]\nenabled = [\"jupyter\"]\n"));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    ed.open_document(Document::new(Text::from(NOTEBOOK), Some("nb.ipynb".into())));
    let _ = ed.flush_events();
    wait_ms(&mut ed, &wasm, 0);
    assert!(status_row(&ed).contains(" py:python3 "), "{}", status_row(&ed));

    ed.open_document(Document::new(Text::from("fn main() {}\n"), Some("main.rs".into())));
    let _ = ed.flush_events();
    wait_ms(&mut ed, &wasm, 0);
    assert!(!status_row(&ed).contains(" py:"), "{}", status_row(&ed));

    ed.open_document(Document::new(Text::from("print(1)\n"), Some("run.py".into())));
    let _ = ed.flush_events();
    wait_ms(&mut ed, &wasm, 0);
    assert!(status_row(&ed).contains(" py:python3 "), "{}", status_row(&ed));
}

/// A notebook of `cells` code cells of `lines` lines each, each with an
/// image output of `image_kb` KB (none for 0).
fn big_notebook(cells: usize, lines: usize, image_kb: usize) -> String {
    let body: Vec<String> = (0..lines).map(|i| format!("x_{i} = {i} * 2\n")).collect();
    let outputs = if image_kb == 0 {
        serde_json::json!([])
    } else {
        serde_json::json!([{
            "output_type": "display_data", "metadata": {},
            "data": {"image/png": "A".repeat(image_kb * 1024), "text/plain": ["<Figure>"]},
        }])
    };
    let cell = serde_json::json!({
        "cell_type": "code", "execution_count": null, "metadata": {},
        "outputs": outputs, "source": body,
    });
    serde_json::json!({
        "cells": vec![cell; cells],
        "metadata": {}, "nbformat": 4, "nbformat_minor": 4,
    })
    .to_string()
}

/// The `decorate_lines` sign on `line` of the focused buffer, if any.
fn sign_on(ed: &Editor, line: usize) -> Option<char> {
    let view = ed.focus().unwrap();
    let doc = ed.view_document(view).unwrap().1;
    let text = doc.text();
    let at = text.line_range(line).unwrap().start;
    let mut sign = None;
    doc.markers().for_each_in(at..=at, |m| {
        if text.line_of_offset(m.start).ok() == Some(line)
            && let Some(s) = doc.markers().decor(m.id).and_then(|d| d.sign)
        {
            sign = Some(s.ch);
        }
    });
    sign
}

/// Follow-up to the notebook plugin: every key in a notebook copied the
/// whole buffer into the plugin, found every cell again and redrew a
/// decoration per line (an 84 KB notebook: 2 ms a cursor move, 4 ms a
/// typed key), and a notebook past a few kilobytes was never shown as
/// cells on open: that ran in the event's per-frame fuel. Now an edit
/// redraws once editing pauses, a move uses the cells found last, and the
/// open runs from a timer on the command budget.
#[test]
fn large_notebooks_open_as_cells_and_keys_stay_fast() {
    let budget_us = if cfg!(debug_assertions) { 20_000 } else { 200 };
    for (cells, lines, image_kb) in [(200, 20, 0), (500, 40, 0), (100, 20, 16)] {
        let mut ed = Editor::new_minimal(120, 40);
        let mut wasm = WasmPlugins::new(Default::default(), None);
        wasm.boot(&mut ed);
        load_jupyter(&mut ed);
        let json = big_notebook(cells, lines, image_kb);
        let view = ed.open_document(Document::new(Text::from(json.as_str()), Some("big.ipynb".into())));
        let doc = ed.view(view).unwrap().doc();
        let _ = ed.flush_events();
        let t = Instant::now();
        wait_ms(&mut ed, &wasm, 0);
        let open = t.elapsed();
        assert!(text(&ed).starts_with("# %% [code]\nx_0 = 0 * 2\n"), "{cells}x{lines}: {}", ed.message());
        assert_eq!(text(&ed).matches("# %% [code]").count(), cells);
        assert!(ed.saves_claimed(doc));
        assert_eq!(sign_on(&ed, 0), Some('▶'), "the first cell is active");
        assert_eq!(sign_on(&ed, 1), Some('▌'));
        assert_eq!(sign_on(&ed, lines + 3), Some('│'), "the second cell's body");

        let n = 100u32;
        let t = Instant::now();
        for _ in 0..n {
            press(&mut ed, "j");
            let _ = ed.flush_events();
        }
        let per_move = t.elapsed() / n;
        press(&mut ed, "i");
        let t = Instant::now();
        for _ in 0..n {
            press(&mut ed, "a");
            let _ = ed.flush_events();
        }
        let per_key = t.elapsed() / n;
        press(&mut ed, "esc");
        // Editing paused: the cells are redrawn with the cursor's cell
        // (line 100; a cell is its header, its lines and a blank line)
        // active.
        let t = Instant::now();
        wait_ms(&mut ed, &wasm, 200);
        let redraw = t.elapsed();
        let header = 100 / (lines + 2) * (lines + 2);
        assert_eq!(sign_on(&ed, header + 1), Some('▌'), "{cells}x{lines}");
        assert_eq!(sign_on(&ed, 1), Some('│'));
        assert!(text(&ed).contains(&"a".repeat(n as usize)));
        // The save still writes the notebook, with the typed text.
        let saved = notebook_saved(&mut ed, doc);
        assert_eq!(saved["cells"].as_array().unwrap().len(), cells);
        // Into the last cell, then away before its redraw, and back: the
        // notebook is redrawn with that cell active (`view-focus`), on the
        // command budget.
        let last_header = (cells - 1) * (lines + 2);
        let at = ed.document(doc).unwrap().text().line_range(last_header + 1).unwrap().start;
        ed.set_selection(view, flash_core::Selection::point(at)).unwrap();
        let _ = ed.flush_events();
        ed.open_document(Document::new(Text::from("x = 1\n"), Some("other.py".into())));
        let _ = ed.flush_events();
        ed.set_focus(view).unwrap();
        let _ = ed.flush_events();
        wait_ms(&mut ed, &wasm, 0);
        assert_eq!(sign_on(&ed, last_header + 1), Some('▌'), "{cells}x{lines}: redrawn on return");
        assert_eq!(sign_on(&ed, header + 1), Some('│'));
        // The cursor rests in another cell, nothing edited: redrawn with
        // it active.
        let at = ed.document(doc).unwrap().text().line_range(1).unwrap().start;
        ed.set_selection(view, flash_core::Selection::point(at)).unwrap();
        let _ = ed.flush_events();
        let t = Instant::now();
        wait_ms(&mut ed, &wasm, 50);
        let active = t.elapsed();
        assert_eq!(sign_on(&ed, 1), Some('▌'), "{cells}x{lines}: the first cell active");
        assert_eq!(sign_on(&ed, last_header + 1), Some('│'));
        println!(
            "notebook {cells}x{lines}, {image_kb} KB images ({} KB): open {open:?}, move {per_move:?}, key {per_key:?}, redraw {redraw:?}, cell change {active:?}",
            json.len() / 1024
        );
        assert!(per_move.as_micros() < budget_us, "a move took {per_move:?}");
        assert!(per_key.as_micros() < budget_us, "a key took {per_key:?}");
    }
}

// ---- ADR-019: typed services across runtimes ----

/// Provides `wasm.greet` (`hello` answers "hello from wasm").
const GREETER: &str = r##"
(module
  (import "flash" "service_register" (func $reg (param i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "{\"name\":\"wasm.greet\",\"version\":[1,0],\"methods\":[{\"name\":\"hello\",\"params\":[\"str\"],\"returns\":\"str\"}]}")
  (data (i32.const 1000) "{\"ok\":\"hello from wasm\"}")
  (func (export "flash_alloc") (param i32) (result i32) (i32.const 4096))
  (func (export "flash_dealloc") (param i32 i32))
  (func (export "flash_init") (result i32)
    (call $reg (i32.const 0) (i32.const 99)))
  (func (export "flash_service_invoke") (param i32 i32) (result i64)
    (i64.const 4294967296024))
)"##;

/// At init, calls the Luau `luau.shout` (which must answer "HI"), then
/// the core's `core.fs` and `core.proc` without grants (both refused).
const CALLER: &str = r##"
(module
  (import "flash" "service_call" (func $call (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "{\"service\":\"luau.shout\",\"method\":\"shout\",\"args\":[\"hi\"]}")
  (data (i32.const 100) "{\"service\":\"core.fs\",\"method\":\"read\",\"args\":[\"/etc/passwd\"]}")
  (data (i32.const 200) "{\"service\":\"core.proc\",\"method\":\"run\",\"args\":[[\"sh\",\"-c\",\"true\"]]}")
  (func (export "flash_alloc") (param i32) (result i32) (i32.const 4096))
  (func (export "flash_dealloc") (param i32 i32))
  (func (export "flash_init") (result i32)
    (if (i32.le_s (call $call (i32.const 0) (i32.const 55) (i32.const 8192) (i32.const 2048)) (i32.const 0))
      (then (return (i32.const 1))))
    ;; {"ok":"HI"}
    (if (i32.ne (i32.load (i32.const 8192)) (i32.const 0x6b6f227b)) (then (return (i32.const 2))))
    (if (i32.ne (i32.load16_u (i32.const 8199)) (i32.const 0x4948)) (then (return (i32.const 3))))
    ;; {"err":{"kind":"capability-denied", ...}}
    (drop (call $call (i32.const 100) (i32.const 60) (i32.const 8192) (i32.const 2048)))
    (if (i32.ne (i32.load (i32.const 8208)) (i32.const 0x61706163)) (then (return (i32.const 4))))
    (drop (call $call (i32.const 200) (i32.const 66) (i32.const 8192) (i32.const 2048)))
    (if (i32.ne (i32.load (i32.const 8208)) (i32.const 0x61706163)) (then (return (i32.const 5))))
    (i32.const 0))
)"##;

fn run_arg(ed: &mut Editor, name: &str, arg: &str) {
    let _ = ed.run_named(
        name,
        &Context {
            arg: Some(arg),
            ..Context::default()
        },
    );
}

#[test]
fn services_cross_between_wasm_luau_and_the_core_under_the_callers_grants() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("home")).unwrap();
    let mut ed = Editor::new_minimal(100, 30);
    ed.open_document(Document::new(Text::from("abc\n"), None));
    // As a frontend does before plugins start: the gate checks paths.
    ed.set_plugin_places(flash_core::grant::PluginPlaces {
        home: root.join("home"),
        start: root.join("home"),
        data: root.join("data"),
    });
    let mut wasm = WasmPlugins::new(flash_wasm::WasmLimits::default(), None);
    let _ = wasm.boot(&mut ed);
    let mut luau = LuauHost::new(LuauLimits::default()).unwrap();
    luau.load(
        &mut ed,
        "lp",
        r#"local ed = ...
        ed:provide("luau.shout", {
            shout = function(ed, s) SHOUTED = s; return string.upper(s) end,
        })
        ed:command("greet", "", function(ed)
            KEPT = ed:service("wasm.greet")
            ed:notify(KEPT.hello(ed, "you"))
        end)
        ed:command("greet-later", "", function(ed)
            local ok, e = pcall(KEPT.hello, ed, "you")
            ed:notify(tostring(ed:service("wasm.greet")) .. " " .. tostring(ok) .. " " .. tostring(e))
        end)
        ed:command("shouted", "", function(ed) ed:notify(tostring(SHOUTED)) end)"#,
    )
    .unwrap();

    // A module's service, called from Luau (the module loaded as a user
    // would: `:wasm-load <path>`).
    let path = root.join("greeter.wasm");
    std::fs::write(&path, wat::parse_str(GREETER).unwrap()).unwrap();
    run_arg(&mut ed, "wasm-load", &path.display().to_string());
    assert!(ed.message().contains("loaded"), "{}", ed.message());
    let greeter = ed.services().get("wasm.greet").map(|d| d.owner);
    assert_eq!(greeter.and_then(|o| ed.owner_name(o)), Some("wasm:greeter"));
    let _ = ed.run_named("greet", &Context::default());
    assert_eq!(ed.message(), "hello from wasm");

    // A Luau service, called from a module; the core's files and
    // programs refused to a module without grants, before any frontend.
    wasm.host()
        .load_bytes(&mut ed, "caller", &wat::parse_str(CALLER).unwrap(), None)
        .expect("the module's checks hold");
    assert!(ed.message().contains("may not run sh"), "{}", ed.message());
    let caller = wasm
        .loaded()
        .into_iter()
        .find(|p| p.name == "caller")
        .unwrap()
        .owner;
    assert!(
        !ed.take_requests().iter().any(|r| matches!(
            r,
            flash_core::Request::PluginIo { by, .. } if *by == caller
        )),
        "nothing of the caller's reached the frontend"
    );
    let _ = ed.run_named("shouted", &Context::default());
    assert_eq!(ed.message(), "hi");

    // `:wasm-unload` withdraws the module's service.
    run_arg(&mut ed, "wasm-unload", "greeter");
    assert!(ed.services().get("wasm.greet").is_none());
    let _ = ed.run_named("greet-later", &Context::default());
    let said = ed.message().to_owned();
    assert!(said.starts_with("nil false"), "{said}");
    assert!(
        said.contains("no service") || said.contains("withdrawn"),
        "{said}"
    );
}

// ---- ADR-020: declarative plugin UI ----

/// `s` as the inside of a WAT string.
fn wat_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// At init, opens a float through `core.ui` (a divider, a list whose
/// first item activates as `open`, a badge) and keeps the panel's number
/// from the answer; on an `activate` event, replaces the tree.
fn ui_demo_module() -> Vec<u8> {
    let open = r#"{"service":"core.ui","method":"open_surface","args":[{"kind":"float","title":"Demo","tree":{"type":"column","children":[{"type":"divider","title":"Files"},{"type":"list","id":"files","items":[{"key":"a","text":"alpha","action":"open"},{"key":"b","text":"beta"}]},{"type":"badge","label":"2 files","scope":"diagnostic.info"}]}}]}"#;
    let prefix = r#"{"service":"core.ui","method":"update_surface","args":["#;
    let suffix = r#",{"type":"column","children":[{"type":"divider","title":"Opened"},{"type":"list","id":"files","items":[{"key":"a","text":"alpha (open)"}]},{"type":"badge","label":"done","scope":"diagnostic.info"}]}]}"#;
    let wat = format!(
        r#"(module
  (import "flash" "service_call" (func $call (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (global $plen (mut i32) (i32.const 0))
  (data (i32.const 0) "{open}")
  (data (i32.const 2000) "{prefix}")
  (data (i32.const 2200) "{suffix}")
  (func (export "flash_alloc") (param i32) (result i32) (i32.const 16384))
  (func (export "flash_dealloc") (param i32 i32))
  ;; Copies the digits at $src to $dst: how many.
  (func $digits (param $src i32) (param $dst i32) (result i32)
    (local $i i32) (local $c i32)
    (block $done
      (loop $next
        (local.set $c (i32.load8_u (i32.add (local.get $src) (local.get $i))))
        (br_if $done (i32.ge_u (i32.sub (local.get $c) (i32.const 48)) (i32.const 10)))
        (i32.store8 (i32.add (local.get $dst) (local.get $i)) (local.get $c))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $next)))
    (local.get $i))
  (func $copy (param $src i32) (param $dst i32) (param $n i32)
    (local $i i32)
    (block $done
      (loop $next
        (br_if $done (i32.ge_u (local.get $i) (local.get $n)))
        (i32.store8 (i32.add (local.get $dst) (local.get $i))
          (i32.load8_u (i32.add (local.get $src) (local.get $i))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $next))))
  (func (export "flash_init") (result i32)
    (if (i32.le_s (call $call (i32.const 0) (i32.const {open_len}) (i32.const 8192) (i32.const 2048)) (i32.const 0))
      (then (return (i32.const 1))))
    ;; {{"ok":{{"$panel":N}}}}: the number from byte 16.
    (global.set $plen (call $digits (i32.const 8208) (i32.const 6000)))
    (if (i32.eqz (global.get $plen)) (then (return (i32.const 2))))
    (i32.const 0))
  (func (export "flash_on_ui") (param $ptr i32) (param $len i32) (result i32)
    ;; Only an activated item's event starts {{"action":
    (if (i64.ne (i64.load (local.get $ptr)) (i64.const 0x6E6F69746361227B))
      (then (return (i32.const 0))))
    (call $copy (i32.const 2000) (i32.const 4000) (i32.const {prefix_len}))
    (call $copy (i32.const 6000) (i32.add (i32.const 4000) (i32.const {prefix_len})) (global.get $plen))
    (call $copy (i32.const 2200)
      (i32.add (i32.add (i32.const 4000) (i32.const {prefix_len})) (global.get $plen))
      (i32.const {suffix_len}))
    (drop (call $call (i32.const 4000)
      (i32.add (i32.const {fixed_len}) (global.get $plen)) (i32.const 8192) (i32.const 2048)))
    (i32.const 0))
)"#,
        open = wat_str(open),
        prefix = wat_str(prefix),
        suffix = wat_str(suffix),
        open_len = open.len(),
        prefix_len = prefix.len(),
        suffix_len = suffix.len(),
        fixed_len = prefix.len() + suffix.len(),
    );
    wat::parse_str(&wat).unwrap()
}

/// The text of rows `0..height` of the frame, one string a row.
fn screen_rows(ed: &Editor) -> Vec<String> {
    let mut renderer = flash_term::Renderer::new();
    let (grid, _) = renderer.compose_grid(ed, 0, true).expect("a screen");
    (0..grid.height())
        .map(|y| grid.row(y).iter().map(|c| c.symbol.as_str()).collect())
        .collect()
}

fn surface_tree(ed: &Editor) -> flash_core::ui::UiNode {
    let (_, s) = ed.surfaces().next().expect("a surface");
    s.tree.clone()
}

#[test]
fn a_wasm_plugin_composes_a_float_and_answers_its_events() {
    use flash_core::ui::UiNode;
    let dir = tempfile::tempdir().unwrap();
    let mut ed = Editor::new_minimal(80, 24);
    ed.open_document(Document::new(Text::from("abc\n"), None));
    let mut wasm = WasmPlugins::new(flash_wasm::WasmLimits::default(), None);
    let _ = wasm.boot(&mut ed);
    let path = dir.path().join("uidemo.wasm");
    std::fs::write(&path, ui_demo_module()).unwrap();
    run_arg(&mut ed, "wasm-load", &path.display().to_string());
    assert!(ed.message().contains("loaded"), "{}", ed.message());

    // The float, its widgets laid out and drawn in a frame.
    let (id, surface) = ed.surfaces().next().expect("the module's surface");
    assert_eq!(ed.owner_name(surface.owner), Some("wasm:uidemo"));
    assert_eq!(ed.focused_surface(), Some(id));
    let rows = screen_rows(&ed);
    let all = rows.join("\n");
    assert!(rows.iter().any(|r| r.contains("╭─ Demo")), "{all}");
    assert!(rows.iter().any(|r| r.contains("── Files ──")), "{all}");
    assert!(rows.iter().any(|r| r.contains("alpha")), "{all}");
    assert!(rows.iter().any(|r| r.contains(" 2 files ")), "{all}");
    assert!(rows.iter().any(|r| r.contains('╰')), "{all}");

    // `ret` activates the selected item; the module's answer replaces the
    // tree, laid out again.
    press(&mut ed, "ret");
    let UiNode::Column { children, .. } = surface_tree(&ed) else {
        panic!("{:?}", surface_tree(&ed));
    };
    assert_eq!(
        children[0],
        UiNode::Divider {
            title: Some("Opened".into())
        }
    );
    assert!(screen_rows(&ed).iter().any(|r| r.contains("alpha (open)")));
    assert_eq!(ed.focused_surface(), Some(id), "the focus stays");

    // `:wasm-unload` takes the surface with it.
    run_arg(&mut ed, "wasm-unload", "uidemo");
    assert_eq!(ed.surfaces().count(), 0);
    assert_eq!(ed.panels().count(), 0);
    assert_eq!(ed.focused_surface(), None);
    assert!(!screen_rows(&ed).join("\n").contains("alpha"));
}

#[test]
fn a_luau_plugin_docks_a_table_through_core_ui() {
    let mut ed = Editor::new_minimal(80, 24);
    ed.open_document(Document::new(Text::from("abc\n"), None));
    let mut luau = LuauHost::new(LuauLimits::default()).unwrap();
    luau.load(
        &mut ed,
        "jobs",
        r#"local ed = ...
        GOT = {}
        ed:on("plugin", { name = "core.ui" }, function(ed, events)
            for _, e in ipairs(events) do
                GOT[#GOT + 1] = e.data.type .. ":" .. tostring(e.data.key)
                    .. ":" .. tostring(e.data.panel == PANEL)
            end
        end)
        ed:command("jobs", "", function(ed)
            local ui = ed:service("core.ui")
            PANEL = ui.open_surface(ed, {
                kind = "dock", side = "bottom", height = 6, title = "Jobs",
                tree = {
                    type = "table", id = "jobs", headers = { "Name", "State" },
                    rows = { { "build", "ok" }, { "test", "running" } },
                },
            })
        end)
        ed:command("got", "", function(ed) ed:notify(table.concat(GOT, ",")) end)"#,
    )
    .unwrap();
    let _ = ed.run_named("jobs", &Context::default());
    assert_eq!(ed.surfaces().count(), 1, "{}", ed.message());
    let rows = screen_rows(&ed);
    let all = rows.join("\n");
    // The dock's title row, the header row and both rows, above the
    // status line.
    let title = rows
        .iter()
        .position(|r| r.starts_with("─ Jobs"))
        .expect(&all);
    assert_eq!(title, 24 - 1 - 6, "{all}");
    assert!(rows[title + 1].starts_with("Name   State"), "{all}");
    assert!(rows[title + 2].starts_with("build  ok"), "{all}");
    assert!(rows[title + 3].starts_with("test   running"), "{all}");

    // Its events reach the plugin, the panel as the handle it was given.
    press(&mut ed, "down");
    press(&mut ed, "ret");
    let _ = ed.run_named("got", &Context::default());
    assert_eq!(ed.message(), "select:test:true,activate:test:true");

    // Unloading the plugin closes the dock; the tiles get their rows back.
    let _ = luau.unload(&mut ed, "jobs");
    assert_eq!(ed.surfaces().count(), 0);
    assert_eq!(ed.tiles()[0].1.height, 23);
}

// ---- ADR-021: semantic tokens, folding ranges, linked editing ----

/// The scripted fake server (a `flash-lsp` binary), built if needed: it
/// is another package's binary, so cargo does not build it for these
/// tests by itself.
fn fake_server() -> std::path::PathBuf {
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_flash"));
    let fake = exe.with_file_name("flash-fake-lsp");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let mut build = std::process::Command::new(cargo);
    build.args(["build", "-q", "-p", "flash-lsp", "--bin", "flash-fake-lsp"]);
    if !cfg!(debug_assertions) {
        build.arg("--release");
    }
    let status = build.status().expect("cargo runs");
    assert!(status.success() && fake.exists(), "{}", fake.display());
    fake
}

/// An editor with the fake server (`--language-features`) on a Rust
/// buffer, the bundled keymaps booted, and what the app's loop does
/// played here: requests to the server's manager thread and the syntax
/// worker, its events back, and the editor's timers fired when due (time
/// runs as fast as the deadlines come).
struct LanguageRig {
    ed: Editor,
    lsp: flash_lsp::Lsp,
    events: std::sync::mpsc::Receiver<flash_lsp::LspEvent>,
    syntax: flash_syntax::Syntax,
    parsed: Option<flash_syntax::DocState>,
    doc: flash_core::DocumentId,
    view: flash_core::ViewId,
    _dir: tempfile::TempDir,
}

impl LanguageRig {
    fn new(text: &str, theme: &str) -> LanguageRig {
        let dir = tempfile::tempdir().unwrap();
        let mut ed = Editor::new_minimal(60, 12);
        register_languages(&mut ed);
        let config = format!(
            "[options]\nlsp = true\n[language-server.fake]\ncommand = {:?}\nargs = [\"--language-features\"]\n[languages.rust]\nlanguage-servers = [\"fake\"]\n[theme]\n{theme}",
            fake_server().display().to_string(),
        );
        ed.load_config("test", Some(&config));
        assert_eq!(ed.config_errors(), []);
        let mut wasm = WasmPlugins::new(Default::default(), None);
        let _ = wasm.boot(&mut ed);
        let doc = ed.open(Text::from(text), Some(dir.path().join("a.rs")));
        let view = ed.open_view(doc).unwrap();
        let (tx, events) = std::sync::mpsc::channel();
        let lsp = flash_lsp::Lsp::spawn(move |e| tx.send(e).is_ok(), flash_lsp::Options::default())
            .unwrap();
        LanguageRig {
            ed,
            lsp,
            events,
            syntax: flash_syntax::Syntax::new(),
            parsed: None,
            doc,
            view,
            _dir: dir,
        }
    }

    /// Hands the editor's requests over: syntax jobs run here, the rest
    /// go to the language servers' manager.
    fn serve(&mut self) {
        let cancel = std::sync::atomic::AtomicBool::new(false);
        for r in self.ed.take_requests() {
            match r {
                flash_core::Request::Syntax(job) => {
                    if let Some(done) = self.syntax.run(&mut self.parsed, job, &cancel) {
                        let _ = self.ed.syntax_done(done);
                    }
                }
                r => {
                    let _ = self.lsp.handle(r);
                }
            }
        }
    }

    /// An event into the editor, as the app's loop applies it.
    fn apply(&mut self, e: flash_lsp::LspEvent) {
        use flash_lsp::LspEvent;
        let ed = &mut self.ed;
        let _ = match e {
            LspEvent::Attached { doc, session } => ed.lsp_attached(doc, session),
            LspEvent::Capabilities {
                doc,
                session,
                trigger_characters,
                resolve_provider,
            } => ed.lsp_capabilities(doc, session, trigger_characters, resolve_provider),
            LspEvent::Features {
                doc,
                session,
                features,
            } => ed.lsp_features(doc, session, features),
            LspEvent::DiagnosticsReady => {
                for batch in self.lsp.take_diagnostics() {
                    let _ = ed.lsp_diagnostics(batch);
                }
                flash_core::Effects::default()
            }
            LspEvent::Reply(reply) => ed.lsp_reply_outcome(reply).0,
            LspEvent::Stopped { doc, session } => ed.lsp_stopped(doc, session),
            LspEvent::Status(message) => ed.notify(message),
            LspEvent::Failed { doc, why } => ed.lsp_failed(doc, why),
        };
    }

    /// Runs the loop until an answer `want` accepts arrives: returned, not
    /// applied (the test applies it when it chooses).
    fn answer(
        &mut self,
        what: &str,
        want: impl Fn(&flash_core::lsp::ReplyBody) -> bool,
    ) -> flash_core::lsp::Reply {
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        loop {
            self.serve();
            if let Some(due) = self.ed.deadline() {
                let _ = self.ed.tick_at(due);
                self.serve();
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out waiting for {what}");
            match self
                .events
                .recv_timeout(left.min(std::time::Duration::from_millis(20)))
            {
                Ok(flash_lsp::LspEvent::Reply(r)) if want(&r.body) => return r,
                Ok(e) => self.apply(e),
                Err(_) => {}
            }
        }
    }

    fn apply_answer(&mut self, reply: flash_core::lsp::Reply) -> flash_core::lsp::ReplyOutcome {
        self.ed.lsp_reply_outcome(reply).1
    }

    fn text(&self) -> String {
        self.ed.document(self.doc).unwrap().text().to_string()
    }

    fn lsp_spans(&self) -> Vec<(usize, usize)> {
        self.ed
            .document(self.doc)
            .unwrap()
            .semantic()
            .source(flash_core::semantic::SemanticSource::Lsp)
            .unwrap_or_default()
            .iter()
            .map(|s| (s.start, s.end))
            .collect()
    }

    fn commit(&mut self, at: usize, insert: &str) {
        let len = self.ed.document(self.doc).unwrap().text().byte_len();
        let c = flash_core::ChangeSet::from_edits(len, [(at..at, insert)]).unwrap();
        self.ed
            .commit(self.view, flash_core::Transaction::new(c, None))
            .unwrap();
    }
}

impl Drop for LanguageRig {
    fn drop(&mut self) {
        self.lsp.shutdown(std::time::Duration::from_secs(2));
    }
}

fn semantic_answer(b: &flash_core::lsp::ReplyBody) -> bool {
    matches!(b, flash_core::lsp::ReplyBody::SemanticTokens { .. })
}

fn folding_answer(b: &flash_core::lsp::ReplyBody) -> bool {
    matches!(b, flash_core::lsp::ReplyBody::FoldingRanges(_))
}

fn linked_answer(b: &flash_core::lsp::ReplyBody) -> bool {
    matches!(b, flash_core::lsp::ReplyBody::LinkedEditing(_))
}

/// The cell where `needle` starts on screen, and its style.
fn cell_style(ed: &Editor, needle: &str) -> flash_core::theme::Style {
    let mut renderer = flash_term::Renderer::new();
    let (grid, _) = renderer.compose_grid(ed, 0, true).expect("a screen");
    for y in 0..grid.height() {
        let cells = grid.row(y);
        let row: Vec<&str> = cells.iter().map(|c| c.symbol.as_str()).collect();
        for x in 0..row.len() {
            if row[x..].concat().starts_with(needle) {
                return cells[x].style;
            }
        }
    }
    panic!(
        "{needle:?} is not on screen:\n{}",
        screen_rows(ed).join("\n")
    );
}

/// The server's semantic tokens are drawn over the Tree-sitter
/// highlights: a modifier's overlay adds to the syntax colour, a refined
/// scope the theme lacks falls back to its parent; an edit before the
/// answer arrives moves them with the text, and the tokens stay drawn
/// (mapped) until the next answer, which the server sends as a delta.
#[test]
fn semantic_tokens_layer_over_syntax_follow_edits_and_fall_back_in_the_theme() {
    use flash_core::theme::{Attributes, Color};
    let mut rig = LanguageRig::new(
        "fn old_main() {\n    let x = 1;\n}\n",
        "\"syntax.variable\" = { fg = \"#00ff00\" }\n",
    );
    let first = rig.answer("semantic tokens", semantic_answer);
    // Typed before the answer is applied: five bytes at the start.
    rig.commit(0, "// c\n");
    assert_eq!(rig.apply_answer(first), flash_core::lsp::ReplyOutcome::Used);
    // fn, old_main, let, x: each five bytes on.
    assert_eq!(rig.lsp_spans(), [(5, 7), (8, 16), (25, 28), (29, 30)]);

    // `old_main` keeps the Tree-sitter function colour, struck through
    // as deprecated (the overlay the server's modifier adds).
    let function = rig.ed.scope("syntax.function");
    let function = rig.ed.scope_style(function);
    let old = cell_style(&rig.ed, "old_main");
    assert_eq!(old.fg, function.fg);
    assert!(old.attributes.contains(Attributes::STRIKE), "{old:?}");
    // `x` is `syntax.variable.readonly`, which the theme lacks: drawn as
    // `syntax.variable`.
    let doc = rig.ed.document(rig.doc).unwrap();
    let x = doc.semantic().spans()[3];
    let variable = rig.ed.scope("syntax.variable");
    assert_ne!(x.scope, variable);
    assert_eq!(rig.ed.scope_style(x.scope), rig.ed.scope_style(variable));
    let x_cell = cell_style(&rig.ed, "x = 1");
    assert_eq!(x_cell.fg, Color::Rgb(0, 255, 0));
    assert!(!x_cell.attributes.contains(Attributes::STRIKE));

    // The next answer (after typing pauses) replaces them: the same
    // tokens, drawn without a gap in between.
    rig.commit(0, "\n");
    assert_eq!(rig.lsp_spans(), [(6, 8), (9, 17), (26, 29), (30, 31)]);
    let next = rig.answer("the next semantic tokens", semantic_answer);
    assert_eq!(rig.apply_answer(next), flash_core::lsp::ReplyOutcome::Used);
    assert_eq!(rig.lsp_spans(), [(6, 8), (9, 17), (26, 29), (30, 31)]);
    assert!(
        cell_style(&rig.ed, "old_main")
            .attributes
            .contains(Attributes::STRIKE)
    );
}

/// The server's folding ranges, closed and opened with the bundled
/// keymaps' keys: a closed fold shows the range's `collapsedText`, a
/// range without one the default placeholder.
#[test]
fn folding_ranges_close_open_and_toggle_with_the_keymaps() {
    let mut rig = LanguageRig::new("// one\n// two\nfn f() {\n    let y = 2;\n}\ntail\n", "");
    let folds = rig.answer("folding ranges", folding_answer);
    assert_eq!(rig.apply_answer(folds), flash_core::lsp::ReplyOutcome::Used);
    assert_eq!(
        rig.ed
            .document(rig.doc)
            .unwrap()
            .fold_ranges()
            .iter()
            .count(),
        2
    );
    let shown = |rig: &LanguageRig| screen_rows(&rig.ed).join("\n");
    let collapsed = |rig: &LanguageRig| {
        let d = rig.ed.document(rig.doc).unwrap();
        d.display().folds().iter().filter(|f| f.collapsed).count()
    };
    // The default keymap's keys (`helix-mode`): the cursor on `fn f() {`.
    rig.ed
        .set_selection(rig.view, flash_core::Selection::point(14))
        .unwrap();
    press(&mut rig.ed, "z c");
    let all = shown(&rig);
    assert!(all.contains("{…}"), "{all}");
    assert!(!all.contains("let y"), "{all}");
    assert!(all.contains("tail"), "{all}");
    press(&mut rig.ed, "z o");
    assert!(shown(&rig).contains("let y"));
    press(&mut rig.ed, "z a");
    assert!(!shown(&rig).contains("let y"));
    press(&mut rig.ed, "z a");
    assert!(shown(&rig).contains("let y"));
    press(&mut rig.ed, "z C");
    assert_eq!(collapsed(&rig), 2);
    let all = shown(&rig);
    assert!(
        all.contains(flash_core::display::FOLD_PLACEHOLDER.trim()),
        "{all}"
    );
    assert!(!all.contains("// two") && !all.contains("let y"), "{all}");
    press(&mut rig.ed, "z O");
    assert_eq!(collapsed(&rig), 0);
    press(&mut rig.ed, "z A");
    assert_eq!(collapsed(&rig), 2);
    press(&mut rig.ed, "z A");
    assert_eq!(collapsed(&rig), 0);
    // The other keymap's keys for the whole buffer.
    switch_keymap(&mut rig.ed, "neovim-mode");
    press(&mut rig.ed, "z M");
    assert_eq!(collapsed(&rig), 2);
    press(&mut rig.ed, "z R");
    assert_eq!(collapsed(&rig), 0);
    assert!(shown(&rig).contains("let y"));
}

/// Typing in a tag's name mirrors it into its pair's; an answer whose
/// other range changed before it arrived is refused whole, so it never
/// writes over newer text.
#[test]
fn linked_editing_mirrors_typing_and_refuses_stale_answers() {
    let mut rig = LanguageRig::new("<div>x</div>\n", "");
    // Attached, with the features offered: their first answers came.
    let folds = rig.answer("folding ranges", folding_answer);
    rig.apply_answer(folds);
    rig.ed
        .set_selection(rig.view, flash_core::Selection::point(4))
        .unwrap();
    press(&mut rig.ed, "i");
    send_keys(&mut rig.ed, "v");
    assert_eq!(rig.text(), "<divv>x</div>\n");
    let linked = rig.answer("linked ranges", linked_answer);
    assert_eq!(
        rig.apply_answer(linked),
        flash_core::lsp::ReplyOutcome::Used
    );
    assert_eq!(rig.text(), "<divv>x</divv>\n");
    assert_eq!(rig.ed.cursor_position(rig.view), Some(5));

    // The closing name changes before the next answer is applied.
    send_keys(&mut rig.ed, "w");
    let late = rig.answer("the next linked ranges", linked_answer);
    rig.commit(12, "q");
    assert_eq!(rig.text(), "<divvw>x</diqvv>\n");
    assert_eq!(rig.apply_answer(late), flash_core::lsp::ReplyOutcome::Stale);
    assert_eq!(rig.text(), "<divvw>x</diqvv>\n");
}

/// A Luau plugin's semantic highlights and folding ranges through
/// `core.language`: drawn and folded like a server's, and gone with the
/// plugin.
#[test]
fn a_luau_plugin_provides_highlights_and_folds_through_core_language() {
    use flash_core::theme::{Attributes, Color};
    let mut ed = Editor::new_minimal(60, 12);
    ed.load_config(
        "test",
        Some("[theme]\n\"syntax.variable\" = { fg = \"#00ff00\" }\n"),
    );
    ed.open_document(Document::new(Text::from("ab cd\nef gh\nij\n"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    let _ = wasm.boot(&mut ed);
    let mut luau = LuauHost::new(LuauLimits::default()).unwrap();
    luau.load(
        &mut ed,
        "lang",
        r#"local ed = ...
        ed:command("lang", "", function(ed)
            local doc = ed:service("core.buffer").focused(ed)
            local lang = ed:service("core.language")
            local spans = lang.set_semantic(ed, doc, {
                { 0, 2, "function", { "deprecated" } },
                { 3, 5, "variable", { "async" } },
            })
            local folds = lang.set_folds(ed, doc, { { 0, 11, "[two lines]" } })
            ed:notify(tostring(spans) .. " " .. tostring(folds))
        end)"#,
    )
    .unwrap();
    let _ = ed.run_named("lang", &Context::default());
    assert_eq!(ed.message(), "2 1");
    let ab = cell_style(&ed, "ab");
    assert!(ab.attributes.contains(Attributes::STRIKE), "{ab:?}");
    // `syntax.variable.async` is not in the theme: `syntax.variable`.
    assert_eq!(cell_style(&ed, "cd").fg, Color::Rgb(0, 255, 0));
    press(&mut ed, "z c");
    let all = screen_rows(&ed).join("\n");
    assert!(
        all.contains("[two lines]") && !all.contains("ef gh"),
        "{all}"
    );
    press(&mut ed, "z o");
    assert!(screen_rows(&ed).join("\n").contains("ef gh"));

    let _ = luau.unload(&mut ed, "lang");
    let view = ed.focus().unwrap();
    let doc = ed.view_document(view).unwrap().1;
    assert!(doc.semantic().is_empty());
    assert!(doc.fold_ranges().is_empty());
    assert!(
        !cell_style(&ed, "ab")
            .attributes
            .contains(Attributes::STRIKE)
    );
    press(&mut ed, "z c");
    assert!(
        screen_rows(&ed).join("\n").contains("ef gh"),
        "nothing to fold"
    );
}
