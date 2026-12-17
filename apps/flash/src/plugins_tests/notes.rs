//! The notes plugin.

use super::*;

/// mail's message module: padding, a draft without headers, and the
/// encoded words of names and long subjects.
#[test]
fn mail_message_pads_parses_and_encodes_headers() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("m");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"m\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("message.luau"),
        include_str!("../../../../plugins/mail/message.luau"),
    )
    .unwrap();
    fs::write(
        pkg.join("init.luau"),
        r###"local ed = ...
        local message = require("./message")
        ed:command("go", "", function(ed)
            local r = {}
            r[#r + 1] = message.pad("abcdefghij", 5) .. "|" .. message.pad("Zoë Ångström", 4) .. "|" .. message.pad("ab", 4) .. "|"
            local d = message.parse(message.SEPARATOR .. "\nTo: x@y\nhi\n")
            r[#r + 1] = tostring(d.headers.To) .. ":" .. d.body
            -- The separator joined to a header line (J): no separator.
            local none, why = message.parse("Subject: x" .. message.SEPARATOR .. "\nhi\n")
            -- The separator as the last line: an empty body.
            local last = message.parse("To: a@b\n" .. message.SEPARATOR)
            r[#r + 1] = tostring(none) .. "/" .. tostring(why) .. "/" .. last.headers.To .. "[" .. last.body .. "]"
            local long = string.rep("é", 40)
            local out = message.compose({
                headers = { From = "Me <me@x>", To = '"Müller, José" <j@x>, b@y', Subject = long },
                order = { "From", "To", "Subject" },
                body = "hi",
            }, nil, 0, "h")
            r[#r + 1] = out
            -- The subject's words: how many, the longest, and their text.
            local words, longest, text = 0, 0, ""
            local subject = string.match(out, "\r\nSubject: (.-)\r\n%S")
            for w in string.gmatch(subject, "=%?UTF%-8%?B%?([^?]*)%?=") do
                words += 1
                longest = math.max(longest, #w + 12)
                local piece = base64.decode(w)
                text ..= piece
                r[#r + 1] = tostring(utf8.len(piece) ~= nil)
            end
            r[#r + 1] = words .. " " .. longest .. " " .. tostring(text == long)
            ed:notify(table.concat(r, "¦"))
        end)"###,
    )
    .unwrap();
    let (mut ed, mut plugins) = started(None);
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    ed.run_named("go", &Context::default());
    let got: Vec<String> = ed.message().split('¦').map(str::to_owned).collect();
    // n columns: n - 1 whole characters and the ellipsis.
    assert_eq!(got[0], "abcd…|Zoë…|ab  |", "{}", ed.message());
    // A draft that starts with the separator has no headers.
    assert_eq!(got[1], "nil:To: x@y\nhi\n");
    assert_eq!(got[2], "nil/no '--text follows this line--' line/a@b[]");
    let sent = &got[3];
    assert!(sent.starts_with("From: Me <me@x>\r\n"), "{sent}");
    assert!(
        sent.contains("\r\nTo: =?UTF-8?B?TcO8bGxlciwgSm9zw6k=?= <j@x>, b@y\r\n"),
        "{sent}"
    );
    // 80 bytes of é: two words of whole characters, each within 75.
    assert_eq!(got[4..], ["true", "true", "2 72 true"], "{sent}");
}

/// notes' markdown module: inline pieces, blocks, links, tags, rendering.
#[test]
fn notes_markdown_reads_obsidian_syntax() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("m");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"m\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("md.luau"),
        include_str!("../../../../plugins/notes/md.luau"),
    )
    .unwrap();
    fs::write(
        pkg.join("init.luau"),
        r###"local ed = ...
        local md = require("./md")
        local function pieces(line)
            local out = {}
            for _, p in ipairs(md.inline(line)) do
                out[#out + 1] = p.kind .. ":" .. string.sub(line, p.s, p.e)
                    .. (p.target and ("->" .. p.target) or "") .. (p.url and ("@" .. p.url) or "")
            end
            return table.concat(out, " ")
        end
        ed:command("go", "", function(ed)
            local r = {}
            r[#r + 1] = pieces("see [[Big Idea#part|the idea]] and **bold** _it_ `x` #tag ==hi== [w](http://x) ~~s~~")
            r[#r + 1] = pieces("snake_case_word and 2*3*4 #123 a#b")
            local kinds = {}
            for _, l in ipairs({ "## H", "- [x] done", "  - item", "3. three", "> [!note] Hey", "---", "| a | b |", "|---|:-:|", "```lua", "" }) do
                local b = md.block(l)
                kinds[#kinds + 1] = b.kind .. (b.level or "") .. (b.done and "+" or "") .. (b.callout or "") .. (b.separator and "s" or "") .. (b.lang or "")
            end
            r[#r + 1] = table.concat(kinds, ",")
            local note = "---\ntags: x\n---\n# Title\nText [[A]] and [[b|B]] [[A#x]] #one\n```\n#notatag [[NotALink]]\n```\n- [ ] task #two\n"
            r[#r + 1] = table.concat(md.links(note), ",") .. ";" .. table.concat(md.tags(note), ",")
            local out = md.render("# Title\n\nSome **bold** and [[Note|alias]].\n- [x] done\n  - sub\n> quote\n| a | bb |\n|---|---|\n| ccc | d |\n```\ncode\n```")
            r[#r + 1] = out.text
            local l = out.links[1]
            r[#r + 1] = string.sub(out.text, l[1] + 1, l[2]) .. "->" .. l.target
            ed:notify(table.concat(r, "¦"))
        end)"###,
    )
    .unwrap();
    let (mut ed, mut plugins) = started(None);
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    ed.run_named("go", &Context::default());
    let got: Vec<String> = ed.message().split('¦').map(str::to_owned).collect();
    assert_eq!(
        got[0],
        "text:see  markup:[[ markup:Big Idea#part| link:the idea->Big Idea#part markup:]] \
         text: and  markup:** bold:bold markup:** text:  markup:_ italic:it markup:_ text:  \
         markup:` code:x markup:` text:  tag:#tag text:  markup:== mark:hi markup:== text:  \
         markup:[ link:w@http://x markup:](http://x) text:  markup:~~ strike:s markup:~~"
    );
    // `*` emphasizes inside a word, `_` does not (CommonMark).
    assert_eq!(
        got[1],
        "text:snake_case_word and 2 markup:* italic:3 markup:* text:4 #123 a#b"
    );
    assert_eq!(
        got[2],
        "heading2,task+,bullet,ordered,quotenote,hr,table,tables,fencelua,blank"
    );
    assert_eq!(got[3], "A,b;one,two");
    assert_eq!(
        got[4],
        "Title\n═════\n\nSome bold and alias.\n☑ done\n  ◦ sub\n│ quote\n│ a   │ bb │\n├─────┼────┤\n│ ccc │ d  │\n  code"
    );
    assert_eq!(got[5], "alias->Note");
}

#[test]
fn notes_style_links_follow_them_and_find_backlinks() {
    let (_d, t, mut ed, mut plugins) = notes_session();
    // Loaded by its first command; the lines on screen are styled.
    keys(&mut ed, &mut plugins, "space n f esc");
    let marks = styled(&ed);
    for want in [
        ("# ", "ui.notes.markup"),
        ("Home", "ui.notes.heading"),
        ("Idea", "ui.notes.link"),
        ("Missing", "ui.notes.link.missing"),
        ("#proj", "ui.notes.tag"),
        ("[[", "ui.notes.markup"),
    ] {
        assert!(
            marks.contains(&(want.0.to_owned(), want.1.to_owned())),
            "{want:?} in {marks:?}"
        );
    }
    // g f on [[Idea]] opens it.
    let at = focused_text(&ed).find("Idea").unwrap();
    let v = ed.focus().unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    let opened = keys(&mut ed, &mut plugins, "g f");
    assert_eq!(opened, [t.join("Idea.md")], "{}", ed.message());
    ed.opened(
        t.join("Idea.md"),
        flash_core::file::load(&t.join("Idea.md")),
    );
    // Its backlinks: Home (not the hidden directory's note).
    keys(&mut ed, &mut plugins, "space n b");
    assert_eq!(ed.picker_title(), "Backlinks to Idea", "{}", ed.message());
    let p = ed.picker().unwrap();
    assert_eq!(p.rows().len(), 1);
    assert_eq!(p.item(0).unwrap().label, "Home");
    keys(&mut ed, &mut plugins, "esc");
    // g f on a missing note makes it.
    ed.opened(
        t.join("Home.md"),
        flash_core::file::load(&t.join("Home.md")),
    );
    let at = focused_text(&ed).find("Missing").unwrap();
    let v = ed.focus().unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    let opened = keys(&mut ed, &mut plugins, "g f");
    assert_eq!(opened, [t.join("Missing.md")]);
    assert_eq!(
        fs::read_to_string(t.join("Missing.md")).unwrap(),
        "# Missing\n\n"
    );
    // g f off a link does what the editor's own goto-file does: here it
    // opens the word under the cursor, `#`.
    let v = ed.focus().unwrap();
    ed.set_selection(v, flash_core::Selection::point(0))
        .unwrap();
    assert_eq!(keys(&mut ed, &mut plugins, "g f"), [t.join("#")]);
}

/// Two views of one note, the second starting inside a fenced block that
/// the first also shows: the lines after the fence are not code in
/// either (a fence line styled for one view still closes the block).
#[test]
fn notes_fences_close_across_two_views_of_a_note() {
    fences_close_across_two_views("```");
}

/// The same with a fence indented by a tab (as in a list item): counted
/// above the screen as on it.
#[test]
fn notes_tab_indented_fences_count_above_the_screen() {
    fences_close_across_two_views("\t```");
}

fn fences_close_across_two_views(fence: &str) {
    let (_d, t, mut ed, mut plugins) = notes_session();
    // Loaded by its first command.
    keys(&mut ed, &mut plugins, "space n f esc");
    let mut text = String::new();
    for i in 0..60 {
        text.push_str(match i {
            12 | 14 => fence,
            13 => "code",
            _ => "prose",
        });
        text.push('\n');
    }
    let long = t.join("Long.md");
    fs::write(&long, &text).unwrap();
    ed.opened(long.clone(), flash_core::file::load(&long));
    pump(&mut ed, &mut plugins);
    ed.run_named("split", &Context::default());
    pump(&mut ed, &mut plugins);
    let v = ed.focus().unwrap();
    let line_at = |n: usize| text.lines().take(n).map(|l| l.len() + 1).sum::<usize>();
    // View 2 down, then up until its first line is 13, in the block.
    ed.set_selection(v, flash_core::Selection::point(line_at(55)))
        .unwrap();
    let mut n = 55;
    while ed.view(v).unwrap().top() != 13 && n > 0 {
        n -= 1;
        ed.set_selection(v, flash_core::Selection::point(line_at(n)))
            .unwrap();
    }
    assert_eq!(ed.view(v).unwrap().top(), 13);
    pump(&mut ed, &mut plugins);
    let later = ed.now().saturating_add(Duration::from_millis(50));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    let d = ed.document(ed.view(v).unwrap().doc()).unwrap();
    let mut code: Vec<usize> = d
        .markers()
        .iter()
        .filter(|m| {
            d.markers()
                .decor(m.id)
                .and_then(|x| x.line_scope)
                .and_then(|s| ed.scope_name(s))
                == Some("ui.notes.code")
        })
        .map(|m| text[..m.start].matches('\n').count())
        .collect();
    code.sort_unstable();
    assert_eq!(code, [13], "only the fenced line is code");
}

/// A task made on an empty line: the block cursor on its line break
/// (a forward range's head is past it) is that line, and its indent is
/// none.
#[test]
fn notes_task_on_an_empty_line_makes_that_line_a_task() {
    let (_d, t, mut ed, mut plugins) = notes_session();
    let p = t.join("Empty.md");
    fs::write(&p, "a\n\nb\n").unwrap();
    ed.opened(p.clone(), flash_core::file::load(&p));
    let v = ed.focus().unwrap();
    ed.set_selection(
        v,
        flash_core::Selection::single(flash_core::Range::new(2, 3)),
    )
    .unwrap();
    keys(&mut ed, &mut plugins, "space n x");
    assert_eq!(focused_text(&ed), "a\n- [ ] \nb\n", "{}", ed.message());
}

#[test]
fn notes_tasks_daily_tags_and_the_reading_view() {
    let (_d, t, mut ed, mut plugins) = notes_session();
    // A task toggled on the cursor's line, and back.
    let v = ed.focus().unwrap();
    let at = focused_text(&ed).find("a task").unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    keys(&mut ed, &mut plugins, "space n x");
    assert!(
        focused_text(&ed).contains("- [x] a task"),
        "{}",
        focused_text(&ed)
    );
    keys(&mut ed, &mut plugins, "space n x");
    assert!(focused_text(&ed).contains("- [ ] a task"));
    // Tags: both, with their counts.
    keys(&mut ed, &mut plugins, "space n t");
    let p = ed.picker().unwrap();
    let rows: Vec<String> = (0..p.rows().len())
        .map(|i| p.item(i).unwrap().label.clone())
        .collect();
    assert_eq!(rows, ["#other", "#proj"], "{}", ed.message());
    keys(&mut ed, &mut plugins, "esc");
    // The reading view: rendered, and following an edit.
    keys(&mut ed, &mut plugins, "space n p");
    assert_eq!(
        pane(&ed, 1),
        "Home\n════\nSee Idea and Missing #proj\n☐ a task"
    );
    let v = ed.focus().unwrap();
    ed.set_selection(v, flash_core::Selection::point(0))
        .unwrap();
    keys(&mut ed, &mut plugins, "O");
    keys(&mut ed, &mut plugins, "t o p esc");
    let later = ed.now().saturating_add(Duration::from_millis(200));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert!(pane(&ed, 1).starts_with("top\nHome\n"), "{}", pane(&ed, 1));
    keys(&mut ed, &mut plugins, "space n p");
    assert_eq!(ed.panels().count(), 0);
    // Today's daily note, made in daily/.
    let opened = keys(&mut ed, &mut plugins, "space n d");
    assert_eq!(opened.len(), 1, "{}", ed.message());
    assert!(opened[0].starts_with(t.join("daily")), "{opened:?}");
    let made = fs::read_to_string(&opened[0]).unwrap();
    assert!(made.starts_with("# ") && made.ends_with("\n\n"), "{made:?}");
}

/// The block cursor on a multibyte character: its line and link are the
/// character's (an offset inside it is no position).
#[test]
fn notes_commands_work_with_the_cursor_on_a_multibyte_character() {
    let (_d, t, mut ed, mut plugins) = notes_session();
    keys(&mut ed, &mut plugins, "space n f esc");
    let note = t.join("Multi.md");
    fs::write(
        &note,
        "See [[Café]]\n- [ ] Überweisung\nI \u{1F44D}\u{1F3FD} it\n",
    )
    .unwrap();
    ed.opened(note.clone(), flash_core::file::load(&note));
    pump(&mut ed, &mut plugins);
    let v = ed.focus().unwrap();
    let at = focused_text(&ed).find('é').unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    let opened = keys(&mut ed, &mut plugins, "g f");
    assert_eq!(opened, [t.join("Café.md")], "{}", ed.message());
    ed.opened(note.clone(), flash_core::file::load(&note));
    pump(&mut ed, &mut plugins);
    let v = ed.focus().unwrap();
    let at = focused_text(&ed).find('Ü').unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    keys(&mut ed, &mut plugins, "space n x");
    assert!(
        focused_text(&ed).contains("- [x] Überweisung"),
        "{} / {}",
        focused_text(&ed),
        ed.message()
    );
    // A link inserted on an emoji with a skin tone (one cluster, two
    // characters) goes before it, not between its characters.
    let v = ed.focus().unwrap();
    let at = focused_text(&ed).find('\u{1F44D}').unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    keys(&mut ed, &mut plugins, "space n l");
    keys(&mut ed, &mut plugins, "I d e a ret");
    let text = focused_text(&ed);
    assert!(
        text.contains("[[Idea]]\u{1F44D}\u{1F3FD}"),
        "{text:?} / {}",
        ed.message()
    );
}
