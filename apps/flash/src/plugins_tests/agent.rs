//! The agent harness, with a fake Claude Code.

use super::*;

#[test]
fn asking_about_a_selection_sends_exactly_its_text_and_lines() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let b = t.join("b.txt");
    fs::write(&b, "l1\nl2\nl3\n").unwrap();
    ed.opened(b.clone(), flash_core::file::load(&b));
    let v = ed.focus().unwrap();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.set_focus(v).unwrap();
    // Line 2 selected whole: [3, 6) is "l2\n" (ranges are half-open).
    ed.set_selection(
        v,
        flash_core::Selection::single(flash_core::Range::new(3, 6)),
    )
    .unwrap();
    ed.run_named("agent-ask-selection", &Context::default());
    pump(&mut ed, &mut plugins);
    keys(&mut ed, &mut plugins, "w h y ret");
    until(&mut ed, &mut plugins, &rx, |_| {
        fs::read_to_string(t.join("stdin.txt")).is_ok_and(|s| s.contains("why"))
    });
    let stdin = fs::read_to_string(t.join("stdin.txt")).unwrap();
    // The fake keeps each line as sent (`printf '%s'`, which no shell's
    // `echo` does for `\n`), so line breaks are JSON's `\n`.
    let want = format!("In `{}`, lines 2-2:\n```\nl2\n```\nwhy", b.display());
    assert!(stdin.contains(&want.replace('\n', "\\n")), "{stdin}");
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("3 turns")
    });
    // A selection ending in a multibyte character: "café" on line 3.
    ed.set_focus(v).unwrap();
    ed.set_selection(v, flash_core::Selection::point(6))
        .unwrap();
    keys(&mut ed, &mut plugins, "i c a f é esc");
    let text = focused_text(&ed);
    let at = text.find("café").unwrap();
    ed.set_selection(
        v,
        flash_core::Selection::single(flash_core::Range::new(at, at + "café".len())),
    )
    .unwrap();
    ed.run_named("agent-ask-selection", &Context::default());
    pump(&mut ed, &mut plugins);
    keys(&mut ed, &mut plugins, "w h a t ret");
    until(&mut ed, &mut plugins, &rx, |_| {
        fs::read_to_string(t.join("stdin.txt")).is_ok_and(|s| s.contains("what"))
    });
    let stdin = fs::read_to_string(t.join("stdin.txt")).unwrap();
    let want = format!("In `{}`, lines 3-3:\n```\ncafé\n```\nwhat", b.display());
    assert!(
        stdin.contains(&want.replace('\n', "\\n")),
        "{stdin}\n{}",
        ed.message()
    );
}

#[test]
fn what_the_agent_wrote_while_its_dock_was_closed_is_styled_when_it_opens() {
    let (_d, _t, fake, mut ed, mut plugins, rx) = agent_session();
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("fix it"),
            ..Context::default()
        },
    );
    // Closed before any output; the turn goes on to its end (the reload).
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.panels().count(), 0);
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.document(doc).unwrap().text() == "two\n"
    });
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    let styled = styled(&ed);
    for want in [
        ("  ▸ Edit a.txt\n", "ui.virtual-text"),
        ("    ✗ exit 1\n", "ui.sign.error"),
        ("  — 3 turns · $0.0123\n\n", "ui.panel.footer"),
    ] {
        assert!(
            styled.contains(&(want.0.to_owned(), want.1.to_owned())),
            "{want:?} in {styled:?}"
        );
    }
}

#[test]
fn the_agent_streams_a_turn_notes_its_edits_and_reloads_the_file() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    // Its dock opens (loading it), then the program is pointed at the fake.
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("fix it"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.panels()
            .next()
            .is_some_and(|_| pane(ed, 1).contains("turns"))
    });
    let log = pane(&ed, 1);
    assert!(log.contains("▶ You") && log.contains("fix it\n"), "{log}");
    assert_eq!(
        log.matches("I will edit it.").count(),
        1,
        "streamed once: {log}"
    );
    assert!(log.contains("  ▸ Edit a.txt\n"), "{log}");
    assert!(log.contains("  ▸ Bash false\n    ✗ exit 1\n"), "{log}");
    assert!(log.contains("Done.\n  — 3 turns · $0.0123\n"), "{log}");
    // The prompt as Claude Code reads it.
    let stdin = fs::read_to_string(t.join("stdin.txt")).unwrap();
    assert_eq!(
        stdin.lines().next().map(|l| format!("{l}\n")).unwrap(),
        "{\"message\":{\"content\":\"fix it\",\"role\":\"user\"},\"type\":\"user\"}\n"
    );
    let args = fs::read_to_string(t.join("args.txt")).unwrap();
    assert!(
        args.starts_with("-p --input-format stream-json --output-format stream-json --verbose")
            && args.contains("--permission-mode acceptEdits"),
        "{args}"
    );
    // The open buffer took the file's new text.
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.document(doc).unwrap().text() == "two\n"
    });
    // Stopped mid-turn, the next prompt starts it again on the session.
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("slow"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).matches("Done.").count() == 2
    });
    ed.run_named("agent-stop", &Context::default());
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("— stopped")
    });
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("again"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).matches("turns").count() == 2
    });
    assert!(
        !pane(&ed, 1).contains("the agent stopped"),
        "{}",
        pane(&ed, 1)
    );
    let args = fs::read_to_string(t.join("args.txt")).unwrap();
    assert!(
        args.lines().nth(1).unwrap().ends_with("--resume s-1"),
        "{args}"
    );
}

#[test]
fn the_agent_without_its_grant_says_what_to_allow() {
    let (_d, _t, fake, mut ed, mut plugins, rx) = agent_session();
    ed.load_config(
        "config.toml",
        Some("[plugins]\nenabled = [\"agent\"]\n[plugins.agent]\nallow = []\n"),
    );
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("hi"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("  ! ")
    });
    let log = pane(&ed, 1);
    assert!(
        log.contains("may not run") && log.contains("[plugins.agent] allow"),
        "{log}"
    );
}

/// The agent's protocol module: line splitting, and Claude Code's and pi's
/// events normalized.
#[test]
fn the_agent_protocols_decode_to_one_event_shape() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("m");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"m\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("protocol.luau"),
        include_str!("../../../../plugins/agent/protocol.luau"),
    )
    .unwrap();
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ...
        local proto = require("./protocol")
        local function show(events)
            local out = {}
            for _, e in ipairs(events) do
                local bits = { e.kind }
                for _, k in ipairs({ "text", "name", "path", "id", "cost", "turns", "error", "session" }) do
                    if e[k] ~= nil then
                        bits[#bits + 1] = k .. "=" .. tostring(e[k])
                    end
                end
                out[#out + 1] = table.concat(bits, ",")
            end
            return table.concat(out, ";")
        end
        ed:command("go", "", function(ed)
            local r = {}
            -- Lines split across chunks, CRLF, blank lines.
            local split = proto.lines()
            local a = split('{"a":1}\n{"b"')
            local b = split(':2}\r\n\n')
            r[#r + 1] = #a .. #b .. a[1] .. b[1]
            -- pi: deltas, an edit's path, its result, the cost, the end.
            local pi = proto.pi.decoder()
            local ev = {}
            for _, line in ipairs({
                '{"type":"response","command":"prompt","success":true,"data":{"disposition":"started"}}',
                '{"type":"message_update","usage":{"cost":{"total":0.002}},"assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"Hi"}}',
                '{"type":"message_end","message":{"role":"assistant"}}',
                '{"type":"tool_execution_start","toolCallId":"c1","toolName":"edit","args":{"path":"src/a.rs","oldText":"x"}}',
                '{"type":"tool_execution_end","toolCallId":"c1","toolName":"edit","result":{"content":[{"type":"text","text":"bad"}]},"isError":true}',
                '{"type":"agent_end","messages":[]}',
                '{"type":"agent_settled","aborted":false}',
                '{"type":"response","command":"set_model","success":false,"error":"no such model"}',
                'not json',
            }) do
                for _, e in ipairs(pi(line)) do
                    ev[#ev + 1] = e
                end
            end
            r[#r + 1] = show(ev)
            -- Claude: a tool result given as blocks; an error result.
            local c = proto.claude.decoder()
            ev = {}
            for _, line in ipairs({
                '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t9","content":[{"type":"text","text":"a"},{"type":"text","text":"b"}],"is_error":false}]}}',
                '{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t8","name":"Write","input":{"file_path":"/x/y.md","content":"z"}}]}}',
                '{"type":"result","subtype":"error_max_turns","is_error":true,"num_turns":9}',
            }) do
                for _, e in ipairs(c(line)) do
                    ev[#ev + 1] = e
                end
            end
            r[#r + 1] = show(ev)
            r[#r + 1] = proto.summary({ name = "Bash", input = { command = "ls  -la\n/tmp" } })
            r[#r + 1] = table.concat(proto.claude.command({ program = "c", model = "m", allowed_tools = { "Read" } }), " ")
            r[#r + 1] = table.concat(proto.pi.command({}), " ")
            ed:notify(table.concat(r, "|"))
        end)"#,
    )
    .unwrap();
    let (mut ed, mut plugins) = started(None);
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    ed.run_named("go", &Context::default());
    assert_eq!(
        ed.message(),
        [
            "11{\"a\":1}{\"b\":2}",
            "text,text=Hi;tool,name=edit,path=src/a.rs,id=c1;tool_result,text=bad,id=c1,error=true;\
             done,cost=0.002;error,text=no such model",
            "tool_result,text=a\nb,id=t9,error=false;tool,name=Write,path=/x/y.md,id=t8;\
             done,turns=9,error=error_max_turns",
            "Bash ls -la /tmp",
            "c -p --input-format stream-json --output-format stream-json --verbose \
             --include-partial-messages --model m --allowedTools Read",
            "pi --mode rpc --no-session",
        ]
        .join("|")
    );
}

/// Another plugin is an agent backend: it provides `agent.backend.echo`
/// and emits `echo:agent-event`s, and the agent's dock shows its turn.
#[test]
fn a_plugin_can_be_the_agents_backend() {
    let (_d, t, _fake, mut ed, mut plugins, rx) = agent_session();
    let echo = t.join("echo.luau");
    fs::write(
        &echo,
        r#"local ed = ...
        ed:provide("agent.backend.echo", {
            start = function(ed, opts) STARTED = true end,
            send = function(ed, text)
                ed:emit("agent-event", { kind = "text", text = "echo: " .. text })
                ed:emit("agent-event", { kind = "tool", name = "Write", path = "/tmp/x", input = {} })
                ed:emit("agent-event", { kind = "done", turns = 1 })
            end,
            stop = function(ed) end,
        })"#,
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: echo });
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "echo")
        .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("hello"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("— 1 turn")
    });
    let log = pane(&ed, 1);
    assert!(
        log.contains("◆ echo\necho: hello\n  ▸ Write /tmp/x\n  — 1 turn\n"),
        "{log}"
    );
}

/// A session belongs to its backend: Claude Code does not resume another
/// backend's.
#[test]
fn claude_code_resumes_only_its_own_session() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let other = t.join("other.luau");
    fs::write(
        &other,
        r#"local ed = ...
        ed:provide("agent.backend.other", {
            start = function(ed, opts) end,
            send = function(ed, text)
                ed:emit("agent-event", { kind = "init", session = "not-claudes" })
                ed:emit("agent-event", { kind = "done", turns = 1 })
            end,
            stop = function(ed) end,
        })"#,
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: other });
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    let ask = |ed: &mut Editor, text: &str| {
        ed.run_named(
            "agent-ask",
            &Context {
                arg: Some(text),
                ..Context::default()
            },
        );
    };
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "other")
        .unwrap();
    ask(&mut ed, "hi");
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("— 1 turn")
    });
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "claude")
        .unwrap();
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ask(&mut ed, "hello");
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("3 turns")
    });
    let args = fs::read_to_string(t.join("args.txt")).unwrap();
    assert!(!args.contains("--resume"), "{args}");
    // A turn on the other backend, then Claude Code again: its own
    // session (s-1) is resumed.
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "other")
        .unwrap();
    ask(&mut ed, "aside");
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).matches("— 1 turn").count() == 2
    });
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "claude")
        .unwrap();
    ask(&mut ed, "back");
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).matches("3 turns").count() == 2
    });
    let args = fs::read_to_string(t.join("args.txt")).unwrap();
    assert!(
        args.lines()
            .nth(1)
            .is_some_and(|l| l.ends_with("--resume s-1")),
        "{args}"
    );
}

/// A turn that fails and exits, with a prompt queued: the queued prompt
/// starts a new process, and the old one's exit, in the same batch, is
/// not taken for the new one's.
#[test]
fn an_exit_after_the_next_prompt_started_a_process_is_ignored() {
    queued_prompt_after_a_failed_turn("");
}

/// The same, but the process ends after the queued prompt was written to
/// it (it was still running): the prompt it never read goes to a new one.
#[test]
fn a_prompt_written_to_a_process_that_then_exits_is_sent_again() {
    queued_prompt_after_a_failed_turn("sleep 0.3; ");
}

fn queued_prompt_after_a_failed_turn(delay: &str) {
    let (_d, t, _fake, mut ed, mut plugins, rx) = agent_session();
    let fake = t.join("fake-claude");
    fs::write(
        &fake,
        format!(
            r#"#!/bin/sh
echo "$@" >> "{dir}/args.txt"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{dir}/stdin.txt"
  case "$line" in
    *first*) echo '{{"type":"result","subtype":"error_during_execution","is_error":true,"result":"boom"}}'; {delay}exit 1 ;;
  esac
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"ok","num_turns":1}}'
done
"#,
            dir = t.display()
        ),
    )
    .unwrap();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    for text in ["first", "second"] {
        ed.run_named(
            "agent-ask",
            &Context {
                arg: Some(text),
                ..Context::default()
            },
        );
    }
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("— 1 turn")
    });
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("third"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).matches("— 1 turn").count() == 2
    });
    let starts = fs::read_to_string(t.join("args.txt"))
        .unwrap()
        .lines()
        .count();
    assert_eq!(
        starts,
        2,
        "the third prompt went to the second process: {}",
        pane(&ed, 1)
    );
    assert!(
        !pane(&ed, 1).contains("the agent stopped (code 1)\n  — 1 turn"),
        "{}",
        pane(&ed, 1)
    );
}

/// A backend that ends a stopped turn itself (pi, a plugin): the next
/// prompt waits for that turn's `done`, so it is not taken for its own.
#[test]
fn a_stopped_backend_turn_ends_before_the_next_prompt_goes() {
    let (_d, t, _fake, mut ed, mut plugins, rx) = agent_session();
    let slow = t.join("slow.luau");
    fs::write(
        &slow,
        r#"local ed = ...
        local sent = {}
        local waits = true
        ed:provide("agent.backend.slow", {
            start = function(ed, opts) end,
            send = function(ed, text) sent[#sent + 1] = text end,
            -- true: it ends the turn itself, with a done.
            stop = function(ed) return waits end,
        })
        ed:command("slow-nowait", "", function(ed) waits = false end)
        ed:command("slow-sent", "", function(ed) ed:notify(table.concat(sent, ",")) end)
        ed:command("slow-finish", "", function(ed)
            ed:emit("agent-event", { kind = "done", error = "aborted" })
        end)"#,
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: slow });
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "slow")
        .unwrap();
    let ask = |ed: &mut Editor, plugins: &mut Plugins, text: &str| {
        ed.run_named(
            "agent-ask",
            &Context {
                arg: Some(text),
                ..Context::default()
            },
        );
        pump(ed, plugins);
    };
    let sent = |ed: &mut Editor, plugins: &mut Plugins| {
        ed.run_named("slow-sent", &Context::default());
        pump(ed, plugins);
        ed.message().to_owned()
    };
    ask(&mut ed, &mut plugins, "a");
    ed.run_named("agent-stop", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(pane(&ed, 1).contains("— stopping"), "{}", pane(&ed, 1));
    ask(&mut ed, &mut plugins, "b");
    assert_eq!(sent(&mut ed, &mut plugins), "a", "b waits for a's end");
    ed.run_named("slow-finish", &Context::default());
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("error: aborted")
    });
    pump(&mut ed, &mut plugins);
    assert_eq!(sent(&mut ed, &mut plugins), "a,b");
    // A stop with no answer: the first stop's timer (due at 10 s) does not
    // end the second's wait (due at 15 s); the wait's end sends what was
    // asked meanwhile.
    let t0 = ed.now();
    ed.tick_at(t0.saturating_add(Duration::from_secs(5)));
    pump(&mut ed, &mut plugins);
    ed.run_named("agent-stop", &Context::default());
    pump(&mut ed, &mut plugins);
    ask(&mut ed, &mut plugins, "c");
    ed.tick_at(t0.saturating_add(Duration::from_millis(10_100)));
    pump(&mut ed, &mut plugins);
    assert!(!pane(&ed, 1).contains("no answer"), "{}", pane(&ed, 1));
    assert_eq!(sent(&mut ed, &mut plugins), "a,b");
    ed.tick_at(t0.saturating_add(Duration::from_millis(15_100)));
    pump(&mut ed, &mut plugins);
    assert!(
        pane(&ed, 1).contains("— stopped (no answer)"),
        "{}",
        pane(&ed, 1)
    );
    assert_eq!(sent(&mut ed, &mut plugins), "a,b,c");
    // The stopped turn's done, late: dropped, not taken for c's end.
    ed.run_named("slow-finish", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        pane(&ed, 1).matches("error: aborted").count(),
        1,
        "{}",
        pane(&ed, 1)
    );
    ask(&mut ed, &mut plugins, "c2");
    assert_eq!(sent(&mut ed, &mut plugins), "a,b,c", "c2 waits for c's end");
    // A backend whose stop returns nothing: the turn ends at once.
    ed.run_named("slow-nowait", &Context::default());
    ed.run_named("agent-stop", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(pane(&ed, 1).ends_with("— stopped\n\n"), "{}", pane(&ed, 1));
    ask(&mut ed, &mut plugins, "d");
    assert_eq!(sent(&mut ed, &mut plugins), "a,b,c,d");
}

#[test]
fn agent_files_lists_the_agents_edit_signs_it_and_reverts_it() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let config = format!(
        "[plugins]\nenabled = [\"agent\"]\n[plugins.agent]\nallow = [\"run:{}\", \"fs.read:{t}\"]\n\
         [plugins.agent-files]\nallow = [\"fs.read:{t}\", \"fs.write:{t}\", \"open:{t}\"]\n",
        fake.display(),
        t = t.display()
    );
    ed.load_config("config.toml", Some(&config));
    assert_eq!(ed.config_errors(), []);
    let file = t.join("a.txt");
    let view = ed.focus().unwrap();
    let doc = ed.view(view).unwrap().doc();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("fix it"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.document(doc).unwrap().text() == "two\n"
    });
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("turns")
    });
    // Its signs come a moment after the turn's end.
    let later = ed.now().saturating_add(Duration::from_millis(600));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    let d = ed.document(doc).unwrap();
    let signs: Vec<char> = d
        .markers()
        .iter()
        .filter_map(|m| Some(d.markers().decor(m.id)?.sign?.ch))
        .collect();
    assert_eq!(signs, ['▎'], "the changed line");
    // The panel: the file, its counts, its diff against the buffer's text.
    ed.set_focus(view).unwrap();
    keys(&mut ed, &mut plugins, "q space A");
    let list = ed
        .panels()
        .find(|p| p.panes.len() == 2)
        .map(|p| {
            let v = p.panes[0].0;
            ed.document(ed.view(v).unwrap().doc())
                .unwrap()
                .text()
                .to_string()
        })
        .unwrap_or_default();
    assert_eq!(list, "  1  a.txt  +1 -1", "{}", ed.message());
    let diff_text = ed
        .panels()
        .find(|p| p.panes.len() == 2)
        .map(|p| {
            let v = p.panes[1].0;
            ed.document(ed.view(v).unwrap().doc())
                .unwrap()
                .text()
                .to_string()
        })
        .unwrap();
    assert!(
        diff_text.ends_with("@@ -1,1 +1,1 @@\n-one\n+two"),
        "{diff_text}"
    );
    // Revert, after asking: the file and its buffer go back.
    keys(&mut ed, &mut plugins, "r y");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "one\n",
        "{}",
        ed.message()
    );
    assert_eq!(ed.document(doc).unwrap().text(), "one\n");
    // No longer the agent's: its sign is gone, and stays gone.
    let later = ed.now().saturating_add(Duration::from_millis(600));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    let d = ed.document(doc).unwrap();
    assert_eq!(d.markers().iter().count(), 0, "signs left after a revert");
}

#[test]
fn agent_files_revert_keeps_the_files_bom() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let config = format!(
        "[plugins]\nenabled = [\"agent\"]\n[plugins.agent]\nallow = [\"run:{}\", \"fs.read:{t}\"]\n\
         [plugins.agent-files]\nallow = [\"fs.read:{t}\", \"fs.write:{t}\", \"open:{t}\"]\n",
        fake.display(),
        t = t.display()
    );
    ed.load_config("config.toml", Some(&config));
    let file = t.join("a.txt");
    // The file has a BOM, and the agent's edit keeps it.
    fs::write(&file, "\u{feff}one\n").unwrap();
    let script = fs::read_to_string(&fake).unwrap();
    fs::write(
        &fake,
        script.replace("printf 'two\\n'", "printf '\\357\\273\\277two\\n'"),
    )
    .unwrap();
    let view = ed.focus().unwrap();
    let doc = ed.view(view).unwrap().doc();
    ed.run_named("reload-force", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.document(doc).unwrap().text(), "one\n");
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("fix it"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.document(doc).unwrap().text() == "two\n"
    });
    let later = ed.now().saturating_add(Duration::from_millis(600));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    ed.set_focus(view).unwrap();
    keys(&mut ed, &mut plugins, "q space A");
    keys(&mut ed, &mut plugins, "r y");
    assert_eq!(
        fs::read(&file).unwrap(),
        "\u{feff}one\n".as_bytes(),
        "{}",
        ed.message()
    );
}

#[test]
fn agent_files_reads_edits_other_agents_logged() {
    let (_d, t, _fake, mut ed, mut plugins, _rx) = agent_session();
    fs::write(t.join("b.txt"), "x\n").unwrap();
    let log = t.join("flash/plugins/agent-files");
    fs::create_dir_all(&log).unwrap();
    fs::write(
        log.join("edits.jsonl"),
        format!(
            "{{\"path\":\"{}\",\"tool\":\"Write\"}}\n{{\"path\":\"b.txt\",\"tool\":\"Edit\"}}\n{{\"path\":\"partial",
            t.join("a.txt").display()
        ),
    )
    .unwrap();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.agent-files]\nallow = [\"fs.read:{}\"]\n",
            t.display()
        )),
    );
    keys(&mut ed, &mut plugins, "space A");
    let later = ed.now().saturating_add(Duration::from_millis(1100));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    // Newest first; a.txt's buffer is its content before (unchanged here),
    // b.txt's is unknown (not open, no git): no counts. The partial line
    // waits.
    assert_eq!(
        pane(&ed, 1),
        "  1  b.txt\n  1  a.txt  +0 -0",
        "{}",
        ed.message()
    );
}

/// A process that dies mid-turn (no result): what was asked meanwhile
/// goes on, to a new process.
#[test]
fn a_prompt_queued_when_the_process_dies_goes_to_the_next() {
    let (_d, t, _fake, mut ed, mut plugins, rx) = agent_session();
    // The granted program's path, made to die.
    let fake = t.join("fake-claude");
    fs::write(
        &fake,
        format!(
            r#"#!/bin/sh
echo "$@" >> "{dir}/args.txt"
while IFS= read -r line; do
  case "$line" in
    *first*) echo '{{"type":"system","subtype":"init","session_id":"s-9"}}'; sleep 0.3; exit 3 ;;
  esac
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"ok","num_turns":1}}'
done
"#,
            dir = t.display()
        ),
    )
    .unwrap();
    script(&fake, &fs::read_to_string(&fake).unwrap());
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    for text in ["first", "second"] {
        ed.run_named(
            "agent-ask",
            &Context {
                arg: Some(text),
                ..Context::default()
            },
        );
        pump(&mut ed, &mut plugins);
    }
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("— 1 turn")
    });
    let p = pane(&ed, 1);
    assert!(p.contains("the agent stopped (code 3)"), "{p}");
    assert_eq!(
        fs::read_to_string(t.join("args.txt"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}

/// A protocol helper's name (`summary`, `lines`) is no backend: asking
/// says there is none, not a Luau error.
#[test]
fn a_protocol_helpers_name_is_no_backend() {
    let (_d, _t, _fake, mut ed, mut plugins, _rx) = agent_session();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "summary")
        .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("hi"),
            ..Context::default()
        },
    );
    pump(&mut ed, &mut plugins);
    assert!(
        pane(&ed, 1).contains("! no agent backend summary"),
        "{} / {}",
        pane(&ed, 1),
        ed.message()
    );
}
