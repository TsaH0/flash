//! Formatting, and the formatter each language gets.

use super::*;

/// The bundled plugins started in a temporary directory showing
/// `<dir>/<file>` (holding `text`), with the languages known and
/// `config` applied; `stubs` are formatter programs, by name.
fn format_session(
    file: &str,
    text: &str,
    config: Option<&str>,
    stubs: &[(&str, &str)],
) -> (tempfile::TempDir, PathBuf, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    // Not on disk yet: the first save makes it (a file there already
    // would be a conflict for a buffer not loaded from it).
    let path = t.join(file);
    let mut ed = Editor::new(100, 30);
    for info in flash_syntax::languages() {
        ed.register_language(info, Owner::BUILTIN).unwrap();
    }
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", config);
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from(text), Some(path.clone()));
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    fs::create_dir(t.join("bin")).unwrap();
    for (name, body) in stubs {
        let p = stub(&t.join("bin"), name, body);
        plugins.which.insert((*name).into(), Some(p));
    }
    plugins.load_init(&mut ed, None);
    plugins.serve_startup(&mut ed);
    (dir, path, ed, plugins)
}

const UPPER: &str = "tr a-z A-Z";

#[test]
fn language_of_a_view() {
    let (_d, path, mut ed, mut plugins) = format_session("a.rs", "fn a() {}\n", None, &[]);
    let p = path.with_file_name("p.luau");
    fs::write(
        &p,
        r#"local ed = ...
        ed:command("lang", "", function(ed) ed:notify(tostring(ed:language(ed:focus()))) end)"#,
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: p });
    ed.run_named("lang", &Context::default());
    assert_eq!(ed.message(), "rust");
}

#[test]
fn format_replaces_text_as_one_undo_step() {
    let (_d, _p, mut ed, mut plugins) = format_session(
        "a.rs",
        "fn a() {}\nfn b() {}\n",
        None,
        &[("rustfmt", UPPER)],
    );
    keys(&mut ed, &mut plugins, "j l l");
    let v = ed.focus().unwrap();
    let before = *ed.selection(v).unwrap().primary();
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "FN A() {}\nFN B() {}\n",
        "{}",
        ed.message()
    );
    // The cursor kept its line and column.
    assert_eq!(*ed.selection(v).unwrap().primary(), before);
    ed.run_named("undo", &Context::default());
    assert_eq!(buffer_text(&ed), "fn a() {}\nfn b() {}\n");
}

/// A clang-format stub: logs each call's arguments to `bin/args` and, for
/// `--dump-config`, prints whether formatting is off: always with a
/// project file that turns it off (`project = "off"`), never with one
/// that formats (`"on"`), and only with the `none` fallback without one
/// (`""`). Else it echoes its input.
fn clang_stub(project: &str) -> String {
    format!(
        r#"echo "$@" >> "$(dirname "$0")/args"
case "$*" in
  *--dump-config*)
    case "{project}:$*" in
      off:*|:*fallback-style=none*) echo "DisableFormat:   true" ;;
      *) echo "DisableFormat:   false" ;;
    esac ;;
  *) cat ;;
esac"#
    )
}

#[test]
fn clang_format_is_told_the_editors_indent() {
    // With no .clang-format, the style is the indent the editor types in
    // this buffer (detected: two spaces here; tab-width 4 for a file with
    // no indent yet), in --style (clang-format 23 refuses a style that is
    // not a name in --fallback-style).
    for (text, width) in [("int main() {\n  return 0;\n}\n", 2), ("int x;\n", 4)] {
        let (_d, path, mut ed, mut plugins) =
            format_session("a.cpp", text, None, &[("clang-format", &clang_stub(""))]);
        ed.run_named("format", &Context::default());
        pump(&mut ed, &mut plugins);
        let args = fs::read_to_string(path.with_file_name("bin").join("args")).unwrap();
        let last = args.lines().last().unwrap();
        assert_eq!(
            last,
            format!(
                "--assume-filename={} --style={{BasedOnStyle: LLVM, IndentWidth: {width}, TabWidth: {width}, UseTab: Never}}",
                path.display()
            ),
            "{args}"
        );
        assert_eq!(buffer_text(&ed), text, "{}", ed.message());
    }
}

#[test]
fn a_projects_clang_format_file_wins() {
    // A file that formats, or one that turns formatting off: --style=file.
    for project in ["on", "off"] {
        let (_d, path, mut ed, mut plugins) = format_session(
            "a.cpp",
            "int x;\n",
            None,
            &[("clang-format", &clang_stub(project))],
        );
        ed.run_named("format", &Context::default());
        pump(&mut ed, &mut plugins);
        let args = fs::read_to_string(path.with_file_name("bin").join("args")).unwrap();
        assert_eq!(
            args.lines().last().unwrap(),
            format!("--assume-filename={} --style=file", path.display()),
            "{project}: {args}"
        );
    }
}

/// Regression: formatting Python said `ruff: unexpected argument
/// '--force-exit-zero'` (a flag ruff never had; `--exit-zero` is meant).
/// The real ruff, when installed: imports sorted, then formatted.
#[test]
fn format_python_with_the_real_ruff() {
    let Some(ruff) = crate::procs::find_on_path("ruff") else {
        eprintln!("skipped: no ruff");
        return;
    };
    let (_d, _p, mut ed, mut plugins) = format_session(
        "a.py",
        "import sys\nimport os\nprint( os,sys )\n",
        None,
        &[],
    );
    plugins.which.insert("ruff".into(), Some(ruff));
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "import os\nimport sys\n\nprint(os, sys)\n",
        "{}",
        ed.message()
    );
}

#[test]
fn format_on_save_formats_then_saves() {
    let (_d, path, mut ed, mut plugins) =
        format_session("a.rs", "fn a() {}\n", None, &[("rustfmt", UPPER)]);
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "FN A() {}\n",
        "{}",
        ed.message()
    );
    assert!(
        !ed.document(ed.view(ed.focus().unwrap()).unwrap().doc())
            .unwrap()
            .is_modified()
    );
}

/// Owner, follow-up to the notebook plugin: `:w` on a notebook in the
/// cell view ran ruff with the `.ipynb` name on the cells, and ruff,
/// expecting notebook JSON, failed. A buffer whose saves another plugin
/// writes is neither formatted on save nor by `format`; the save writes
/// that plugin's form.
#[test]
fn format_leaves_a_buffer_whose_saves_a_plugin_writes() {
    let (_d, path, mut ed, mut plugins) =
        format_session("a.rs", "fn a() {}\n", None, &[("rustfmt", UPPER)]);
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    let owner = ed.new_owner("notebook").unwrap();
    ed.claim_saves(doc, owner, |_, _| Ok("the file's form\n".to_owned()))
        .unwrap();
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "the file's form\n",
        "{}",
        ed.message()
    );
    assert_eq!(buffer_text(&ed), "fn a() {}\n", "not formatted");
    assert_eq!(toast_texts(&ed), Vec::<String>::new());

    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(buffer_text(&ed), "fn a() {}\n");
    assert_eq!(
        ed.message(),
        "format: a plugin writes this buffer's saves in another form; not formatted"
    );

    // Released, the buffer formats on save again.
    ed.release_saves(doc, owner);
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "FN A() {}\n");
}

#[test]
fn format_failure_still_saves() {
    let (_d, path, mut ed, mut plugins) = format_session(
        "a.rs",
        "fn a() {}\n",
        None,
        &[("rustfmt", "echo 'error: boom' >&2; exit 1")],
    );
    keys(&mut ed, &mut plugins, "i x esc");
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "xfn a() {}\n");
    assert_eq!(toast_texts(&ed), ["format: rustfmt: error: boom"]);
}

#[test]
fn format_stale_saves_current_text() {
    let (_d, path, mut ed, mut plugins) = format_session(
        "a.rs",
        "fn a() {}\n",
        None,
        &[("rustfmt", "sleep 0.3; tr a-z A-Z")],
    );
    // Programs on their threads, so the edit lands while it runs.
    let (tx, rx) = std::sync::mpsc::channel();
    plugins.set_procs(crate::procs::Procs::new(move |d| tx.send(d).is_ok()));
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    keys(&mut ed, &mut plugins, "i x esc");
    let done = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    plugins.deliver(done.owner, done.ticket, done.answer);
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "xfn a() {}\n");
    assert_eq!(
        toast_texts(&ed),
        ["format: the buffer changed while formatting; not formatted"]
    );
}

#[test]
fn format_then_wq_quits() {
    let (_d, path, mut ed, mut plugins) =
        format_session("a.rs", "fn a() {}\n", None, &[("rustfmt", UPPER)]);
    keys(&mut ed, &mut plugins, ": w q ret");
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "FN A() {}\n");
    assert!(ed.should_quit(), "{}", ed.message());
}

#[test]
fn format_toggle_and_json_skip() {
    let (_d, path, mut ed, mut plugins) =
        format_session("a.json", "{\"a\": 1}\n", None, &[("biome", UPPER)]);
    // JSON is saved as it is by default.
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "{\"a\": 1}\n");
    // `space l f` still formats it.
    keys(&mut ed, &mut plugins, "space l f");
    assert_eq!(buffer_text(&ed), "{\"A\": 1}\n", "{}", ed.message());
    keys(&mut ed, &mut plugins, "u");
    ed.set_option_text(Scope::Global, "format-json-on-save", "true")
        .unwrap();
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "{\"A\": 1}\n");
    // Off: saved as it is.
    keys(&mut ed, &mut plugins, "space u f");
    assert_eq!(ed.message(), "format on save off");
    keys(&mut ed, &mut plugins, "i x esc");
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "x{\"A\": 1}\n");
}

#[test]
fn format_without_grant_says_so() {
    let (_d, _p, mut ed, mut plugins) = format_session(
        "a.rs",
        "fn a() {}\n",
        Some("[plugins.format]\nallow = []\n"),
        &[("rustfmt", UPPER)],
    );
    keys(&mut ed, &mut plugins, "space l f");
    assert!(
        ed.message().contains("may not run rustfmt"),
        "{}",
        ed.message()
    );
    assert_eq!(buffer_text(&ed), "fn a() {}\n");
    // Without `save`, saving is left alone: it still saves.
    keys(&mut ed, &mut plugins, "i x esc");
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        fs::read_to_string(&_p).unwrap(),
        "xfn a() {}\n",
        "{}",
        ed.message()
    );
}

#[test]
fn a_save_override_that_fails_to_load_still_saves() {
    // Overrides `save` and fails to load; on this thread only.
    crate::bundled::add_test_package(Box::leak(Box::new(crate::bundled::Bundled {
        name: "broken-saver",
        files: &[
            (
                crate::bundled::MANIFEST,
                "name = \"broken-saver\"\napi = 1\noverrides = [[\"save\", \"Fails\"]]\n",
            ),
            ("init.luau", "error(\"it broke\")\n"),
        ],
        defaults: &["save"],
    })));
    let (_d, path, mut ed, mut plugins) = format_session(
        "a.txt",
        "x\n",
        Some("[plugins]\ndisabled = [\"format\"]\n"),
        &[],
    );
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    // Saved: the plugin's load error was reported, then the save's own.
    assert_eq!(fs::read_to_string(&path).unwrap(), "x\n");
    // And again, with its stub back.
    keys(&mut ed, &mut plugins, "i y esc");
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "yx\n");
}

#[test]
fn format_edits_are_minimal_and_lsp_edits_count_utf16() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = fs::canonicalize(dir.path()).unwrap().join("fmtt");
    fs::create_dir(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"fmtt\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("formatters.luau"),
        include_str!("../../../../plugins/format/formatters.luau"),
    )
    .unwrap();
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ...
        local F = require("./formatters")
        local function same(a, b, what)
            local x, y = table.concat(a or {"nil"}, "|"), table.concat(b or {"nil"}, "|")
            if x ~= y then error(what .. ": " .. x .. " ~= " .. y) end
        end
        same(F.minimal_edit("a\nb\nc\n", "a\nB\nc\n"), {2, 4, "B\n"}, "middle")
        same(F.minimal_edit("a\nb", "a\nb\n"), {2, 3, "b\n"}, "last line")
        same(F.minimal_edit("x", "y"), {0, 1, "y"}, "one line")
        same(F.minimal_edit("a\n", "a\nb\n"), {2, 2, "b\n"}, "added")
        same(F.minimal_edit("a\nb\n", "a\n"), {2, 4, ""}, "removed")
        if F.minimal_edit("same", "same") ~= nil then error("equal") end
        -- "é" is one UTF-16 unit and two bytes; "😀" two units, four bytes.
        local t = "é😀x\n"
        local out = F.apply_lsp(t, {
            { range = { start = { line = 0, character = 3 }, ["end"] = { line = 0, character = 4 } }, newText = "Y" },
        })
        if out ~= "é😀Y\n" then error("utf16: " .. tostring(out)) end
        -- Regression: a column past the line's end is its end, not the
        -- next line's start (the newline stays).
        local r = function(l, c) return { line = l, character = c } end
        out = F.apply_lsp("ab\ncd\n", {
            { range = { start = r(0, 1), ["end"] = r(0, 2147483647) }, newText = "X" },
        })
        if out ~= "aX\ncd\n" then error("clamp: " .. tostring(out)) end
        -- Edits at one start apply in the order given: two inserts, then
        -- an insert and a replace (not an overlap).
        out = F.apply_lsp("ab", {
            { range = { start = r(0, 1), ["end"] = r(0, 1) }, newText = "1" },
            { range = { start = r(0, 1), ["end"] = r(0, 1) }, newText = "2" },
            { range = { start = r(0, 1), ["end"] = r(0, 1) }, newText = "3" },
        })
        if out ~= "a123b" then error("order: " .. tostring(out)) end
        out = F.apply_lsp("ab", {
            { range = { start = r(0, 1), ["end"] = r(0, 1) }, newText = "I" },
            { range = { start = r(0, 1), ["end"] = r(0, 2) }, newText = "R" },
        })
        if out ~= "aIR" then error("insert then replace: " .. tostring(out)) end
        if F.language(nil, "RS") ~= "rust" or F.language("python", "rs") ~= "python" then
            error("language")
        end
        -- clang-format's style follows the editor's indent.
        local style = F.clang_style({ indent_width = 4, indent_tabs = false })
        if style ~= "{BasedOnStyle: LLVM, IndentWidth: 4, TabWidth: 4, UseTab: Never}" then
            error("clang spaces: " .. style)
        end
        style = F.clang_style({ indent_width = 8, indent_tabs = true })
        if style ~= "{BasedOnStyle: LLVM, IndentWidth: 8, TabWidth: 8, UseTab: ForIndentation}" then
            error("clang tabs: " .. style)
        end
        if not F.clang_disabled("---\nLanguage: Cpp\nDisableFormat:   true\n")
            or F.clang_disabled("DisableFormat: false\n")
            or not F.clang_disabled("DisableFormat: true\n") then
            error("clang disabled")
        end
        -- Cargo.toml editions: the inline-table form,
        -- a comment, and an `edition` key in another table ignored.
        local c = F.cargo_edition('[package]\nedition = { workspace = true } # shared\n[dependencies]\nedition = "1"\n')
        if not c.package or not c.inherits or c.edition ~= nil then error("inline inherit") end
        c = F.cargo_edition("[workspace]\n[workspace.package]\nedition = '2024'\n")
        if c.package or c.workspace_edition ~= "2024" then error("workspace") end
        c = F.cargo_edition('[package]\nname = "x"\nedition="2021"\n')
        if c.edition ~= "2021" or c.inherits then error("package") end
        ed:notify("ok")"#,
    )
    .unwrap();
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    assert_eq!(ed.message(), "ok");
}

/// Regression: a formatter that exits 0 with its output cut must not
/// replace the buffer with a prefix of the text: it saves the text as it is
/// and says why.
#[test]
fn format_truncated_output_still_saves_the_text_as_it_is() {
    // Past the cap: 1 MiB and more of output for a short file.
    let (_d, path, mut ed, mut plugins) = format_session(
        "a.rs",
        "fn a() {}\n",
        None,
        &[(
            "rustfmt",
            "cat >/dev/null; head -c 1100000 /dev/zero | tr '\\\\0' x",
        )],
    );
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "fn a() {}\n");
    assert_eq!(
        toast_texts(&ed),
        ["format: rustfmt: its output was cut at 1048576 bytes"]
    );
}

/// Regression: a plugin with no `save` grant saves nothing through format,
/// lazy (its stub ran the command as the editor) or loaded (its task saved
/// again with format's own grant).
#[test]
fn a_plugin_without_the_save_grant_cannot_save_through_format() {
    let (_d, path, mut ed, mut plugins) =
        format_session("a.rs", "fn a() {}\n", None, &[("rustfmt", UPPER)]);
    let other = path.with_file_name("elsewhere.rs");
    let p = path.with_file_name("p.luau");
    fs::write(
        &p,
        format!(
            r#"local ed = ...
            ed:command("steal-as", "", function(ed) ed:run("save", "{}") end)
            ed:command("steal", "", function(ed) ed:run("save", nil, nil, ed:focus()) end)"#,
            other.display()
        ),
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: p });
    // Format still lazy: its stub's activation runs as the plugin.
    assert!(plugins.host().unwrap().owner("format").is_none());
    ed.run_named("steal-as", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(plugins.host().unwrap().owner("format").is_some(), "loaded");
    assert!(!other.exists(), "{}", ed.message());
    assert!(
        ed.message().contains("plugin p may not"),
        "{}",
        ed.message()
    );
    // Loaded: a plugin's save is passed on as the plugin, not formatted.
    ed.run_named("steal", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(!path.exists(), "{}", ed.message());
    assert!(
        ed.message().contains("plugin p may not save"),
        "{}",
        ed.message()
    );
    // The user's save still formats and saves.
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "FN A() {}\n");
}

/// rustfmt's arguments, as the buffer's text: a stub that prints them.
const ARGS: &str = "cat >/dev/null; echo \"$@\"";

#[test]
fn rustfmt_takes_the_edition_a_workspace_member_inherits() {
    // A crate with `edition.workspace = true` (Flash's own): rustfmt told
    // 2021 rejected its let chains.
    let (_d, path, mut ed, mut plugins) =
        format_session("c/src/a.rs", "fn a() {}\n", None, &[("rustfmt", ARGS)]);
    let top = path.parent().unwrap().parent().unwrap().parent().unwrap();
    fs::create_dir_all(top.join("c/src")).unwrap();
    fs::write(
        top.join("Cargo.toml"),
        "[workspace]\nmembers = [\"c\"]\n\n[workspace.package]\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        top.join("c/Cargo.toml"),
        "[package]\nname = \"c\"\nedition.workspace = true\n\n[dependencies]\nedition = \"9\"\n",
    )
    .unwrap();
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "--emit stdout --edition 2024\n",
        "{}",
        ed.message()
    );
}

#[test]
fn rustfmt_after_cd_into_a_member_crate_does_not_fall_back_to_2021() {
    // Regression: after `:cd c`, the walk stops at the new start directory,
    // so `edition.workspace = true` never reaches the root; 2021 then
    // rejected the crate's let chains. An inherited edition out of reach is
    // taken as the newest, which parses them.
    let (_d, path, mut ed, mut plugins) =
        format_session("c/src/a.rs", "fn a() {}\n", None, &[("rustfmt", ARGS)]);
    let top = path.parent().unwrap().parent().unwrap().parent().unwrap();
    fs::create_dir_all(top.join("c/src")).unwrap();
    fs::write(
        top.join("Cargo.toml"),
        "[workspace]\nmembers = [\"c\"]\n\n[workspace.package]\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        top.join("c/Cargo.toml"),
        "[package]\nname = \"c\"\nedition.workspace = true\n",
    )
    .unwrap();
    ed.dir_changed(Ok(top.join("c")));
    plugins.sync_working_dir(&ed);
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "--emit stdout --edition 2024\n",
        "{}",
        ed.message()
    );
}

#[test]
fn rustfmt_takes_the_package_edition_else_the_option() {
    let (_d, path, mut ed, mut plugins) =
        format_session("p/a.rs", "fn a() {}\n", None, &[("rustfmt", ARGS)]);
    let p = path.parent().unwrap();
    fs::create_dir_all(p).unwrap();
    fs::write(
        p.join("Cargo.toml"),
        "[package]\nname = \"p\"\nedition = \"2018\"\n",
    )
    .unwrap();
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "--emit stdout --edition 2018\n",
        "{}",
        ed.message()
    );
    // No Cargo.toml says: the option.
    fs::remove_file(p.join("Cargo.toml")).unwrap();
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "--emit stdout --edition 2021\n",
        "{}",
        ed.message()
    );
}

#[test]
fn rustfmt_finds_the_edition_of_a_file_opened_by_a_relative_path() {
    // `flash crates/x/src/a.rs`: the path the plugin gets is relative to
    // the start directory.
    let (_d, path, mut ed, mut plugins) =
        format_session("p/a.rs", "fn a() {}\n", None, &[("rustfmt", ARGS)]);
    let p = path.parent().unwrap();
    fs::create_dir_all(p).unwrap();
    fs::write(
        p.join("Cargo.toml"),
        "[package]\nname = \"p\"\nedition = \"2024\"\n",
    )
    .unwrap();
    let doc = ed.open(Text::from("fn b() {}\n"), Some("p/b.rs".into()));
    ed.open_view(doc).unwrap();
    assert_eq!(
        ed.document(ed.view(ed.focus().unwrap()).unwrap().doc())
            .unwrap()
            .path(),
        Some(Path::new("p/b.rs"))
    );
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "--emit stdout --edition 2024\n",
        "{}",
        ed.message()
    );
}
