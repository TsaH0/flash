//! The `neovim-mode` keymap against Neovim itself: `data/neovim.json`
//! holds key sequences and what Neovim made of each (`data/neovim.lua`
//! writes it).

use flash_app::wasm_plugins::WasmPlugins;
use flash_core::{Context, Document, Editor, Event, Text, parse_sequence};
use flash_wasm::WasmLimits;

/// A buffer's text, keys in the macro notation (`dw`, `<esc>`), and what
/// they make of it: the text, the cursor's line and byte column from 0,
/// and the mode.
type Case = (String, String, String, (usize, usize), String);

/// Where Flash differs on purpose: the keys, and why.
const DIFFERENT: &[(&str, &str)] = &[
    (
        "3jf\"l[(",
        "a bracket outside a string is found from inside it",
    ),
    (
        "3jf\"l])",
        "a bracket outside a string is found from inside it",
    ),
    ("3jfovi(i(", "an empty object selects nothing"),
    ("fovibib", "an object with no next one keeps the selection"),
    ("jfovitit", "an object with no next one keeps the selection"),
    ("jwi<ret><esc>", "the line left blank loses its indent"),
    ("VjK", "lines at the top stay selected"),
    ("wviwp", "an empty register takes nothing away"),
    ("vep", "an empty register takes nothing away"),
    ("l<C-v>jjjj$y$p", "a block is not filled up with blanks"),
    ("l<C-v>jd", "a block takes whole tabs"),
    ("j<C-v>jd", "a block takes whole tabs"),
    (
        "/foo.*\\n<ret>",
        "a match may start inside the one at the cursor",
    ),
    ("maddG'a", "a mark outlives its line"),
    (
        "qa/zzz<ret>xq@a",
        "a search typed in a macro does not end it",
    ),
    (
        ":%s/\\n//<ret>",
        "the cursor is on the line, not where the last one joined",
    ),
];

fn run(ed: &mut Editor, name: &str, arg: &str) {
    let cx = Context {
        arg: Some(arg),
        ..Context::default()
    };
    let _ = ed.run_named(name, &cx);
}

fn editor() -> (Editor, WasmPlugins) {
    let mut ed = Editor::new_minimal(80, 24);
    ed.open_document(Document::new(Text::from("\n"), None));
    let mut wasm = WasmPlugins::new(Default::default(), None);
    wasm.boot(&mut ed);
    run(&mut ed, "wasm-switch-keymap", "neovim-mode");
    assert!(wasm.host().is_loaded("neovim-mode"), "{}", ed.message());
    (ed, wasm)
}

/// Types `keys` one by one.
fn press(ed: &mut Editor, keys: &str) {
    let mut rest = keys;
    while let Some(c) = rest.chars().next() {
        let name = match (c, rest.find('>')) {
            ('<', Some(end)) => &rest[1..end],
            _ => &rest[..c.len_utf8()],
        };
        rest = &rest[name.len() + if c == '<' { 2 } else { 0 }..];
        let name = match name {
            "lt" => "<",
            " " => "space",
            "-" => "minus",
            name => name,
        };
        for key in parse_sequence(name).unwrap_or_else(|e| panic!("{keys}: {e}")) {
            let _ = ed.handle(&Event::Key(key));
        }
    }
}

/// The cursor: the character the primary selection's head is on.
fn cursor(ed: &Editor) -> (usize, usize) {
    let (_, doc) = ed.view_document(ed.focus().unwrap()).unwrap();
    let range = *ed.selection(ed.focus().unwrap()).unwrap().primary();
    let text = doc.text().to_string();
    let before = |at: usize| text[..at].char_indices().next_back().map_or(0, |c| c.0);
    let at = if range.head() > range.anchor() {
        before(range.head())
    } else {
        range.head()
    };
    let line = text[..at].matches('\n').count();
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    (line, at - start)
}

fn outcome(ed: &mut Editor, (before, keys, after, want, in_mode): &Case) -> Result<(), String> {
    ed.open_document(Document::new(Text::from(before.as_str()), None));
    press(ed, keys);
    let mode = ed.modes().info(ed.input_mode()).unwrap().name.to_owned();
    let (at, text) = (cursor(ed), {
        let (_, doc) = ed.view_document(ed.focus().unwrap()).unwrap();
        doc.text().to_string()
    });
    for name in "abz0123456789-\"+/".chars() {
        let _ = ed.write_register(name, Vec::new());
    }
    let same = text == *after && at == *want && mode == *in_mode;
    let why = format!(
        "{keys}\n   on {before:?}\n want {after:?} {want:?} {in_mode}\n  got {text:?} {at:?} {mode}  [{}]",
        ed.message()
    );
    press(ed, "<esc><esc>");
    run(ed, "nvim-clear-cursors", "");
    run(ed, "close-buffer", "force");
    if same { Ok(()) } else { Err(why) }
}

#[test]
fn keys_do_what_they_do_in_neovim() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("data/neovim.json")).unwrap();
    assert!(cases.len() > 1000, "{} cases", cases.len());
    let (mut ed, _wasm) = editor();
    let (mut wrong, mut unused) = (Vec::new(), Vec::from(DIFFERENT));
    for case in &cases {
        if let Err(why) = outcome(&mut ed, case) {
            if DIFFERENT.iter().any(|d| d.0 == case.1) {
                unused.retain(|d| d.0 != case.1);
            } else {
                wrong.push(why);
            }
        }
    }
    assert!(unused.is_empty(), "no longer different: {unused:?}");
    assert!(
        wrong.is_empty(),
        "{} of {} cases differ:\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
}

fn open(ed: &mut Editor, text: &str) {
    ed.open_document(Document::new(Text::from(text), None));
}

fn text(ed: &Editor) -> String {
    ed.view_document(ed.focus().unwrap())
        .unwrap()
        .1
        .text()
        .to_string()
}

/// Commands over a whole file finish within a command's budget.
#[test]
fn whole_file_commands_finish_on_a_large_file() {
    const LINES: usize = 20_000;
    let (mut ed, _wasm) = editor();
    let line = "fn alpha(x: usize) { beta(x, 1) }\n";
    for (keys, want) in [
        ("ggVGd", "\n".to_owned()),
        ("dap", "\n".to_owned()),
        ("gUG", line.to_uppercase().repeat(LINES)),
        (">G", format!("    {line}").repeat(LINES)),
        (
            ":%s/alpha/b/g<ret>",
            line.replace("alpha", "b").repeat(LINES),
        ),
        (":sort<ret>", line.repeat(LINES)),
        ("G{", line.repeat(LINES)),
        (")", line.repeat(LINES)),
        ("yGP", line.repeat(2 * LINES)),
        // A line at a time, so on a few of them.
        (":1,500g/x/normal Ay<ret>", {
            let changed = line.replace('\n', "y\n").repeat(500);
            changed + &line.repeat(LINES - 500)
        }),
    ] {
        open(&mut ed, &line.repeat(LINES));
        press(&mut ed, keys);
        assert!(text(&ed) == want, "{keys}: {}", ed.message());
        press(&mut ed, "<esc><esc>");
        run(&mut ed, "close-buffer", "force");
    }
}

/// A command stopped at its budget does not take the keymap with it.
#[test]
fn the_keys_work_after_a_command_was_cut_off() {
    let (mut ed, wasm) = editor();
    let line = "a\n".repeat(20_000);
    open(&mut ed, &line);
    wasm.host().set_limits(WasmLimits {
        command_fuel: 0,
        ..WasmLimits::default()
    });
    press(&mut ed, ">G");
    assert!(ed.message().contains("fuel"), "{}", ed.message());
    assert!(text(&ed) == line);
    press(&mut ed, "dd");
    assert!(text(&ed) == line[2..], "{}", ed.message());
}
