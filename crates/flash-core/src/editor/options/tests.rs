//! Option registry and scopes, alone and through the editor.

use std::num::NonZeroU8;
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::{Editor, LineEnding, Text};

#[test]
fn builtins_are_at_their_constant_ids() {
    let o = Options::with_builtins();
    let names: Vec<(OptionId, &str)> = o.iter().map(|i| (i.id, i.name)).collect();
    assert_eq!(
        names,
        [
            (OptionId::TAB_WIDTH, "tab-width"),
            (OptionId::UNDO_GROUP_PAUSE_MS, "undo-group-pause-ms"),
            (OptionId::SEQUENCE_TIMEOUT_MS, "sequence-timeout-ms"),
            (OptionId::NORMAL_MIN_GRAPHEME, "normal-min-grapheme"),
            (OptionId::DEFAULT_LINE_ENDING, "default-line-ending"),
            (OptionId::UNDO_GROUP_MAX_BYTES, "undo-group-max-bytes"),
            (OptionId::KITTY_KEYBOARD, "kitty-keyboard"),
            (OptionId::SOFT_WRAP, "soft-wrap"),
            (OptionId::STATUS_LATENCY, "status-latency"),
            (OptionId::SYNTAX, "syntax"),
            (OptionId::SYNTAX_MAX_BYTES, "syntax-max-bytes"),
            (OptionId::LSP, "lsp"),
            (OptionId::LINE_NUMBERS, "line-numbers"),
            (OptionId::AUTO_COMPLETION, "auto-completion"),
            (
                OptionId::AUTO_COMPLETION_DELAY_MS,
                "auto-completion-delay-ms"
            ),
            (OptionId::AUTO_PAIRS, "auto-pairs"),
            (OptionId::PLUGIN_MEMORY_MIB, "plugin-memory-mib"),
            (OptionId::PLUGIN_COMMAND_MS, "plugin-command-ms"),
            (OptionId::PLUGIN_HOOK_MS, "plugin-hook-ms"),
            (OptionId::PLUGIN_RECOVERY_KEY, "plugin-recovery-key"),
            (OptionId::CURSOR_WORD, "cursor-word"),
            (OptionId::CURSOR_LINE, "cursor-line"),
            (OptionId::SIGN_COLUMN, "sign-column"),
            (OptionId::WHICH_KEY_MS, "which-key-ms"),
            (OptionId::AUTO_INDENT, "auto-indent"),
            (OptionId::CMDLINE_BORDER, "cmdline-border"),
            (OptionId::CMDLINE_SUGGESTIONS, "cmdline-suggestions"),
            (OptionId::GUI_FONT, "gui-font"),
            (OptionId::GUI_FONT_SIZE, "gui-font-size"),
            (OptionId::THEME, "theme"),
            (OptionId::INLINE_DIAGNOSTICS, "inline-diagnostics"),
            (
                OptionId::INLINE_DIAGNOSTICS_SEVERITY,
                "inline-diagnostics-severity",
            ),
            (
                OptionId::INLINE_DIAGNOSTICS_OTHER_LINES,
                "inline-diagnostics-other-lines",
            ),
            (
                OptionId::INLINE_DIAGNOSTICS_MAX_LEN,
                "inline-diagnostics-max-len",
            ),
            (
                OptionId::INLINE_DIAGNOSTICS_PREFIX,
                "inline-diagnostics-prefix",
            ),
            (OptionId::DIAGNOSTIC_SIGNS, "diagnostic-signs"),
            (OptionId::TOAST_POSITION, "toast-position"),
            (OptionId::TOAST_BORDER, "toast-border"),
            (OptionId::TOAST_ICONS, "toast-icons"),
            (OptionId::TOAST_TIMEOUT_MS, "toast-timeout-ms"),
            (OptionId::TOAST_MAX, "toast-max"),
            (OptionId::NOTIFICATIONS, "notifications"),
            (OptionId::SCROLLOFF, "scrolloff"),
            (OptionId::COLOR_COLUMN, "color-column"),
            (OptionId::INDENT_GUIDES, "indent-guides"),
            (OptionId::RENDER_WHITESPACE, "render-whitespace"),
            (OptionId::POPUP_BORDER, "popup-border"),
            (OptionId::STATUSLINE_DIAGNOSTICS, "statusline-diagnostics"),
            (OptionId::STATUSLINE_SEPARATOR, "statusline-separator"),
            (OptionId::GUI_CURSOR_ANIMATION, "gui-cursor-animation"),
            (OptionId::TERMINAL_ESC_TIMEOUT_MS, "terminal-esc-timeout-ms"),
            (OptionId::ECHO_AREA, "echo-area"),
            (OptionId::NORMAL_SELECTION, "normal-selection"),
        ]
    );
    assert!(
        o.iter()
            .all(|i| i.owner == Owner::BUILTIN && !i.doc.is_empty())
    );
    assert_eq!(o.resolve(None, None), ViewOptions::default());
}

#[test]
fn values_parse_format_and_validate() {
    let o = Options::with_builtins();
    let tab = OptionId::TAB_WIDTH;
    assert_eq!(o.parse(tab, "8"), Ok(OptionValue::Int(8)));
    assert_eq!(o.format(tab, OptionValue::Int(8)), "8");
    for bad in ["0", "256", "-1", "x", "", "4.0"] {
        assert!(
            matches!(o.parse(tab, bad), Err(OptionError::Invalid { .. })),
            "{bad:?}"
        );
    }
    assert!(o.parse(OptionId::SYNTAX_MAX_BYTES, "-1").is_err());
    let min = OptionId::NORMAL_MIN_GRAPHEME;
    for (text, value) in [("true", true), ("on", true), ("off", false), ("no", false)] {
        assert_eq!(o.parse(min, text), Ok(OptionValue::Bool(value)));
    }
    assert!(o.parse(min, "1").is_err());
    let le = OptionId::DEFAULT_LINE_ENDING;
    assert_eq!(o.parse(le, "crlf"), Ok(OptionValue::Choice(1)));
    assert_eq!(o.format(le, OptionValue::Choice(1)), "crlf");
    assert!(o.parse(le, "cr").is_err());
    // A value of the wrong kind is refused when set.
    let mut o = o;
    assert!(o.set(Scope::Global, tab, OptionValue::Bool(true)).is_err());
    assert!(o.set(Scope::Global, le, OptionValue::Choice(2)).is_err());
    assert_eq!(o.get(tab, None, None), Some(OptionValue::Int(4)));
}

#[test]
fn registering_removing_and_owners() {
    let mut o = Options::with_builtins();
    let builtins = o.iter().count();
    let plugin = Owner(7);
    let kind = OptionKind::Int { min: 0, max: 3 };
    assert_eq!(
        o.register("tab-width", plugin, "", kind.clone(), OptionValue::Int(0)),
        Err(OptionError::Duplicate("tab-width".into()))
    );
    assert!(
        o.register("x", plugin, "", kind.clone(), OptionValue::Int(9))
            .is_err()
    );
    let a = o
        .register("a", plugin, "", kind.clone(), OptionValue::Int(1))
        .unwrap();
    let b = o
        .register("b", plugin, "", OptionKind::Bool, OptionValue::Bool(false))
        .unwrap();
    o.set(Scope::Global, a, OptionValue::Int(2)).unwrap();
    assert_eq!(o.get(a, None, None), Some(OptionValue::Int(2)));
    o.remove(a).unwrap();
    assert_eq!(o.id("a"), None);
    assert_eq!(o.get(a, None, None), None);
    assert!(o.set(Scope::Global, a, OptionValue::Int(1)).is_err());
    assert!(o.remove(a).is_err());
    // A new option never gets a removed option's ID (its slot, maybe).
    let c = o
        .register("a", plugin, "", kind.clone(), OptionValue::Int(0))
        .unwrap();
    assert_ne!(c, a);
    o.remove_owner(plugin);
    assert_eq!((o.id("a"), o.id("b")), (None, None));
    assert!(o.info(b).is_none());
    assert_eq!(o.iter().count(), builtins, "built-ins stay");
}

#[test]
fn scopes_resolve_view_then_document_then_global_then_default() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("a\tb"), None);
    let v1 = ed.open_view(doc).unwrap();
    let v2 = ed.open_view(doc).unwrap();
    let other = ed.open(Text::from("x"), None);
    let v3 = ed.open_view(other).unwrap();
    let tab = |ed: &Editor, v| ed.view(v).unwrap().options().tab_width.get();
    assert_eq!((tab(&ed, v1), tab(&ed, v2), tab(&ed, v3)), (4, 4, 4));
    ed.set_option_text(Scope::Global, "tab-width", "8").unwrap();
    assert_eq!((tab(&ed, v1), tab(&ed, v2), tab(&ed, v3)), (8, 8, 8));
    ed.set_option(
        Scope::Document(doc),
        OptionId::TAB_WIDTH,
        OptionValue::Int(2),
    )
    .unwrap();
    assert_eq!((tab(&ed, v1), tab(&ed, v2), tab(&ed, v3)), (2, 2, 8));
    ed.set_option(Scope::View(v2), OptionId::TAB_WIDTH, OptionValue::Int(3))
        .unwrap();
    assert_eq!((tab(&ed, v1), tab(&ed, v2), tab(&ed, v3)), (2, 3, 8));
    assert_eq!(
        ed.option(OptionId::TAB_WIDTH, Some(v2)),
        Some(OptionValue::Int(3))
    );
    assert_eq!(
        ed.option(OptionId::TAB_WIDTH, None),
        Some(OptionValue::Int(8))
    );
    ed.unset_option(Scope::Document(doc), OptionId::TAB_WIDTH)
        .unwrap();
    assert_eq!((tab(&ed, v1), tab(&ed, v2), tab(&ed, v3)), (8, 3, 8));
    ed.unset_option(Scope::Global, OptionId::TAB_WIDTH).unwrap();
    assert_eq!((tab(&ed, v1), tab(&ed, v2), tab(&ed, v3)), (4, 3, 4));
    // The view's layout follows its tab width.
    ed.set_focus(v2).unwrap();
    assert_eq!(ed.view(v2).unwrap().layout().config().tab_width.get(), 3);
    // Closed scopes are refused; a closed view's values are forgotten.
    ed.close_view(v2).unwrap();
    assert_eq!(
        ed.set_option(Scope::View(v2), OptionId::TAB_WIDTH, OptionValue::Int(5)),
        Err(OptionError::NoSuchScope)
    );
    assert_eq!(
        ed.options().get(OptionId::TAB_WIDTH, Some(v2), None),
        Some(OptionValue::Int(4))
    );
    assert!(ed.set_option_text(Scope::Global, "no-such", "1").is_err());
    assert!(
        ed.set_option_text(Scope::Global, "tab-width", "999")
            .is_err()
    );
    assert_eq!(tab(&ed, v1), 4, "a refused value changes nothing");
}

#[test]
fn group_pause_and_line_ending_reach_documents() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(""), None);
    let pause = |ed: &Editor, d| ed.document(d).unwrap().history().group_pause();
    assert_eq!(pause(&ed, doc), Duration::from_secs(1));
    ed.set_option_text(Scope::Global, "undo-group-pause-ms", "250")
        .unwrap();
    assert_eq!(pause(&ed, doc), Duration::from_millis(250));
    ed.set_option(
        Scope::Document(doc),
        OptionId::UNDO_GROUP_PAUSE_MS,
        OptionValue::Int(0),
    )
    .unwrap();
    assert_eq!(pause(&ed, doc), Duration::ZERO);
    // A document opened later gets the global value.
    let later = ed.open(Text::from(""), None);
    assert_eq!(pause(&ed, later), Duration::from_millis(250));

    let max = |ed: &Editor, d| ed.document(d).unwrap().history().group_max_bytes();
    assert_eq!(max(&ed, doc), 64 * 1024);
    ed.set_option_text(Scope::Global, "undo-group-max-bytes", "100")
        .unwrap();
    assert_eq!((max(&ed, doc), max(&ed, later)), (100, 100));
    ed.set_option_text(Scope::Document(doc), "undo-group-max-bytes", "0")
        .unwrap();
    assert_eq!((max(&ed, doc), max(&ed, later)), (0, 100));
    assert!(
        ed.set_option_text(Scope::Global, "undo-group-max-bytes", "-1")
            .is_err()
    );

    ed.set_option_text(Scope::Global, "default-line-ending", "crlf")
        .unwrap();
    let empty = ed.open(Text::from("no break"), None);
    assert_eq!(ed.document(empty).unwrap().line_ending(), LineEnding::Crlf);
    let lf = ed.open(Text::from("a\nb\n"), None);
    assert_eq!(
        ed.document(lf).unwrap().line_ending(),
        LineEnding::Lf,
        "detected wins"
    );
    // The tab-width wrapper still works.
    ed.set_tab_width(NonZeroU8::new(2).unwrap());
    assert_eq!(ed.tab_width().get(), 2);
}

// ---- owned kinds and string options ----

#[test]
fn a_runtime_choice_option_owns_its_names() {
    let mut ed = Editor::new(80, 24);
    let o = ed.new_owner("p").unwrap();
    let (alpha, beta) = (String::from("alpha"), String::from("beta"));
    let kind = OptionKind::choice(&[&alpha, &beta]);
    let id = ed
        .register_option("greek", o, "", kind, OptionValue::Choice(0))
        .unwrap();
    drop((alpha, beta));
    ed.set_option_text(Scope::Global, "greek", "beta").unwrap();
    assert_eq!(ed.option(id, None), Some(OptionValue::Choice(1)));
    assert_eq!(ed.options().format(id, OptionValue::Choice(1)), "beta");
    assert!(ed.set_option_text(Scope::Global, "greek", "gamma").is_err());
}

#[test]
fn a_string_option_takes_strings_up_to_its_max() {
    let mut ed = Editor::new(80, 24);
    let o = ed.new_owner("p").unwrap();
    let id = ed
        .register_option(
            "my-str",
            o,
            "",
            OptionKind::Str { max_len: 8 },
            OptionValue::Str("".into()),
        )
        .unwrap();
    ed.set_option_text(Scope::Global, "my-str", "abcdefgh")
        .unwrap();
    assert_eq!(
        ed.option(id, None),
        Some(OptionValue::Str("abcdefgh".into()))
    );
    assert_eq!(
        ed.options().format(id, OptionValue::Str("x y".into())),
        "x y"
    );
    assert!(matches!(
        ed.set_option_text(Scope::Global, "my-str", "abcdefghi"),
        Err(OptionError::Invalid { .. })
    ));
    assert!(matches!(
        ed.set_option(Scope::Global, id, OptionValue::Int(3)),
        Err(OptionError::Invalid { .. })
    ));
    assert!(
        ed.register_option(
            "too-long",
            o,
            "",
            OptionKind::Str { max_len: 2 },
            OptionValue::Str("abc".into()),
        )
        .is_err(),
        "the default must fit too"
    );
}

#[test]
fn a_string_option_is_set_from_config() {
    let mut ed = Editor::new(80, 24);
    let o = ed.new_owner("p").unwrap();
    let id = ed
        .register_option(
            "my-str",
            o,
            "",
            OptionKind::Str { max_len: 16 },
            OptionValue::Str("".into()),
        )
        .unwrap();
    ed.load_config("test", Some("[options]\nmy-str = \"x\"\n"));
    assert_eq!(ed.config_errors(), []);
    assert_eq!(ed.option(id, None), Some(OptionValue::Str("x".into())));
    // A number is not a string: the entry is skipped, the rest applies.
    ed.load_config("test", Some("[options]\nmy-str = 5\ntab-width = 2\n"));
    assert_eq!(ed.config_errors().len(), 1, "{:?}", ed.config_errors());
    assert_eq!(
        ed.option(OptionId::TAB_WIDTH, None),
        Some(OptionValue::Int(2))
    );
    assert_eq!(ed.option(id, None), Some(OptionValue::Str("".into())));
}

#[test]
fn removing_the_owner_drops_its_choice_names() {
    let mut ed = Editor::new(80, 24);
    let o = ed.new_owner("p").unwrap();
    let names: Arc<[Box<str>]> = ["a".into(), "b".into()].into();
    ed.register_option(
        "pick",
        o,
        "",
        OptionKind::Choice(Arc::clone(&names)),
        OptionValue::Choice(0),
    )
    .unwrap();
    assert!(Arc::strong_count(&names) > 1);
    ed.remove_owner(o);
    assert_eq!(Arc::strong_count(&names), 1);
}

#[test]
fn plugin_limits_are_options_with_twelve_b_defaults() {
    let o = Options::with_builtins();
    for (id, kind, default) in [
        (
            OptionId::PLUGIN_MEMORY_MIB,
            OptionKind::Int { min: 1, max: 1024 },
            16,
        ),
        (
            OptionId::PLUGIN_COMMAND_MS,
            OptionKind::Int {
                min: 1,
                max: 10_000,
            },
            50,
        ),
        (
            OptionId::PLUGIN_HOOK_MS,
            OptionKind::Int { min: 1, max: 1000 },
            1,
        ),
    ] {
        let info = o.info(id).unwrap();
        assert_eq!(info.kind, &kind, "{}", info.name);
        assert_eq!(info.default, &OptionValue::Int(default), "{}", info.name);
    }
}

/// A plugin's default (a look plugin turning `echo-area` on) is over the
/// option's own and under the user's values; the latest plugin's wins,
/// and each goes with its plugin.
#[test]
fn a_plugin_default_ranks_under_the_user_and_goes_with_its_plugin() {
    let mut ed = Editor::new(80, 24);
    let a = ed.new_owner("a").unwrap();
    let b = ed.new_owner("b").unwrap();
    let echo = |ed: &Editor| ed.option(OptionId::ECHO_AREA, None);
    ed.set_option_default_text(a, "echo-area", "true").unwrap();
    assert_eq!(echo(&ed), Some(OptionValue::Bool(true)));
    assert!(ed.echo_area(), "the layout follows");
    assert_eq!(ed.bottom_rows(), 2);
    // The user's config and `:set` win over it.
    ed.load_config("c.toml", Some("[options]\necho-area = false\n"));
    assert_eq!(echo(&ed), Some(OptionValue::Bool(false)));
    ed.load_config("c.toml", Some(""));
    assert_eq!(echo(&ed), Some(OptionValue::Bool(true)));
    ed.set_option_text(Scope::Global, "echo-area", "false")
        .unwrap();
    assert_eq!(echo(&ed), Some(OptionValue::Bool(false)));
    ed.unset_option(Scope::Global, OptionId::ECHO_AREA).unwrap();
    // The latest plugin's default wins; each goes with its owner.
    ed.set_option_default_text(b, "echo-area", "false").unwrap();
    assert_eq!(echo(&ed), Some(OptionValue::Bool(false)));
    ed.remove_owner(b);
    assert_eq!(echo(&ed), Some(OptionValue::Bool(true)));
    ed.remove_owner(a);
    assert_eq!(echo(&ed), Some(OptionValue::Bool(false)));
    assert!(!ed.echo_area());
    assert_eq!(ed.bottom_rows(), 1);
    // Refused: a removed owner, a bad value, a user-only option.
    assert_eq!(
        ed.set_option_default_text(a, "echo-area", "true"),
        Err(OptionError::Retired(a))
    );
    let c = ed.new_owner("c").unwrap();
    assert!(ed.set_option_default_text(c, "echo-area", "maybe").is_err());
    assert!(matches!(
        ed.set_option_default_text(c, "plugin-recovery-key", "C-g"),
        Err(OptionError::UserOnly(_))
    ));
}
