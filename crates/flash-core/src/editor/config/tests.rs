//! Config files: the default keymap, rebinding (rebind and unbind in every
//! mode, options at runtime), bad entries, and reloading.

use super::*;
use crate::{
    CursorShape, Event, KeyCode, KeyEvent, ModeId, Scope, Selection, Text, Timestamp, ViewId,
    parse_key,
};

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn press(ed: &mut Editor, notation: &str) {
    for key in parse_sequence(notation).unwrap() {
        let now = ed.now().as_nanos() + 10_000_000;
        ed.handle_at(&Event::Key(key), Timestamp::from_nanos(now));
    }
}

fn head(ed: &Editor, v: ViewId) -> usize {
    ed.selection(v).unwrap().primary().head()
}

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

#[test]
fn the_default_config_is_clean_and_binds_every_built_in_mode() {
    let mut ed = Editor::new(80, 24);
    let errors = ed.apply_config(Owner::DEFAULTS, "default config", DEFAULT_CONFIG);
    assert_eq!(errors, []);
    for mode in ["normal", "insert", "extend", "prompt", "question"] {
        let id = ed.modes().id(mode).unwrap();
        let bindings = ed.keymap().bindings(id);
        assert!(!bindings.is_empty(), "{mode}");
        for (_, action) in bindings {
            assert!(ed.commands().info(action.command).is_some(), "{mode}");
        }
    }
    // The user layer starts empty.
    let (ed, _) = editor("");
    assert!(ed.config_errors().is_empty());
}

/// A config rebinds and unbinds default keys in every mode and changes
/// options at runtime, without a restart.
#[test]
fn a_config_rebinds_and_unbinds_in_every_mode_and_sets_options_at_runtime() {
    let (mut ed, v) = editor("abcdef\nxyz");
    let config = r#"
        [options]
        tab-width = 8
        cursor-shape-insert = "underline"
        sequence-timeout-ms = 0

        [keys.normal]
        q = "move-right"
        h = false
        "g x" = "move-document-end"

        [keys.insert]
        "C-e" = "move-line-end"
        ret = false

        [keys.extend]
        l = "move-left"

        [keys.prompt]
        "C-a" = "prompt-home"
        esc = false

        [keys.question]
        y = false
        o = "prompt-yes"
    "#;
    let fx = ed.load_config("test.toml", Some(config));
    assert!(fx.message);
    assert_eq!(ed.config_errors(), []);
    assert_eq!(ed.message(), "config: loaded test.toml");
    // Options changed at runtime.
    assert_eq!(ed.view(v).unwrap().options().tab_width.get(), 8);
    assert_eq!(ed.view(v).unwrap().options().sequence_timeout_ms, 0);

    // Normal: q rebound, h unbound, a new sequence; the rest kept.
    press(&mut ed, "q");
    assert_eq!(head(&ed, v), 2, "q moves right (block 1..2)");
    press(&mut ed, "h");
    assert_eq!(ed.message(), "h is not bound");
    assert_eq!(head(&ed, v), 2);
    press(&mut ed, "l");
    assert_eq!(head(&ed, v), 3, "an untouched default");

    // Extend: l rebound to move left.
    press(&mut ed, "v l");
    assert_eq!(ed.selection(v).unwrap().primary().anchor(), 3);
    assert_eq!(head(&ed, v), 1, "extended left: block 1..3, backward");
    press(&mut ed, "esc");

    // Insert: C-e added, ret unbound (quiet: insert mode).
    press(&mut ed, "i");
    assert_eq!(ed.cursor_shape(Some(v)), CursorShape::Underline);
    press(&mut ed, "C-e");
    assert_eq!(head(&ed, v), 6, "line end");
    let fx = ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Enter)));
    assert!(!fx.text);
    assert_eq!(text(&ed, v), "abcdef\nxyz");
    press(&mut ed, "esc");

    // Prompt: C-a added, esc unbound (ret still accepts).
    press(&mut ed, ": e c h o");
    press(&mut ed, "C-a");
    assert_eq!(ed.prompt().unwrap().cursor(), 0);
    press(&mut ed, "esc");
    assert!(ed.prompt().is_some(), "esc no longer cancels");
    press(&mut ed, "backspace backspace backspace backspace");
    press(&mut ed, "end ret");
    assert!(ed.prompt().is_none());

    // Question: y unbound, o says yes (`:q` asks).
    press(&mut ed, "i Z esc : q ret");
    assert!(ed.prompt().is_some(), "unsaved: asks");
    press(&mut ed, "y");
    assert!(!ed.should_quit(), "y no longer answers");
    press(&mut ed, "o");
    assert!(ed.should_quit());
}

#[test]
fn bad_entries_are_reported_and_skipped() {
    let (mut ed, v) = editor("abc");
    let config = r#"
        bogus = 1

        [options]
        tab-width = 2
        no-such-option = true
        undo-group-pause-ms = "fast"
        normal-min-grapheme = 3
        default-line-ending = "cr"
        sequence-timeout-ms = -5

        [keys.normal]
        q = "move-right"
        "S-a" = "move-left"
        "C-" = "move-left"
        z = "no-such-command"
        x = 3
        "g" = "select-line extra args are an argument"

        [keys.nomode]
        a = "undo"

        [keys.insert]
        "C-e" = "move-line-end"
    "#;
    let fx = ed.load_config("bad.toml", Some(config));
    assert!(fx.message);
    let entries: Vec<&str> = ed
        .config_errors()
        .iter()
        .map(|e| e.entry.as_str())
        .collect();
    assert_eq!(
        entries,
        // Sections and entries in sorted order (TOML tables are sorted).
        [
            "bogus",
            "keys.nomode",
            "keys.normal.\"C-\"",
            "keys.normal.\"S-a\"",
            "keys.normal.\"x\"",
            "keys.normal.\"z\"",
            "options.default-line-ending",
            "options.no-such-option",
            "options.normal-min-grapheme",
            "options.sequence-timeout-ms",
            "options.undo-group-pause-ms",
        ],
        "{:#?}",
        ed.config_errors()
    );
    assert!(ed.config_errors().iter().all(|e| e.source == "bad.toml"));
    assert!(
        ed.message()
            .starts_with("config: 11 entries skipped; first: bad.toml: bogus: ")
    );
    // The good entries applied.
    assert_eq!(ed.view(v).unwrap().options().tab_width.get(), 2);
    press(&mut ed, "q");
    assert_eq!(head(&ed, v), 2);
    // Not valid TOML at all: reported, and the user layer is cleared.
    ed.load_config("broken.toml", Some("[keys.normal\nq = "));
    assert_eq!(ed.config_errors().len(), 1);
    assert!(ed.config_errors()[0].reason.contains("not valid TOML"));
    assert_eq!(ed.view(v).unwrap().options().tab_width.get(), 4);
}

#[test]
fn reloading_replaces_only_the_user_layer() {
    let (mut ed, v) = editor("abcdef");
    ed.load_config(
        "a.toml",
        Some("[options]\ntab-width = 8\n[keys.normal]\nq = \"move-right\"\nl = false\n"),
    );
    press(&mut ed, "q");
    assert_eq!(head(&ed, v), 2);
    // A plugin layer and a :set value.
    let plugin = Owner(20);
    let normal = ModeId::NORMAL;
    let undo = ed.commands().id("undo").unwrap();
    ed.keymap.set_layer(
        plugin,
        normal,
        vec![(
            parse_sequence("Q").unwrap(),
            crate::Bind::Command {
                id: undo,
                arg: None,
            },
        )],
    );
    ed.set_option(
        Scope::View(v),
        crate::OptionId::TAB_WIDTH,
        crate::OptionValue::Int(3),
    )
    .unwrap();
    // Reload with a different file: a.toml's q and l go, b.toml's w goes in.
    ed.load_config("b.toml", Some("[keys.normal]\nw = \"move-left\"\n"));
    assert_eq!(
        ed.keymap()
            .lookup(normal, &parse_sequence("q").unwrap())
            .map(|a| a.command),
        ed.commands().id("replay-macro"),
        "a.toml's q gone: the default back"
    );
    assert!(
        ed.keymap()
            .lookup(normal, &parse_sequence("l").unwrap())
            .is_some(),
        "default back"
    );
    assert_eq!(
        ed.keymap()
            .lookup(normal, &parse_sequence("w").unwrap())
            .map(|a| a.command),
        ed.commands().id("move-left")
    );
    assert!(
        ed.keymap()
            .lookup(normal, &parse_sequence("Q").unwrap())
            .is_some(),
        "plugin kept"
    );
    assert_eq!(ed.tab_width().get(), 4, "a.toml's global value gone");
    assert_eq!(
        ed.view(v).unwrap().options().tab_width.get(),
        3,
        "view value kept"
    );
    // No file at all: back to the defaults.
    let fx = ed.load_config("", None);
    assert!(!fx.message || ed.message().is_empty());
    assert!(
        ed.keymap()
            .lookup(normal, &parse_sequence("w").unwrap())
            .is_some()
    );
    assert_eq!(
        ed.keymap()
            .lookup(normal, &parse_sequence("w").unwrap())
            .map(|a| a.command),
        ed.commands().id("move-next-word-start")
    );
    // The reload command asks the frontend to read the file.
    ed.run_named("config-reload", &crate::Context::default());
    assert_eq!(ed.take_requests(), [crate::Request::LoadConfig]);
    let _ = (Selection::point(0), parse_key("x"));
}

/// The default config's `[options]` set defaults, not global values: a
/// user reload does not undo them.
#[test]
fn default_options_are_defaults() {
    let mut ed = Editor::new(80, 24);
    let errors = ed.apply_config(Owner::DEFAULTS, "defaults", "[options]\ntab-width = 6\n");
    assert_eq!(errors, []);
    assert_eq!(ed.tab_width().get(), 6);
    ed.load_config("", None);
    assert_eq!(ed.tab_width().get(), 6);
    assert_eq!(
        ed.options()
            .info(crate::OptionId::TAB_WIDTH)
            .unwrap()
            .default,
        &crate::OptionValue::Int(6)
    );
}

/// Review attack tests: hostile configs never panic and never prevent
/// the editor from working.
#[test]
fn hostile_configs_are_reported_not_fatal() {
    let (mut ed, v) = editor("abc");
    let deep = format!("x = {}{}", "[".repeat(100_000), "]".repeat(100_000));
    let huge_keys: String = (0..20_000)
        .map(|i| format!("\"F{}\" = \"undo\"\n", i % 30))
        .collect();
    for config in [
        deep,
        format!("[keys.normal]\n{huge_keys}"),
        "[keys.normal]\n\"\\u0007\" = \"undo\"\n\"\\u001b[A\" = \"undo\"\n\" \" = \"undo\"\n"
            .to_owned(),
        "[keys.normal]\nq = \"\"\nw = \"   \"\ne = [\"undo\"]\nr = { a = 1 }\n".to_owned(),
        "[keys]\nnormal = 3\n[options]\ntab-width = 1e9\n".to_owned(),
        "\u{feff}[options]\ntab-width = 3\n".to_owned(),
        "[keys.normal]\n\"g g g g g g g g\" = \"undo\"\n".to_owned(),
    ] {
        ed.load_config("hostile.toml", Some(&config));
        // Still an editor: the defaults answer.
        press(&mut ed, "esc l h");
        assert!(ed.view(v).is_some());
    }
    // A sequence longer than four keys works (stored on the heap).
    ed.load_config(
        "long.toml",
        Some("[keys.normal]\n\"Q Q Q Q Q Q\" = \"move-right\"\n"),
    );
    assert_eq!(ed.config_errors(), []);
    press(&mut ed, "Q Q Q Q Q Q");
    assert_eq!(head(&ed, v), 2);
}

#[test]
fn hostile_patterns_counts_and_command_lines() {
    let (mut ed, v) = editor("abc def\nghi");
    // A pattern too large for the regex size limit is a message.
    ed.run_named(
        "select-regex",
        &crate::Context {
            arg: Some("(a{1000}){1000}"),
            ..Default::default()
        },
    );
    assert!(ed.message().contains("bad pattern"), "{}", ed.message());
    // Counts past usize overflow stop growing; huge counts end at the edges.
    press(&mut ed, "9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 l");
    assert_eq!(head(&ed, v), 11, "the end of the text");
    press(&mut ed, "9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 b");
    press(&mut ed, "9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 w");
    press(&mut ed, "9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 j");
    press(
        &mut ed,
        "9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 9 pagedown",
    );
    for line in [
        "",
        " ",
        ":",
        "set",
        "set  ",
        "setlocal x",
        "w",
        "q extra",
        "e",
        "count x",
        "count 12",
    ] {
        ed.command_line(line);
    }
    assert!(!ed.should_quit() || ed.documents().count() > 0);
    let _ = Selection::point(0);
}

/// A reload replaces what the last config set, not global values set at
/// runtime with `:set`. An option the new config does not mention keeps its
/// `:set` value; one it sets takes the config's value (as vim's `:source`
/// does); one only the old config set goes back to its default.
#[test]
fn reloading_keeps_set_values_the_config_does_not_set() {
    use crate::{OptionId, OptionValue};
    let (mut ed, _) = editor("abc");
    ed.load_config("a.toml", Some("[options]\ntab-width = 8\n"));
    ed.command_line("set soft-wrap true");
    ed.command_line("set sequence-timeout-ms 200");
    assert_eq!(
        ed.option(OptionId::SOFT_WRAP, None),
        Some(OptionValue::Bool(true))
    );
    ed.load_config("a.toml", Some("[options]\nsequence-timeout-ms = 500\n"));
    assert_eq!(
        ed.option(OptionId::SOFT_WRAP, None),
        Some(OptionValue::Bool(true)),
        "a :set value the config does not set is kept"
    );
    assert_eq!(ed.tab_width().get(), 4, "the old config's value is gone");
    let timeout = ed.options().id("sequence-timeout-ms").unwrap();
    assert_eq!(
        ed.option(timeout, None),
        Some(OptionValue::Int(500)),
        "the config's value replaces the :set one"
    );
    // A :set after the reload, then a reload that drops the option from
    // the config: the :set value stays.
    ed.command_line("set sequence-timeout-ms 100");
    ed.load_config("a.toml", Some(""));
    assert_eq!(ed.option(timeout, None), Some(OptionValue::Int(100)));
}

// ---- scoped grants, bundled names, disabled ----

#[test]
fn scoped_grants_parse_and_bad_ones_are_named() {
    use crate::editor::{Capability, FsOp, GrantDir};
    use std::path::PathBuf;
    let (mut ed, _) = editor("");
    ed.set_bundled_defaults("explorer", Vec::new());
    ed.load_config(
        "test",
        Some(
            "[plugins.explorer]\nallow = [\"fs.read:~\", \"fs.write:~/x\", \"open:.\", \"run:git\", \"fs.trash:/tmp/t\", \"clipboard\"]\n",
        ),
    );
    assert_eq!(ed.config_errors(), []);
    let p = ed.new_owner("explorer").unwrap();
    ed.set_plugin_source(p, "bundled:explorer");
    assert_eq!(
        ed.plugin_grants(p).caps,
        [
            Capability::Fs {
                op: FsOp::Read,
                dir: GrantDir::Home(PathBuf::new())
            },
            Capability::Fs {
                op: FsOp::Write,
                dir: GrantDir::Home("x".into())
            },
            Capability::Open {
                dir: GrantDir::Start(PathBuf::new())
            },
            Capability::Run {
                program: "git".into()
            },
            Capability::Fs {
                op: FsOp::Trash,
                dir: GrantDir::Absolute("/tmp/t".into())
            },
            Capability::Clipboard,
        ]
    );
    for bad in [
        "fs.read:",
        "fs.read:relative",
        "run:",
        "fs.write:~/../etc",
        // `net:` is a grant; a bad host is still refused.
        "net:a/b",
        "nope:x",
    ] {
        ed.load_config(
            "test",
            Some(&format!("[plugins.explorer]\nallow = [\"{bad}\"]\n")),
        );
        let errors = ed.config_errors();
        assert_eq!(errors.len(), 1, "{bad}: {errors:?}");
        assert!(
            errors[0].to_string().contains(&format!("{bad:?}")),
            "{bad}: {}",
            errors[0]
        );
    }
    // Without a path: only for a bundled name.
    ed.load_config("test", Some("[plugins.other]\nallow = [\"save\"]\n"));
    assert_eq!(ed.config_errors().len(), 1);
    assert!(
        ed.config_errors()[0].to_string().contains("path"),
        "{}",
        ed.config_errors()[0]
    );
}

#[test]
fn disabled_plugins_are_listed() {
    let (mut ed, _) = editor("");
    ed.load_config("test", Some("[plugins]\ndisabled = [\"explorer\"]\n"));
    assert_eq!(ed.config_errors(), []);
    assert!(ed.plugin_disabled("explorer"));
    assert!(!ed.plugin_disabled("git"));
    ed.load_config("test", Some("[plugins]\ndisabled = [1]\n"));
    assert_eq!(ed.config_errors().len(), 1);
    ed.load_config("test", None);
    assert!(
        !ed.plugin_disabled("explorer"),
        "a reload replaces the list"
    );
}

#[test]
fn a_bundled_plugin_off_by_default_is_disabled_until_enabled() {
    let (mut ed, _) = editor("");
    ed.set_bundled_defaults("agent", Vec::new());
    ed.set_bundled_off_by_default("agent");
    ed.set_bundled_defaults("git", Vec::new());
    ed.load_config("test", None);
    assert!(ed.plugin_disabled("agent"));
    assert!(!ed.plugin_disabled("git"));
    ed.load_config("test", Some("[plugins]\nenabled = [\"agent\"]\n"));
    assert_eq!(ed.config_errors(), []);
    assert!(!ed.plugin_disabled("agent"));
    ed.load_config(
        "test",
        Some("[plugins]\nenabled = [\"agent\"]\ndisabled = [\"agent\"]\n"),
    );
    assert!(ed.plugin_disabled("agent"), "disabled wins over enabled");
    ed.load_config("test", Some("[plugins]\nenabled = \"agent\"\n"));
    assert_eq!(ed.config_errors().len(), 1);
    ed.load_config("test", None);
    assert!(ed.plugin_disabled("agent"), "a reload replaces the list");
}

#[test]
fn only_the_plugins_listed_are_on() {
    let (mut ed, _) = editor("");
    for name in ["agent", "git", "explorer"] {
        ed.set_bundled_defaults(name, Vec::new());
    }
    ed.set_bundled_off_by_default("agent");
    ed.load_config("test", Some("[plugins]\nonly = [\"agent\", \"git\"]\n"));
    assert_eq!(ed.config_errors(), []);
    assert!(!ed.plugin_disabled("agent"), "listed, so on");
    assert!(!ed.plugin_disabled("git"));
    assert!(ed.plugin_disabled("explorer"));
    ed.load_config(
        "test",
        Some("[plugins]\nonly = [\"git\"]\nenabled = [\"agent\"]\ndisabled = [\"git\"]\n"),
    );
    assert!(ed.plugin_disabled("git"), "disabled wins over only");
    assert!(ed.plugin_disabled("agent"), "only wins over enabled");
    ed.load_config("test", Some("[plugins]\nonly = []\n"));
    assert!(ed.plugin_disabled("git"), "an empty list is no plugins");
    ed.load_config("test", Some("[plugins]\nonly = \"git\"\n"));
    assert_eq!(ed.config_errors().len(), 1);
    ed.load_config("test", None);
    assert!(!ed.plugin_disabled("git"), "a reload replaces the list");
    assert!(ed.plugin_disabled("agent"));
}

#[test]
fn config_secrets_parse() {
    use crate::SecretSource;
    let (mut ed, _) = editor("");
    ed.load_config(
        "c.toml",
        Some(
            r#"
[secrets]
mistral = { env = "MISTRAL_API_KEY" }
github = { file = "~/.config/flash/gh.token" }
inline = { value = "hunter2" }
"Bad_Name" = { env = "X" }
"#,
        ),
    );
    assert_eq!(
        ed.secret_source("mistral"),
        Some(&SecretSource::Env("MISTRAL_API_KEY".into()))
    );
    assert_eq!(
        ed.secret_source("github"),
        Some(&SecretSource::File("~/.config/flash/gh.token".into()))
    );
    assert_eq!(ed.secret_source("inline"), None);
    let errors: Vec<String> = ed.config_errors().iter().map(|e| e.to_string()).collect();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors
            .iter()
            .any(|e| e.contains("secrets.inline") && e.contains("never the value"))
    );
    assert!(errors.iter().any(|e| e.contains("secrets.Bad_Name")));
    // No error repeats the value given inline.
    assert!(errors.iter().all(|e| !e.contains("hunter2")));
    // A reload without the table forgets them.
    ed.load_config("c.toml", Some(""));
    assert_eq!(ed.secret_source("mistral"), None);
}

#[test]
fn net_and_secret_grants_parse() {
    use crate::Capability;
    assert_eq!(
        Capability::from_name("net:API.Mistral.ai"),
        Some(Capability::Net {
            host: "api.mistral.ai".into()
        })
    );
    assert_eq!(
        Capability::from_name("net:*.example.com"),
        Some(Capability::Net {
            host: "*.example.com".into()
        })
    );
    assert_eq!(Capability::from_name("net:"), None);
    assert_eq!(Capability::from_name("net:a/b"), None);
    assert_eq!(
        Capability::from_name("secret:mistral"),
        Some(Capability::Secret {
            name: "mistral".into()
        })
    );
    assert_eq!(Capability::from_name("secret:A"), None);
    for name in ["net:api.mistral.ai", "secret:mistral"] {
        assert_eq!(Capability::from_name(name).unwrap().name(), name);
    }
}

#[test]
fn plugin_theme_layers_rank_between_the_defaults_and_the_user() {
    use crate::theme::{Color, Style};
    let (mut ed, _) = editor("");
    let style = |fg: &str| Style::from_parts(Some(fg), None, &[]).unwrap();
    let default_text = ed.theme().get("ui.text");
    let a = ed.new_owner("a").unwrap();
    let b = ed.new_owner("b").unwrap();
    ed.set_plugin_theme(a, [("ui.text".to_owned(), style("#111111"))].into());
    assert_eq!(
        ed.theme().ui().text.fg,
        Color::Rgb(0x11, 0x11, 0x11),
        "plugin over default"
    );
    ed.set_plugin_theme(b, [("ui.text".to_owned(), style("#222222"))].into());
    assert_eq!(
        ed.theme().ui().text.fg,
        Color::Rgb(0x22, 0x22, 0x22),
        "later plugin wins"
    );
    // Set again, `a` keeps its place under `b`.
    ed.set_plugin_theme(a, [("ui.text".to_owned(), style("#333333"))].into());
    assert_eq!(ed.theme().ui().text.fg, Color::Rgb(0x22, 0x22, 0x22));
    ed.load_config(
        "c.toml",
        Some("[theme]\n\"ui.text\" = { fg = \"#444444\" }\n"),
    );
    assert_eq!(
        ed.theme().ui().text.fg,
        Color::Rgb(0x44, 0x44, 0x44),
        "the user's last word"
    );
    ed.load_config("c.toml", Some(""));
    ed.remove_owner(b);
    assert_eq!(
        ed.theme().ui().text.fg,
        Color::Rgb(0x33, 0x33, 0x33),
        "unload clears b"
    );
    ed.set_plugin_theme(a, Default::default());
    assert_eq!(ed.theme().get("ui.text"), default_text, "empty clears a");
    assert!(Editor::themable_scope("keyword.control"));
    assert!(Editor::themable_scope("ui.text"));
    assert!(!Editor::themable_scope("ui.nope"));
}

/// A plugin's base layer (a look plugin's colors) is over Flash's
/// defaults and under the `theme` preset and the plugin layers, so
/// `:theme <preset>` still changes the colors; it goes with its plugin.
#[test]
fn a_plugin_base_theme_ranks_between_the_defaults_and_the_preset() {
    use crate::theme::{Color, Style};
    let (mut ed, _) = editor("");
    let style = |fg: &str| Style::from_parts(Some(fg), None, &[]).unwrap();
    let default_text = ed.theme().get("ui.text");
    let look = ed.new_owner("look").unwrap();
    let other = ed.new_owner("other").unwrap();
    ed.set_plugin_base_theme(look, [("ui.text".to_owned(), style("#111111"))].into());
    assert_eq!(
        ed.theme().ui().text.fg,
        Color::Rgb(0x11, 0x11, 0x11),
        "base over default"
    );
    ed.theme_command(Some("tokyo-night"));
    let preset_text = ed.theme().ui().text.fg;
    assert_ne!(
        preset_text,
        Color::Rgb(0x11, 0x11, 0x11),
        "the preset wins over a base"
    );
    ed.theme_command(Some("default"));
    assert_eq!(ed.theme().ui().text.fg, Color::Rgb(0x11, 0x11, 0x11));
    ed.set_plugin_theme(other, [("ui.text".to_owned(), style("#222222"))].into());
    assert_eq!(
        ed.theme().ui().text.fg,
        Color::Rgb(0x22, 0x22, 0x22),
        "a plugin layer wins"
    );
    ed.remove_owner(other);
    ed.remove_owner(look);
    assert_eq!(
        ed.theme().get("ui.text"),
        default_text,
        "unload clears the base"
    );
}
