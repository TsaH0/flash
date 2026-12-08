//! The script API (Stage 12c T3, DECISIONS 137, 145, 146): each method
//! through a loaded chunk, on a real `Editor`.

use std::path::Path;

use flash_core::{
    Context, CursorShape, Editor, Event, ModeId, PluginOp, Range, Request, Selection, Text, ViewId,
    parse_sequence,
};

use super::*;

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_selection(view, Selection::single(Range::new(0, 1)))
        .unwrap();
    (ed, view)
}

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

/// Loads `source` as plugin `p` into a fresh host.
fn plugin(ed: &mut Editor, source: &str) -> Host {
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(ed, "p", source).unwrap();
    h
}

/// Runs command `t` and returns the message it left.
fn t(ed: &mut Editor) -> String {
    ed.run_named("t", &Context::default());
    ed.message().to_owned()
}

#[test]
fn bulk_lines_and_spans_match_the_text() {
    let (mut ed, _) = editor("a\nbb\r\nccc");
    let h = plugin(
        &mut ed,
        r#"
        local ed = ...
        ed:command("t", "", function(ed)
            local v = ed:focus()
            ed:notify(table.concat(ed:lines(v, { 0, 2, 4, 7 }), ",")
                .. "|" .. table.concat(ed:line_spans(v, { 0, 1, 2 }), ",")
                .. "|" .. ed:line_count(v) .. "|" .. ed:len(v))
        end)
        "#,
    );
    assert_eq!(t(&mut ed), "0,1,1,2|0,2,2,6,6,9|3|9");
    assert_eq!(h.take_error(), None);
}

#[test]
fn a_bulk_call_over_max_bulk_is_refused() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits {
        memory: 128 << 20,
        ..Limits::default()
    })
    .unwrap();
    h.load(
        &mut ed,
        "p",
        &format!(
            r#"
            local ed = ...
            local function msg(e) return tostring(e):match("^runtime error: ([^\n]*)") end
            ed:command("t", "", function(ed)
                local many = table.create({}, 0)
                local ok, why = pcall(ed.lines, ed, ed:focus(), many)
                ed:notify(tostring(ok) .. " " .. msg(why))
            end)
            "#,
            MAX_BULK + 2
        ),
    )
    .unwrap();
    assert_eq!(
        t(&mut ed),
        format!("false lines: at most {MAX_BULK} entries")
    );
}

#[test]
fn a_fractional_offset_is_refused() {
    let (mut ed, v) = editor("abc");
    let _h = plugin(
        &mut ed,
        r#"
        local ed = ...
            local function msg(e) return tostring(e):match("^runtime error: ([^\n]*)") end
        ed:command("t", "", function(ed)
            local v = ed:focus()
            local a, why_a = pcall(ed.text, ed, v, 0.5, 1)
            local b, why_b = pcall(ed.propose, ed, v, ed:revision(v), { 0.5, 1, "x" })
            ed:notify(tostring(a) .. " " .. msg(why_a) .. "|" .. tostring(b) .. " " .. msg(why_b))
        end)
        "#,
    );
    assert_eq!(
        t(&mut ed),
        "false offsets are whole numbers|false offsets are whole numbers"
    );
    assert_eq!(text(&ed, v), "abc");
}

#[test]
fn set_ranges_with_a_primary() {
    let (mut ed, v) = editor("abcdef");
    let _h = plugin(
        &mut ed,
        r#"
        local ed = ...
        ed:command("t", "", function(ed)
            ed:set_ranges(ed:focus(), { 0, 1, 2, 3 }, 2)
        end)
        "#,
    );
    t(&mut ed);
    let sel = ed.selection(v).unwrap();
    assert_eq!(sel.ranges().len(), 2);
    assert_eq!(sel.primary_index(), 1);
}

#[test]
fn clear_state_forgets_the_key() {
    let (mut ed, _) = editor("abc");
    let _h = plugin(
        &mut ed,
        r#"
        local ed = ...
        ed:command("t", "", function(ed)
            local v = ed:focus()
            ed:state(v, "k", 5)
            local before = ed:state(v, "k")
            ed:clear_state(v, "k")
            ed:notify(before .. " " .. tostring(ed:state(v, "k")))
        end)
        "#,
    );
    assert_eq!(t(&mut ed), "5 nil");
}

#[test]
fn an_override_from_a_script_wraps_the_native_command() {
    let (mut ed, v) = editor("abc");
    let _h = plugin(
        &mut ed,
        r#"
        local ed = ...
        ed:override("delete-selection", "wrapped", function(ed, arg, count)
            ed:run_beneath("delete-selection", arg, count)
            ed:notify("w")
        end)
        "#,
    );
    press(&mut ed, "d");
    assert_eq!(text(&ed, v), "bc");
    assert_eq!(ed.message(), "w");
}

/// Stage 13e: `run_beneath(name)` with no arguments passes the call on as
/// it came, as its caller; with arguments, or for another command, it
/// acts as the plugin (which may not write other files, nor save).
#[test]
fn run_beneath_without_arguments_passes_the_call_on_as_its_caller() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("x"), Some("a.txt".into()));
    ed.open_view(doc).unwrap();
    let _h = plugin(
        &mut ed,
        r#"
        local ed = ...
        ed:override("save", "", function(ed, arg, count)
            if arg == "explicit" then
                ed:run_beneath("save", "b.txt")
            else
                ed:run_beneath("save")
            end
        end)
        ed:override("split", "", function(ed) ed:run_beneath("save") end)
        "#,
    );
    let saves = |ed: &mut Editor| -> Vec<std::path::PathBuf> {
        ed.take_requests()
            .into_iter()
            .filter_map(|r| match r {
                Request::Save { path, .. } => Some(path),
                _ => None,
            })
            .collect()
    };
    saves(&mut ed);
    // The user's `:w b.txt`, passed on: a save-as, as the user.
    ed.run_named(
        "save",
        &Context {
            arg: Some("b.txt"),
            ..Context::default()
        },
    );
    assert_eq!(
        saves(&mut ed),
        [std::path::PathBuf::from("b.txt")],
        "{}",
        ed.message()
    );
    // The user's `:w`: the document's own file.
    ed.run_named("save", &Context::default());
    assert_eq!(saves(&mut ed), [std::path::PathBuf::from("a.txt")]);
    // With arguments of its own, the plugin acts as itself.
    ed.run_named(
        "save",
        &Context {
            arg: Some("explicit"),
            ..Context::default()
        },
    );
    assert!(saves(&mut ed).is_empty());
    assert!(
        ed.message().contains("may not write other files"),
        "{}",
        ed.message()
    );
    // Another command's call is not one to pass on: no `save` grant.
    ed.run_named("split", &Context::default());
    assert!(saves(&mut ed).is_empty());
    assert!(
        ed.message().contains("may not save files"),
        "{}",
        ed.message()
    );
}

/// Review of 13e (security): the pass-through is the override's own
/// plugin's. Another plugin running inside it (a service's provider, which
/// overrides the command lower down) acts as itself: without `save`, its
/// `run_beneath("save")` saves nothing.
#[test]
fn only_the_overrides_own_plugin_passes_its_call_on() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("x"), Some("a.txt".into()));
    ed.open_view(doc).unwrap();
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "d",
        r#"local ed = ...
        ed:override("save", "", function(ed) ed:run_beneath("save") end)
        ed:provide("d", { go = function(ed) ed:run_beneath("save") end })"#,
    )
    .unwrap();
    h.load(
        &mut ed,
        "a",
        r#"local ed = ...
        ed:override("save", "", function(ed) ed:service("d").go(ed) end)"#,
    )
    .unwrap();
    ed.take_requests();
    ed.run_named("save", &Context::default());
    let saves = ed
        .take_requests()
        .into_iter()
        .filter(|r| matches!(r, Request::Save { .. }))
        .count();
    assert_eq!(saves, 0, "{}", ed.message());
    assert!(
        ed.message().contains("may not save files"),
        "{}",
        ed.message()
    );
}

#[test]
fn a_script_mode_with_flags() {
    let (mut ed, v) = editor("abc");
    let _h = plugin(
        &mut ed,
        r#"
        local ed = ...
        ed:mode("ins", { insert = true, cursor = "bar" })
        ed:command("t", "", function(ed)
            local v = ed:focus()
            ed:set_mode(v, "ins")
            ed:notify(ed:mode_of(v))
        end)
        "#,
    );
    assert_eq!(t(&mut ed), "ins");
    assert_eq!(ed.cursor_shape(Some(v)), CursorShape::Bar);
    press(&mut ed, "x");
    assert_eq!(
        text(&ed, v),
        "axbc",
        "an insert mode takes typed text, at the head"
    );
}

#[test]
fn a_script_option_validates_and_reads_per_view() {
    let (mut ed, _) = editor("abc");
    let _h = plugin(
        &mut ed,
        r#"
        local ed = ...
        ed:option({ name = "o", doc = "", kind = "int", min = 1, max = 9, default = 5 })
        ed:command("t", "", function(ed)
            local v = ed:focus()
            local ok = pcall(ed.set, ed, "o", 12)
            ed:set("o", 3, v)
            ed:notify(tostring(ok) .. " " .. ed:get("o", v) .. " " .. ed:get("o"))
        end)
        "#,
    );
    assert_eq!(t(&mut ed), "false 3 5");
}

#[test]
fn option_kinds_round_trip() {
    let (mut ed, _) = editor("abc");
    let _h = plugin(
        &mut ed,
        r#"
        local ed = ...
        ed:option({ name = "b", doc = "", kind = "bool", default = true })
        ed:option({ name = "c", doc = "", kind = "choice", choices = { "x", "y" }, default = "y" })
        ed:option({ name = "s", doc = "", kind = "string", max_len = 3, default = "ab" })
        ed:command("t", "", function(ed)
            ed:set("b", false)
            local bad_choice = pcall(ed.set, ed, "c", "z")
            local long = pcall(ed.set, ed, "s", "abcd")
            ed:notify(tostring(ed:get("b")) .. " " .. ed:get("c") .. " " .. ed:get("s")
                .. " " .. tostring(bad_choice) .. " " .. tostring(long))
        end)
        "#,
    );
    assert_eq!(t(&mut ed), "false y ab false false");
}

#[test]
fn marks_decorate_and_unmark_removes_them() {
    let (mut ed, v) = editor("abcdef");
    let h = plugin(
        &mut ed,
        r#"
        local ed = ...
        ed:command("t", "", function(ed)
            ed:notify("marked " .. ed:mark(ed:focus(), { 0, 1, 2, 4 }, "ui.selection"))
        end)
        ed:command("u", "", function(ed)
            ed:notify("cleared " .. ed:unmark(ed:focus()))
        end)
        "#,
    );
    let fx = ed.run_named("t", &Context::default());
    assert_eq!(ed.message(), "marked 2");
    assert!(fx.markers, "{fx:?}");
    let doc = ed.view_document(v).unwrap().1;
    // The plugin's own namespace: its name and owner (owner review).
    let ns = ed
        .namespace(&format!("p#{}", h.owner("p").unwrap().get()))
        .unwrap();
    assert!(
        doc.markers()
            .iter()
            .all(|m| m.namespace == ns && m.decoration.is_some())
    );
    assert_eq!(doc.markers().len(), 2);
    ed.run_named("u", &Context::default());
    assert_eq!(ed.message(), "cleared 2");
    assert_eq!(ed.view_document(v).unwrap().1.markers().len(), 0);
}

/// ADR-016: a mapped proposal survives an edit elsewhere; a batch to two
/// buffers commits together and undoes together.
#[test]
fn mapped_and_batched_proposals() {
    let (mut ed, v) = editor("abc def");
    let other = ed.open(Text::from("xyz"), None);
    let w = ed.open_view(other).unwrap();
    ed.set_focus(v).unwrap();
    let _h = plugin(
        &mut ed,
        r##"
        local ed = ...
        ed:command("t", "", function(ed)
            local v = ed:focus()
            local r0 = ed:revision(v)
            ed:propose(v, r0, { 0, 0, ">" })
            local _, stale = ed:propose(v, r0, { 4, 7, "DEF" })
            local r2 = ed:propose(v, r0, { 4, 7, "DEF" }, "map")
            local _, conflict = ed:propose(v, r0, { 0, 1, "A" }, "map")
            ed:notify(stale .. " " .. tostring(r2 ~= nil) .. " " .. conflict)
        end)
        ed:command("b", "", function(ed, arg)
            local views = ed:views()
            local items = {}
            for i, v in ipairs(views) do
                items[i] = { v, ed:revision(v), { 0, 0, "#" } }
            end
            ed:notify("group " .. tostring(ed:propose_batch(items)))
        end)
        "##,
    );
    ed.run_named("t", &Context::default());
    assert_eq!(ed.message(), "stale true conflict");
    assert_eq!(
        ed.view_document(v).unwrap().1.text().to_string(),
        ">abc DEF"
    );
    ed.run_named("b", &Context::default());
    assert!(ed.message().starts_with("group "), "{}", ed.message());
    assert_eq!(ed.view_document(w).unwrap().1.text().to_string(), "#xyz");
    ed.run_named("undo", &Context::default());
    assert_eq!(ed.view_document(w).unwrap().1.text().to_string(), "xyz");
    assert_eq!(
        ed.view_document(v).unwrap().1.text().to_string(),
        ">abc DEF"
    );
}

/// ADR-015: a plugin's inlays, folds and blocks, gone when it unloads.
#[test]
fn inlays_folds_and_blocks_belong_to_the_plugin() {
    let (mut ed, v) = editor("a\nb\nc\nd\n");
    let mut h = plugin(
        &mut ed,
        r#"
        local ed = ...
        ed:command("t", "", function(ed)
            local v = ed:focus()
            local n = ed:inlays(v, { { offset = 0, text = "> ", kind = "type" } })
            local f = ed:fold(v, 2, 6, { placeholder = "..." })
            local b = ed:block(v, 0, "below", { "one", { { text = "two", scope = "ui.selection" } } })
            ed:notify(n .. " " .. tostring(ed:toggle_fold(v, 2)) .. " " .. tostring(ed:toggle_fold(v, 2)))
        end)
        ed:command("u", "", function(ed)
            ed:notify("cleared " .. ed:clear_display("blocks"))
        end)
        "#,
    );
    let fx = ed.run_named("t", &Context::default());
    assert_eq!(ed.message(), "1 false true");
    assert!(fx.markers && fx.scroll, "{fx:?}");
    let d = ed.view_document(v).unwrap().1.display();
    assert_eq!(d.inlays().len(), 1);
    assert_eq!(d.folds()[0].placeholder.text, "...");
    assert_eq!(d.lines().hidden(), &[(2, 2)]);
    assert_eq!(d.blocks()[0].lines.len(), 2);
    ed.run_named("u", &Context::default());
    assert_eq!(ed.message(), "cleared 1");
    h.unload(&mut ed, "p");
    assert!(ed.view_document(v).unwrap().1.display().is_empty());
}

#[test]
fn hooks_get_one_table_per_event() {
    let (mut ed, _) = editor("abc");
    let _h = plugin(
        &mut ed,
        r#"
        local ed = ...
        local log = {}
        ed:on("document,selection,mode", function(ed, events)
            for _, e in ipairs(events) do
                if e.kind == "document" then
                    table.insert(log, "document " .. type(e.revision))
                elseif e.kind == "mode" then
                    table.insert(log, "mode " .. e.mode)
                else
                    table.insert(log, e.kind .. " " .. tostring(e.view == ed:focus()))
                end
            end
        end)
        ed:command("t", "", function(ed) ed:notify(table.concat(log, ",")) end)
        "#,
    );
    press(&mut ed, "i x");
    let log = t(&mut ed);
    assert!(log.contains("mode insert"), "{log}");
    assert!(log.contains("document number"), "{log}");
    assert!(log.contains("selection true"), "{log}");
}

#[test]
fn load_plugin_is_the_init_scripts_alone() {
    let (mut ed, _) = editor("abc");
    let _h = plugin(
        &mut ed,
        r#"
        local ed = ...
            local function msg(e) return tostring(e):match("^runtime error: ([^\n]*)") end
        ed:command("t", "", function(ed)
            local ok, why = pcall(ed.load_plugin, ed, "x.luau")
            ed:notify(tostring(ok) .. " " .. msg(why))
        end)
        "#,
    );
    assert_eq!(
        t(&mut ed),
        "false load_plugin: only the init script loads plugins"
    );
    let mut h = Host::new(Limits::default()).unwrap();
    h.load_init(
        &mut ed,
        Path::new("/cfg/init.luau"),
        r#"local ed = ... ed:load_plugin("lines.luau")"#,
    )
    .unwrap();
    let init = h.owner(INIT).unwrap();
    assert_eq!(
        ed.take_requests(),
        vec![Request::Plugin {
            by: init,
            op: PluginOp::Load {
                path: "lines.luau".into()
            }
        }]
    );
}

#[test]
fn unload_from_a_script_queues_its_own_unload() {
    let (mut ed, _) = editor("abc");
    let h = plugin(
        &mut ed,
        r#"
        local ed = ...
        ed:command("bye", "", function(ed) ed:unload() end)
        "#,
    );
    let p = h.owner("p").unwrap();
    ed.run_named("bye", &Context::default());
    assert_eq!(ed.commands().id("bye"), None, "gone at once");
    assert_eq!(
        ed.take_requests(),
        vec![Request::Plugin {
            by: p,
            op: PluginOp::Unload { name: "p".into() }
        }]
    );
}

#[test]
fn a_mode_change_from_a_script_is_reported() {
    let (mut ed, v) = editor("abc");
    let _h = plugin(
        &mut ed,
        r#"
        local ed = ...
        ed:command("t", "", function(ed) ed:set_mode(ed:focus(), "insert") end)
        "#,
    );
    let fx = ed.run_named("t", &Context::default());
    assert!(fx.mode);
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::INSERT);
}

#[test]
fn indent_is_the_editors_level() {
    // DECISIONS 165: what the editor indents with, for formatters.
    for (src, want) in [
        ("x\n", "4 false"),
        ("a {\n  b\n}\n", "2 false"),
        ("a {\n\tb\n}\n", "4 true"),
    ] {
        let (mut ed, _) = editor(src);
        let h = plugin(
            &mut ed,
            r#"
            local ed = ...
            ed:command("t", "", function(ed)
                local width, tabs = ed:indent(ed:focus())
                ed:notify(width .. " " .. tostring(tabs))
            end)
            "#,
        );
        assert_eq!(t(&mut ed), want, "{src:?}");
        assert_eq!(h.take_error(), None);
    }
}

// ---- Terminal panes and tabs (DECISIONS 174): ed:show, view-focus ----

#[test]
fn show_puts_the_plugins_buffer_in_a_tile_or_a_split() {
    let (mut ed, file) = editor("abc");
    let _h = plugin(
        &mut ed,
        r#"local ed = ...
        ed:command("t", "", function(ed)
            local b = ed:buffer({ name = "mine", text = "m", listed = true })
            local here = ed:show(b)
            local right = ed:show(b, { target = "vsplit" })
            local below = ed:show(b, { target = "split" })
            local auto = ed:show(b, { target = "auto" })
            local ok, e = pcall(ed.show, ed, b, { target = "nowhere" })
            ed:notify(tostring(here ~= right and right ~= below and below ~= auto)
                .. " " .. tostring(ed:focus() == auto) .. " " .. tostring(e))
        end)
        ed:command("u", "", function(ed)
            local ok, e = pcall(ed.show, ed, ed:buffer_of(ed:views()[1]))
            ed:notify(tostring(e))
        end)"#,
    );
    let msg = t(&mut ed);
    assert!(
        msg.starts_with("true true ") && msg.contains("target \"nowhere\""),
        "{msg}"
    );
    assert_eq!(ed.tiles().len(), 4, "here + three splits");
    assert!(
        ed.tiles().iter().all(|&(v, _)| v != file),
        "here replaced the file's tile"
    );
    // Not its buffer: the user's file.
    ed.set_focus(file).unwrap();
    ed.run_named("u", &Context::default());
    assert!(
        ed.message().contains("not a buffer of this plugin"),
        "{}",
        ed.message()
    );
}

#[test]
fn view_focus_hooks_hear_each_focus_change() {
    let (mut ed, file) = editor("abc");
    let _h = plugin(
        &mut ed,
        r#"local ed = ...
        N = 0
        ed:on("view-focus", function(ed, events)
            for _, e in ipairs(events) do
                if e.kind == "view-focused" and e.view == ed:focus() then
                    N = N + 1
                end
            end
        end)
        ed:command("t", "", function(ed)
            ed:show(ed:buffer({ name = "mine", text = "m" }), { target = "vsplit" })
        end)
        ed:command("n", "", function(ed) ed:notify(tostring(N)) end)"#,
    );
    ed.run_named("t", &Context::default());
    ed.set_focus(file).unwrap();
    ed.flush_events();
    ed.run_named("n", &Context::default());
    assert_eq!(ed.message(), "2");
}

/// ADR-018: a plugin's multibuffer, its edits reaching the source, and
/// gone with the plugin.
#[test]
fn a_plugins_multibuffer_edits_its_source() {
    let (mut ed, v) = editor("a\nb\nc\nd\n");
    let src = ed.view(v).unwrap().doc();
    let mut h = plugin(
        &mut ed,
        r#"
        local ed = ...
        ed:command("m", "", function(ed)
            local v = ed:focus()
            local mb = ed:multibuffer("[mine]")
            ed:excerpt(mb, v, 1, 1)
            ed:excerpt(mb, v, 3, 3)
            local w = ed:show_multibuffer(mb)
            ed:notify(ed:text(w, 0, 4))
        end)
        "#,
    );
    ed.run_named("m", &Context::default());
    assert_eq!(ed.message(), "b\nd\n");
    let w = ed.focus().unwrap();
    let m = ed.view(w).unwrap().doc();
    assert_ne!(m, src);
    let edit = flash_core::ChangeSet::from_edits(4, [(2..3, "D")]).unwrap();
    ed.commit(w, flash_core::Transaction::new(edit, None))
        .unwrap();
    ed.flush_events();
    assert_eq!(ed.document(src).unwrap().text().to_string(), "a\nb\nc\nD\n");
    h.unload(&mut ed, "p");
    assert!(ed.document(m).is_none());
}
