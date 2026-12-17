//! The `:` language: ranges and the commands that need them. A line this
//! does not know is left to the editor, whose own commands work as ever.

use flash_wasm_sdk as d;
use flash_wasm_sdk::PickItem;

use crate::engine::*;
use crate::motion;
use crate::ops::{Region, line_bytes};
use crate::pattern::{self, Re};
use crate::text::*;

/// Matches one `:s` replaces at most.
const MAX_MATCHES: usize = 200_000;

/// The last `:s`, for `:&&` and `&`.
#[derive(Clone, Debug, Default)]
pub struct Sub {
    pat: String,
    with: String,
    flags: String,
}

/// A `:s///c` asking about each match.
#[derive(Debug)]
pub struct Confirm {
    all: Vec<(usize, usize, String)>,
    at: usize,
    chosen: Vec<(usize, usize, String)>,
    /// The match it was left at.
    stop: Option<usize>,
}

/// The overlay that shows the match asked about.
const ASKED: &str = "nvim-confirm";

type Done = Result<(), String>;

/// Runs a `:` line. `false`: it is the editor's.
pub fn run(st: &mut St, line: &str) -> bool {
    let line = line.trim_start_matches([':', ' ', '\t']);
    if line.is_empty() {
        return false;
    }
    if line != "@:" {
        st.last_ex = line.to_owned();
    }
    let mut rest = line;
    let mut alone = true;
    loop {
        let (known, next) = match one(st, rest) {
            Ok((known, next)) => (known, next),
            Err(e) => {
                say(&e);
                return true;
            }
        };
        let this = rest[..rest.len() - next.map_or(0, |n| n.len() + 1)].trim();
        if !known {
            if alone && next.is_none() {
                return false;
            }
            let (name, arg) = this.split_once(' ').unwrap_or((this, ""));
            if !d::run_command_after(name, arg.trim(), None, None) {
                say(&format!("E492: Not an editor command: {this}"));
                return true;
            }
        }
        match next {
            Some(n) => rest = n.trim_start_matches([':', ' ', '\t']),
            None => return true,
        }
        alone = false;
        if rest.is_empty() {
            return true;
        }
    }
}

/// A command's range.
struct Lines {
    /// The lines given, the last two of them.
    a: usize,
    b: usize,
    /// How many were given.
    given: usize,
}

/// Reads a range from the start of `s`.
fn range<'a>(st: &mut St, s: &'a str) -> Result<(Lines, &'a str), String> {
    let here = primary().l;
    if let Some(rest) = s.strip_prefix('%') {
        let all = Lines {
            a: 0,
            b: last(),
            given: 2,
        };
        return Ok((all, rest.trim_start()));
    }
    let (mut a, mut b, mut given) = (here, here, 0);
    let mut cur = here;
    let mut rest = s;
    loop {
        let (line, r) = address(st, rest, cur)?;
        let r = r.trim_start();
        let sep = r.chars().next().filter(|c| matches!(c, ',' | ';'));
        if line.is_some() || sep.is_some() {
            a = b;
            b = line.unwrap_or(cur);
            given += 1;
            if given == 1 {
                a = b;
            }
        } else if given > 0 {
            // `5,` ends at this line.
            a = b;
            b = cur;
            given += 1;
        }
        match sep {
            Some(c) => {
                if c == ';' {
                    cur = b;
                }
                rest = r[1..].trim_start();
            }
            None => {
                rest = r;
                break;
            }
        }
    }
    if b > last() && given > 0 {
        return Err("E16: Invalid range".to_owned());
    }
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    Ok((Lines { a, b, given }, rest))
}

/// Reads one line number: `5`, `.`, `$`, `'a`, `/pat/`, with `+1` and `-1`
/// after it.
fn address<'a>(st: &mut St, s: &'a str, cur: usize) -> Result<(Option<usize>, &'a str), String> {
    let s = s.trim_start();
    let digits = |s: &str| s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let mut chars = s.chars();
    let (mut line, mut rest) = match chars.next() {
        Some('.') => (Some(cur as i64), &s[1..]),
        Some('$') => (Some(last() as i64), &s[1..]),
        Some('0'..='9') => {
            let n = digits(s);
            let line = s[..n].parse::<i64>().map_err(|_| "E16: Invalid range")?;
            (Some(line - 1), &s[n..])
        }
        Some('\'') => {
            let name = chars.next().ok_or("E20: Mark not set")?;
            let to = st.mark(name).ok_or("E20: Mark not set")?;
            (Some(to.l as i64), chars.as_str())
        }
        Some(c @ ('/' | '?')) => {
            let (pat, rest) = until(&s[1..], c, true);
            let re = if pat.is_empty() {
                st.searched()
            } else {
                st.re(&pat)
            };
            let re = re.ok_or("E486: Pattern not found")?;
            let from = if c == '/' {
                info(cur).end
            } else {
                info(cur).start
            };
            let hit = motion::search(&re, from, c == '/', 1, false);
            let hit = hit.ok_or_else(|| format!("E486: Pattern not found: {pat}"))?;
            (Some(at(hit.0).l as i64), rest)
        }
        _ => (None, s),
    };
    loop {
        let r = rest.trim_start();
        let sign = match r.chars().next() {
            Some('+') => 1,
            Some('-') => -1,
            _ => break,
        };
        let n = digits(&r[1..]);
        let by = r[1..1 + n].parse::<i64>().unwrap_or(1);
        line = Some(line.unwrap_or(cur as i64) + sign * by);
        rest = &r[1 + n..];
    }
    match line {
        // Line 0 is before the first: `:m0`.
        Some(l) if l < -1 => Err("E16: Invalid range".to_owned()),
        Some(l) => Ok((Some(if l < 0 { usize::MAX } else { l as usize }), rest)),
        None => Ok((None, rest)),
    }
}

/// The text up to an unescaped `end`, and what is after it. An escaped one
/// is itself. In a pattern one inside `[]` does not count.
fn until(s: &str, end: char, pattern: bool) -> (String, &str) {
    let mut out = String::new();
    let mut chars = s.char_indices();
    let mut closing = 0;
    while let Some((i, c)) = chars.next() {
        match c {
            c if c == end && i >= closing => return (out, &s[i + c.len_utf8()..]),
            '[' if pattern && i >= closing => {
                // Only if it is closed, past a first `]` or `^]`.
                let body = &s[i + 1..];
                let skip = if body.starts_with("^]") {
                    2
                } else {
                    usize::from(body.starts_with([']', '^']))
                };
                if let Some(n) = body.get(skip..).and_then(|b| b.find(']')) {
                    closing = i + 1 + skip + n;
                }
                out.push(c);
            }
            '\\' => match chars.next() {
                Some((_, c)) if c == end => out.push(c),
                Some((_, c)) => {
                    out.push('\\');
                    out.push(c);
                }
                None => out.push('\\'),
            },
            c => out.push(c),
        }
    }
    (out, "")
}

/// Splits `s` at a `|` that ends the command.
fn bar(s: &str) -> (&str, Option<&str>) {
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        match c {
            '|' if !escaped => return (&s[..i], Some(&s[i + 1..])),
            _ => escaped = c == '\\' && !escaped,
        }
    }
    (s, None)
}

/// Whether `name` is `full` or short for it, `min` letters at least.
fn is(name: &str, full: &str, min: usize) -> bool {
    name.len() >= min && full.starts_with(name)
}

/// Runs the first command of `s`: whether it is ours, and what follows its
/// `|`.
fn one<'a>(st: &mut St, s: &'a str) -> Result<(bool, Option<&'a str>), String> {
    let (r, rest) = range(st, s)?;
    let letters = rest
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    let name = match letters {
        0 => {
            let one = rest.chars().next().map_or(0, char::len_utf8);
            if rest.starts_with("&&") {
                &rest[..2]
            } else {
                &rest[..one]
            }
        }
        n => &rest[..n],
    };
    let after = &rest[name.len()..];
    // `:ka` is `:k a`, and `:s` takes what is right after it.
    let (name, after) = if name.len() == 2 && name.starts_with('k') {
        rest.split_at(1)
    } else {
        (name, after)
    };
    // These take the rest of the line, bars too.
    if is(name, "substitute", 1) && !name.starts_with("se") || matches!(name, "&" | "&&" | "~") {
        let next = substitute(st, &r, name, after)?;
        return Ok((true, next));
    }
    if is(name, "global", 1) || is(name, "vglobal", 1) {
        global(
            st,
            &r,
            name.starts_with('v') || after.starts_with('!'),
            after,
        )?;
        return Ok((true, None));
    }
    if is(name, "normal", 4) {
        let keys = after.trim_start_matches('!').trim_start();
        normal(st, &r, keys);
        return Ok((true, None));
    }
    if name == "!" {
        return Err("E492: use :make, or a terminal (C-/), to run a command".to_owned());
    }
    let (arg, next) = bar(after);
    let (bang, arg) = match arg.strip_prefix('!') {
        Some(a) => (true, a.trim()),
        None => (false, arg.trim()),
    };
    let known = named(st, &r, name, bang, arg)?;
    if !known && r.given > 0 {
        return Err(format!("E492: Not an editor command: {s}"));
    }
    Ok((known, next))
}

fn named(st: &mut St, r: &Lines, name: &str, bang: bool, arg: &str) -> Result<bool, String> {
    // The editor's own command, as the user's.
    let editor = |name: &str, arg: &str| {
        d::run_command_after(name, arg, None, None);
        Ok(true)
    };
    let file = |name: &str| editor(name, arg);
    match name {
        "" => {
            if r.given > 0 {
                go_to_line(r.b);
            }
        }
        _ if is(name, "delete", 1) || name == "dl" || is(name, "yank", 1) => {
            let (reg, count) = reg_count(arg)?;
            let (a, b) = counted(r, count);
            let region = Region::Lines(a, b);
            let reg_text = Reg {
                pieces: vec![region.text()],
                shape: Shape::Lines,
            };
            let deletes = name.starts_with('d');
            st.store(reg, reg_text, deletes, true);
            if deletes {
                let (s, e) = line_bytes(a, b);
                edit(st, vec![(s, e, String::new())], a);
                many(b - a + 1, "fewer lines");
            } else {
                many(b - a + 1, "lines yanked");
            }
        }
        "m" | "mo" | "mov" | "move" | "t" | "co" | "cop" | "copy" => {
            let (to, rest) = address(st, arg, primary().l)?;
            let to = to.filter(|_| rest.trim().is_empty());
            let to = to.ok_or("E14: Invalid address")?;
            transfer(st, r.a, r.b, to, name.starts_with('m'))?;
        }
        _ if is(name, "join", 1) => {
            let (a, mut b) = (r.a, r.b);
            if let Ok(n) = arg.parse::<usize>() {
                b = r.b + n.max(1) - 1;
                return join(st, r.b, b, !bang);
            }
            if r.given < 2 {
                b = a + 1;
            }
            return join(st, a, b, !bang);
        }
        ">" | "<" => {
            // `:>>` shifts twice.
            let n = 1 + arg.chars().take_while(|c| c.to_string() == name).count();
            let pend = Pend {
                n1: Some(n),
                ..Pend::default()
            };
            let extent = Extent {
                kind: Shape::Lines,
                lines: r.b - r.a + 1,
                cols: 1,
                dollar: false,
            };
            let c = Curs::one(p(r.a, 0));
            let region = vec![Some(Region::Lines(r.a, r.b))];
            crate::ops::apply(st, name, region, pend, &c, Some(extent));
            go_quietly(r.b);
        }
        _ if is(name, "sort", 3) => sort(st, r, bang, arg)?,
        _ if is(name, "put", 2) => {
            let reg = st
                .read(arg.chars().next())
                .ok_or("E353: Nothing in register")?;
            let mut text = piece(&reg, 0, 1);
            if !text.ends_with('\n') {
                text.push('\n');
            }
            let n = text.matches('\n').count();
            let above = bang || r.b == usize::MAX;
            let l = if r.b == usize::MAX { 0 } else { r.b };
            insert_lines(st, if above { l } else { l + 1 }, text);
            go_quietly(if above { l + n - 1 } else { l + n });
        }
        "k" | "ma" | "mar" | "mark" => {
            let c = arg.chars().next().ok_or("E471: Argument required")?;
            let old = primary();
            put_cursor(p(r.b, 0));
            crate::normal::set_mark(Some(c));
            put_cursor(old);
        }
        _ if is(name, "delmarks", 4) => {
            let names = if bang {
                "a-z".to_owned()
            } else {
                arg.to_owned()
            };
            delete_marks(&names);
        }
        "marks" => {
            let marks = d::marks();
            let items = marks
                .iter()
                .filter(|m| m.name.chars().count() == 1)
                .map(|m| {
                    let here = m.local || doc_id() == Some(m.doc_id);
                    let at = at(m.offset);
                    let text = if here {
                        line(at.l).trim().to_owned()
                    } else {
                        String::new()
                    };
                    item(format!("{}  line {}", m.name, at.l + 1), text)
                });
            d::open_custom_picker("Marks", &items.collect::<Vec<_>>());
        }
        _ if is(name, "registers", 3) || is(name, "display", 2) => {
            let names = "\"0123456789abcdefghijklmnopqrstuvwxyz-+/:.";
            let items = names.chars().filter(|&c| arg.is_empty() || arg.contains(c));
            let items = items.filter_map(|c| {
                let text = match c {
                    '/' => d::get_register('/')?,
                    c => st.read(Some(c))?.pieces.join("\n"),
                };
                let text: String = text.replace('\n', "⏎").chars().take(120).collect();
                (!text.is_empty()).then(|| item(format!("\"{c}"), text))
            });
            let items: Vec<PickItem> = items.collect();
            d::open_custom_picker("Registers", &items);
        }
        "=" => say(&(if r.given > 0 { r.b + 1 } else { last() + 1 }).to_string()),
        _ if is(name, "print", 1) || is(name, "number", 2) => {
            go_quietly(r.b);
            say(&line(r.b));
        }
        "@" => {
            let c = arg.chars().next().unwrap_or('@');
            if c == ':' {
                let line = st.last_ex.clone();
                run(st, &line);
            } else {
                d::run_command_after("replay-macro", "", None, Some(c));
            }
        }
        _ if is(name, "undo", 1) => return editor("undo", ""),
        _ if is(name, "redo", 3) => return editor("redo", ""),
        "se" | "set" | "setl" | "setlocal" => return Ok(set(st, arg)),
        _ if is(name, "nohlsearch", 3) => return editor("search-clear", ""),
        // Files.
        _ if is(name, "write", 1) || is(name, "update", 2) => {
            if r.given > 0 {
                return Err("writing part of a file is not supported".to_owned());
            }
            return file("save");
        }
        "wq" | "x" | "xi" | "xit" | "exi" | "exit" => {
            let modified = buffer_info().get("modified").and_then(|m| m.as_bool());
            if modified == Some(false) && !name.starts_with('w') {
                return editor("close-view", "");
            }
            return file("save-quit");
        }
        "wa" | "wall" => return editor("save-all", ""),
        "wqa" | "wqall" | "xa" | "xall" => {
            d::run_command_after("save-all", "", None, None);
            return editor("quit", "");
        }
        _ if is(name, "quit", 1) => {
            if bang && d::list_views_json().matches("\"view_id\"").count() < 2 {
                return editor("quit-force", "");
            }
            return editor("close-view", "");
        }
        "clo" | "clos" | "close" => return editor("close-view", ""),
        "qa" | "qall" | "quita" | "quitall" => {
            return editor(if bang { "quit-force" } else { "quit" }, "");
        }
        _ if is(name, "edit", 1) => {
            return match (arg, bang) {
                ("", true) => editor("reload-force", ""),
                ("", false) => editor("reload", ""),
                _ => file("open"),
            };
        }
        "ene" | "enew" => return Err("use :new or :vnew for an empty buffer".to_owned()),
        _ if is(name, "bdelete", 2) || is(name, "bwipeout", 2) => {
            return editor("close-buffer", if bang { "force" } else { "" });
        }
        _ if is(name, "bnext", 2) => return editor("goto-next-buffer", ""),
        _ if is(name, "bprevious", 2) || is(name, "bNext", 2) => {
            return editor("goto-previous-buffer", "");
        }
        "b" | "bu" | "buf" | "buffer" => return buffer(arg),
        "ls" | "files" | "buffers" => return editor("picker-buffers", ""),
        // Windows.
        "sp" | "spl" | "split" | "vs" | "vsp" | "vsplit" => {
            let split = if name.starts_with('v') {
                "vsplit"
            } else {
                "split"
            };
            d::run_command_after(split, "", None, None);
            if !arg.is_empty() {
                return file("open");
            }
        }
        "new" => return editor("hsplit-new", ""),
        "vne" | "vnew" => return editor("vsplit-new", ""),
        "on" | "only" => return editor("only", ""),
        // Lists and tools.
        "cope" | "copen" | "ccl" | "cclose" | "cw" | "cwindow" => return editor("qf-panel", ""),
        "cn" | "cnext" | "lne" | "lnext" => return editor("next-error", ""),
        "cp" | "cprevious" | "lp" | "lprevious" | "cN" => return editor("previous-error", ""),
        "mak" | "make" => {
            d::compile_run(if arg.is_empty() { "make" } else { arg });
        }
        "ju" | "jumps" => return editor("picker-jumps", ""),
        "mes" | "messages" => return editor("notifications", ""),
        "te" | "terminal" => return plugin("terminal-toggle", ""),
        "Yazi" | "Ex" | "Explore" => return plugin("explorer", ""),
        "Cptui" => return plugin("cp", arg),
        "h" | "help" => return editor("picker-commands", ""),
        "setf" | "setfiletype" => return file("language"),
        "colo" | "colorscheme" => return file("theme"),
        _ => return Ok(false),
    }
    Ok(true)
}

/// Runs a command of one of the editor's own plugins, if it is there.
pub fn plugin(name: &str, arg: &str) -> Result<bool, String> {
    if d::run_command_after(name, arg, None, None) {
        return Ok(true);
    }
    Err(format!("`{name}` is not here: its plugin is not loaded"))
}

fn item(text: String, detail: String) -> PickItem {
    PickItem {
        text,
        detail,
        preview: None,
        language: None,
    }
}

fn many(n: usize, what: &str) {
    if n > 2 {
        say(&format!("{n} {what}"));
    }
}

fn go_quietly(l: usize) {
    let l = l.min(last());
    put_cursor(p(l, nonblank(l)));
}

/// Edits as one undo step, the cursor then on line `l`.
fn edit(st: &mut St, edits: Vec<(usize, usize, String)>, l: usize) {
    let Some(first) = edits.first().map(|e| e.0) else {
        return;
    };
    let change = Change {
        edits,
        land: Land::Old(first),
    };
    commit(vec![change], 0, Some(&[first]), false);
    go_quietly(l);
    st.touched(Some(off(primary())));
}

/// Puts `text`, whole lines, before line `l`.
fn insert_lines(st: &mut St, l: usize, text: String) {
    let end = info(last());
    if l > last() && end.next == end.end {
        // The last line has no break after it.
        let body = text.trim_end_matches('\n');
        edit(st, vec![(end.end, end.end, format!("\n{body}"))], l);
        return;
    }
    let at = if l > last() { end.next } else { info(l).start };
    edit(st, vec![(at, at, text)], l);
}

/// A register's name and a count, as in `:d x 3`.
fn reg_count(arg: &str) -> Result<(Option<char>, Option<usize>), String> {
    let mut reg = None;
    let mut rest = arg;
    if let Some(c) = arg.chars().next().filter(|c| !c.is_ascii_digit()) {
        reg = Some(c);
        rest = arg[c.len_utf8()..].trim();
    }
    if rest.is_empty() {
        return Ok((reg, None));
    }
    match rest.parse::<usize>() {
        Ok(n) if n > 0 => Ok((reg, Some(n))),
        _ => Err("E488: Trailing characters".to_owned()),
    }
}

/// A count after a command: that many lines from the range's last.
fn counted(r: &Lines, count: Option<usize>) -> (usize, usize) {
    match count {
        Some(n) => (r.b, (r.b + n - 1).min(last())),
        None => (r.a, r.b),
    }
}

fn join(st: &mut St, a: usize, b: usize, space: bool) -> Result<bool, String> {
    let b = b.min(last());
    if b > a {
        let change = crate::normal::join(a, b, space);
        commit(vec![change], 0, Some(&[info(a).start]), false);
        go_quietly(a);
        st.touched(Some(info(a).start));
    }
    Ok(true)
}

/// `:m` and `:t`; `to` is the line to put them after, `usize::MAX` for
/// before the first.
fn transfer(st: &mut St, a: usize, b: usize, to: usize, moves: bool) -> Done {
    if to != usize::MAX && to > last() {
        return Err("E16: Invalid range".to_owned());
    }
    // Before this line.
    let before = if to == usize::MAX { 0 } else { to + 1 };
    let n = b - a + 1;
    let text = Region::Lines(a, b).text();
    if !moves {
        insert_lines(st, before, text);
        go_quietly(before + n - 1);
        return Ok(());
    }
    if before > a && before <= b {
        return Err("E134: Cannot move a range of lines into itself".to_owned());
    }
    if before == a || before == b + 1 {
        go_quietly(b);
        return Ok(());
    }
    // The lines between trade places with the moved ones.
    let (s, e, new) = if before > b {
        let between = Region::Lines(b + 1, before - 1).text();
        (a, before - 1, format!("{between}{text}"))
    } else {
        let between = Region::Lines(before, a - 1).text();
        (before, b, format!("{text}{between}"))
    };
    let body = new.strip_suffix('\n').unwrap_or(&new).to_owned();
    let l = if before > b {
        before - 1
    } else {
        before + n - 1
    };
    edit(st, vec![(info(s).start, info(e).end, body)], l);
    Ok(())
}

fn sort(st: &mut St, r: &Lines, reverse: bool, arg: &str) -> Done {
    let (a, b) = if r.given == 0 {
        (0, last())
    } else {
        (r.a, r.b)
    };
    let mut flags = arg.to_owned();
    let mut skip: Option<Re> = None;
    if let Some(i) = arg.find('/') {
        let (pat, rest) = until(&arg[i + 1..], '/', true);
        flags = format!("{}{rest}", &arg[..i]);
        skip = Some(st.re(&pat).ok_or("E486: bad pattern")?);
    }
    if let Some(c) = flags
        .chars()
        .find(|c| !matches!(c, 'n' | 'u' | 'i' | 'r' | ' '))
    {
        return Err(format!("E474: :sort {c} is not supported"));
    }
    let has = |c| flags.contains(c);
    let whole = slice(info(a).start, info(b).end);
    let key = |l: usize, text: &str| -> String {
        let Some(re) = &skip else {
            return text.to_owned();
        };
        let i = info(l);
        let hit = d::buffer_search(&re.re, i.start, i.end, 1).and_then(|h| h.into_iter().next());
        match hit.map(|h| re.span(&h)) {
            Some((s, e)) if has('r') => slice(s, e),
            Some((_, e)) => slice(e, i.end),
            None if has('r') => String::new(),
            None => text.to_owned(),
        }
    };
    let mut rows: Vec<(String, Option<i128>, &str)> = whole
        .split('\n')
        .enumerate()
        .map(|(i, text)| {
            let mut k = key(a + i, text);
            if has('i') {
                k = k.to_lowercase();
            }
            let number = has('n').then(|| number(&k)).flatten();
            (k, number, text)
        })
        .collect();
    if has('n') {
        crate::text::sort(&mut rows, |a, b| a.1.cmp(&b.1));
    } else {
        crate::text::sort(&mut rows, |a, b| a.0.cmp(&b.0));
    }
    if reverse {
        rows.reverse();
    }
    if has('u') {
        rows.dedup_by(|b, a| if has('n') { a.1 == b.1 } else { a.0 == b.0 });
    }
    let new = rows.iter().map(|r| r.2).collect::<Vec<_>>().join("\n");
    if new != whole {
        edit(st, vec![(info(a).start, info(b).end, new)], a);
    }
    Ok(())
}

/// The first decimal number in `s`.
fn number(s: &str) -> Option<i128> {
    let start = s.find(|c: char| c.is_ascii_digit())?;
    let end = s[start..]
        .find(|c: char| !c.is_ascii_digit())
        .map_or(s.len(), |n| start + n);
    let n = s[start..end].parse::<i128>().ok()?;
    Some(if s[..start].ends_with('-') { -n } else { n })
}

fn delete_marks(names: &str) {
    let names: Vec<char> = names.chars().filter(|c| *c != ' ').collect();
    let mut i = 0;
    while i < names.len() {
        let from = names[i];
        let to = match (names.get(i + 1), names.get(i + 2)) {
            (Some('-'), Some(&to)) => {
                i += 2;
                to
            }
            _ => from,
        };
        for c in from..=to {
            d::mark_del(&c.to_string(), !c.is_ascii_uppercase());
        }
        i += 1;
    }
}

/// `:b name` or `:b 2`.
fn buffer(arg: &str) -> Result<bool, String> {
    if arg.is_empty() {
        return Ok(true);
    }
    let list: Vec<serde_json::Value> =
        serde_json::from_str(&d::list_buffers_json()).unwrap_or_default();
    let name = |b: &serde_json::Value| {
        let field = |k| b.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
        (field("path"), field("name"))
    };
    let found: Vec<&serde_json::Value> = match arg.parse::<usize>() {
        Ok(n) => n
            .checked_sub(1)
            .and_then(|i| list.get(i))
            .into_iter()
            .collect(),
        Err(_) => list
            .iter()
            .filter(|b| {
                let (path, name) = name(b);
                path.contains(arg) || name.contains(arg)
            })
            .collect(),
    };
    let exact = found.iter().find(|b| name(b).1 == arg);
    match (found.as_slice(), exact) {
        ([], _) => Err(format!("E94: No matching buffer for {arg}")),
        ([one], _) | (_, Some(one)) => {
            if let Some(id) = one.get("doc_id").and_then(serde_json::Value::as_u64) {
                d::switch_buffer(id);
            }
            Ok(true)
        }
        _ => Err(format!("E93: More than one match for {arg}")),
    }
}

/// `:set` with Neovim's names; `false` for one of the editor's own.
fn set(st: &mut St, arg: &str) -> bool {
    let mut all = true;
    for word in arg.split_whitespace() {
        all &= set_one(st, word);
    }
    all && !arg.is_empty()
}

fn set_one(st: &mut St, word: &str) -> bool {
    let (name, value) = match word.split_once(['=', ':']) {
        Some((n, v)) => (n, Some(v)),
        None => (word, None),
    };
    let (name, on, toggle, ask) = if let Some(n) = name.strip_suffix('?') {
        (n, true, false, true)
    } else if let Some(n) = name.strip_suffix('!') {
        (n, true, true, false)
    } else if let Some(n) = name
        .strip_prefix("no")
        .filter(|n| SWITCHES.iter().any(|s| s.contains(n)))
    {
        (n, false, false, false)
    } else {
        (name, true, false, false)
    };
    let get = |option: &str| d::get_option(option).unwrap_or_default();
    let put = |option: &str, value: &str| {
        d::set_option(option, value);
        true
    };
    // A switch of the plugin's own.
    let own = |state: &mut bool| {
        if ask {
            say(&format!("{}{name}", if *state { "" } else { "no" }));
        } else {
            *state = if toggle { !*state } else { on };
        }
        true
    };
    match name {
        "ic" | "ignorecase" => return own(&mut st.ic),
        "scs" | "smartcase" => return own(&mut st.scs),
        "cb" | "clipboard" => {
            match value {
                Some(v) => st.clip = v.contains("unnamedplus"),
                None => say(if st.clip {
                    "clipboard=unnamedplus"
                } else {
                    "clipboard="
                }),
            }
            return true;
        }
        _ => {}
    }
    let switch = |option: &str, yes: &str, no: &str| {
        let is_on = get(option) == yes;
        if ask {
            say(&format!("{}{name}", if is_on { "" } else { "no" }));
            return true;
        }
        put(
            option,
            if if toggle { !is_on } else { on } {
                yes
            } else {
                no
            },
        )
    };
    match (name, value) {
        ("nu" | "number", _) => switch("line-numbers", "absolute", "off"),
        ("rnu" | "relativenumber", _) => switch("line-numbers", "relative", "absolute"),
        ("wrap", _) => switch("soft-wrap", "true", "false"),
        ("cul" | "cursorline", _) => switch("cursor-line", "true", "false"),
        ("list", _) => switch("render-whitespace", "all", "none"),
        ("ai" | "autoindent", _) => switch("auto-indent", "true", "false"),
        ("ts" | "tabstop" | "sw" | "shiftwidth" | "sts" | "softtabstop", Some(v)) => {
            put("tab-width", v)
        }
        ("so" | "scrolloff", Some(v)) => put("scrolloff", v),
        ("cc" | "colorcolumn", Some(v)) => put("color-column", if v.is_empty() { "0" } else { v }),
        ("ft" | "filetype", Some(v)) => {
            d::run_command_after("language", v, None, None);
            true
        }
        ("hls" | "hlsearch", _) => {
            if !on {
                d::run_command("search-clear", "");
            }
            true
        }
        ("et" | "expandtab", _) => {
            say("the editor indents as the file already does; expandtab has no effect");
            true
        }
        _ => false,
    }
}

/// The options that `no` turns off, by their names.
const SWITCHES: &[&[&str]] = &[
    &["nu", "number"],
    &["rnu", "relativenumber"],
    &["wrap"],
    &["cul", "cursorline"],
    &["list"],
    &["ai", "autoindent"],
    &["ic", "ignorecase"],
    &["scs", "smartcase"],
    &["hls", "hlsearch"],
    &["et", "expandtab"],
];

// ---------------------------------------------------------------------------
// :s
// ---------------------------------------------------------------------------

/// `:s`, `:&`, `:&&`. Answers what follows its `|`.
fn substitute<'a>(
    st: &mut St,
    r: &Lines,
    name: &str,
    args: &'a str,
) -> Result<Option<&'a str>, String> {
    let sep = args
        .chars()
        .next()
        .filter(|c| !c.is_alphanumeric() && !matches!(c, ' ' | '\t' | '"' | '|' | '&' | '\\'));
    let (mut sub, rest) = match sep.filter(|_| !name.starts_with('&')) {
        Some(sep) => {
            let (pat, rest) = until(&args[sep.len_utf8()..], sep, true);
            let (with, rest) = until(rest, sep, false);
            if with.starts_with("\\=") {
                return Err("an expression (\\=) is not supported".to_owned());
            }
            let old = st.last_sub.clone().unwrap_or_default();
            let sub = Sub {
                pat,
                with: with_last(&with, &old.with),
                flags: String::new(),
            };
            (sub, rest)
        }
        None => {
            let old = st.last_sub.clone();
            let mut sub = old.ok_or("E35: No previous regular expression")?;
            if name != "&&" {
                sub.flags.clear();
            }
            (sub, args)
        }
    };
    if sub.pat.is_empty() {
        st.searched().ok_or("E35: No previous regular expression")?;
        sub.pat = st.pat.clone();
    }
    let (flags, next) = bar(rest);
    let (letters, count) = match flags.find(|c: char| c.is_ascii_digit()) {
        Some(i) => flags.split_at(i),
        None => (flags, ""),
    };
    for c in letters.chars() {
        match c {
            '&' => {
                sub.flags = st
                    .last_sub
                    .as_ref()
                    .map(|s| s.flags.clone())
                    .unwrap_or_default()
            }
            'g' | 'c' | 'i' | 'I' | 'e' | 'n' => sub.flags.push(c),
            'r' | ' ' | '\t' => {}
            c => return Err(format!("E488: Trailing characters: {c}")),
        }
    }
    let count = match count.trim() {
        "" => None,
        n => Some(
            n.parse::<usize>()
                .ok()
                .filter(|&n| n > 0)
                .ok_or("E488: Trailing characters")?,
        ),
    };
    let (a, b) = counted(r, count);
    st.last_sub = Some(sub.clone());
    apply_sub(st, &sub, &[(a, b)])?;
    Ok(next)
}

/// `with` with each `~` as the last replacement.
fn with_last(with: &str, last: &str) -> String {
    let mut out = String::new();
    let mut chars = with.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                out.push('\\');
                out.extend(chars.next());
            }
            '~' => out.push_str(last),
            c => out.push(c),
        }
    }
    out
}

/// Replaces in the lines of `spans`, sorted.
fn apply_sub(st: &mut St, sub: &Sub, spans: &[(usize, usize)]) -> Done {
    let flag = |c| sub.flags.contains(c);
    let mut pat = sub.pat.clone();
    if flag('i') {
        pat.push_str("\\c");
    } else if flag('I') {
        pat.push_str("\\C");
    }
    let back = st.back;
    let bad = || format!("E486: bad pattern: {pat}");
    let re = st.set_search(&pat, back).ok_or_else(bad)?;
    let total = info(last()).next;
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut lines = 0;
    for &(a, b) in spans {
        let (from, to) = (
            info(a).start,
            if b >= last() { total + 1 } else { info(b).next },
        );
        let hits = d::buffer_search(&re.re, from, to.min(total), MAX_MATCHES).ok_or_else(bad)?;
        // The last line each match was in, and where that match ended.
        let mut on = None;
        let mut past = 0;
        for hit in &hits {
            let (s, mut e) = re.span(hit);
            let Some(i) = d::line_of(s).filter(|i| i.line <= b) else {
                break;
            };
            if !flag('g') && on == Some(i.line) || edits.last().is_some_and(|p| s < p.1) {
                continue;
            }
            // Nothing is found right after a match, and not again at the
            // line's end.
            if s == e && on == Some(i.line) && (s == past || s == i.end) {
                continue;
            }
            past = e;
            // The last line's break stays.
            if i.line == last() && e > i.end {
                e = i.end;
                if s >= e && sub.with.is_empty() {
                    continue;
                }
            }
            if on != Some(i.line) {
                lines += 1;
            }
            on = Some(i.line);
            let group = |n: usize| -> String {
                let g = if n == 0 {
                    Some((s, e))
                } else {
                    re.groups
                        .get(n - 1)
                        .and_then(|&g| hit.get(g).copied().flatten())
                };
                g.map_or_else(String::new, |(s, e)| slice(s, e))
            };
            edits.push((s, e, pattern::expand(&sub.with, &group)));
        }
    }
    if edits.is_empty() {
        return if flag('e') {
            Ok(())
        } else {
            Err(format!("E486: Pattern not found: {}", sub.pat))
        };
    }
    if flag('n') {
        let s = |n| if n == 1 { "" } else { "s" };
        let n = edits.len();
        say(&format!(
            "{n} match{} on {lines} line{}",
            if n == 1 { "" } else { "es" },
            s(lines)
        ));
        return Ok(());
    }
    if flag('c') {
        st.confirm = Some(Confirm {
            all: edits,
            at: 0,
            chosen: Vec::new(),
            stop: None,
        });
        ask(st);
        d::read_key("nvim-next");
        return Ok(());
    }
    replace(st, edits, lines, None);
    Ok(())
}

/// Makes a `:s`'s edits. The cursor is then on the last one's line, or at
/// `stop`.
fn replace(st: &mut St, edits: Vec<(usize, usize, String)>, lines: usize, stop: Option<usize>) {
    let n = edits.len();
    if n == 0 {
        return;
    }
    let first = info(at(edits[0].0).l).start;
    let ends = edits[n - 1].2.rfind('\n').map_or(0, |i| i + 1);
    let change = Change {
        edits,
        land: stop.map_or(Land::In(n - 1, ends), Land::Old),
    };
    remember();
    let offs = commit(vec![change], 0, Some(&[first]), false);
    match stop {
        Some(_) => put_cursor(at(offs[0])),
        None => go_quietly(at(offs[0]).l),
    }
    st.touched(Some(off(primary())));
    if n > 2 {
        say(&format!(
            "{n} substitutions on {lines} line{}",
            if lines == 1 { "" } else { "s" }
        ));
    }
}

/// Shows the match a `:s///c` asks about next, or ends it.
fn ask(st: &mut St) {
    d::overlay_clear(ASKED);
    let Some(c) = &st.confirm else { return };
    let Some((s, e, with)) = c.all.get(c.at) else {
        let Some(c) = st.confirm.take() else { return };
        let mut lines: Vec<usize> = c.chosen.iter().map(|e| at(e.0).l).collect();
        lines.dedup();
        replace(st, c.chosen, lines.len(), c.stop);
        return;
    };
    put_cursor(at(*s));
    d::overlay_add(ASKED, *s, (*e).max(s + 1), "ui.selection.primary");
    let with: String = with.replace('\n', "⏎").chars().take(40).collect();
    say(&format!(
        "replace with {with}? (y)es (n)o (a)ll (l)ast (q)uit"
    ));
}

/// A key for the question; whether there is another one.
pub fn confirm_key(st: &mut St, key: &str) -> bool {
    let Some(c) = &mut st.confirm else {
        return false;
    };
    match key {
        "y" | "l" => {
            c.chosen.push(c.all[c.at].clone());
            c.at = if key == "l" { c.all.len() } else { c.at + 1 };
        }
        "n" => c.at += 1,
        "a" => {
            c.chosen.extend_from_slice(&c.all[c.at..]);
            c.at = c.all.len();
        }
        "q" | "esc" | "C-c" => {
            c.stop = Some(c.all[c.at].0);
            c.at = c.all.len();
        }
        "C-e" | "C-y" => {
            d::run_command(
                if key == "C-e" {
                    "scroll-down"
                } else {
                    "scroll-up"
                },
                "",
            );
        }
        _ => {}
    }
    ask(st);
    st.confirm.is_some()
}

// ---------------------------------------------------------------------------
// :g and :normal
// ---------------------------------------------------------------------------

/// The key that runs `nvim-each` while `:g` and `:normal` visit lines.
pub const EACH_KEY: char = '\u{e000}';

/// A line to visit.
#[derive(Debug)]
enum Visit {
    /// The line of this number then.
    Line(usize),
    /// The line of the tracked range of this number, unless it goes first,
    /// and whether it was empty.
    Marked(usize, bool),
}

/// The lines still to visit, and what to do at each.
#[derive(Debug, Default)]
pub struct Each {
    left: std::collections::VecDeque<Visit>,
    what: String,
    keys: bool,
}

/// `:g/pat/command`, `:v` (`not`).
fn global(st: &mut St, r: &Lines, not: bool, args: &str) -> Done {
    let args = args.strip_prefix('!').unwrap_or(args).trim_start();
    let sep = args.chars().next().filter(|c| !c.is_alphanumeric());
    let sep = sep.ok_or("E148: Regular expression missing from :global")?;
    let (pat, command) = until(&args[sep.len_utf8()..], sep, true);
    let command = command.trim().trim_start_matches(':');
    let re = if pat.is_empty() {
        st.searched()
    } else {
        let back = st.back;
        st.set_search(&pat, back)
    };
    let re = re.ok_or_else(|| format!("E486: Pattern not found: {pat}"))?;
    let (a, b) = if r.given == 0 {
        (0, last())
    } else {
        (r.a, r.b)
    };
    let hits =
        d::buffer_search(&re.re, info(a).start, info(b).next, MAX_MATCHES).unwrap_or_default();
    let mut on: Vec<usize> = hits
        .iter()
        .filter_map(|h| d::line_of(re.span(h).0))
        .map(|i| i.line)
        .filter(|&l| l <= b)
        .collect();
    on.dedup();
    if not {
        let mut k = 0;
        on = (a..=b)
            .filter(|l| {
                while on.get(k).is_some_and(|m| m < l) {
                    k += 1;
                }
                on.get(k) != Some(l)
            })
            .collect();
    }
    if on.is_empty() {
        return Err(format!("E486: Pattern not found: {}", st.pat));
    }
    // The two most used, as one edit.
    let spans = || {
        let mut spans: Vec<(usize, usize)> = Vec::new();
        for &l in &on {
            match spans.last_mut().filter(|s| s.1 + 1 == l) {
                Some(s) => s.1 = l,
                None => spans.push((l, l)),
            }
        }
        spans
    };
    if matches!(command, "d" | "delete" | "d _" | "d_") {
        let n = on.len();
        let text = Region::Lines(on[n - 1], on[n - 1]).text();
        let reg = Reg {
            pieces: vec![text],
            shape: Shape::Lines,
        };
        if !command.ends_with('_') {
            st.store(None, reg, true, true);
        }
        let edits = spans()
            .iter()
            .map(|&(a, b)| line_bytes(a, b))
            .map(|(s, e)| (s, e, String::new()))
            .collect();
        edit(st, edits, (on[n - 1] + 1).saturating_sub(n));
        many(n, "fewer lines");
        return Ok(());
    }
    if let Some(args) = command
        .strip_prefix('s')
        .filter(|a| a.starts_with(|c: char| c.is_ascii_punctuation() && c != '&'))
    {
        let sep = args.chars().next().unwrap_or('/');
        let (inner, rest) = until(&args[sep.len_utf8()..], sep, true);
        let (with, flags) = until(rest, sep, false);
        if !with.starts_with("\\=") && flags.chars().all(|c| "gciIen ".contains(c)) {
            let old = st.last_sub.clone().unwrap_or_default();
            let sub = Sub {
                pat: if inner.is_empty() {
                    st.pat.clone()
                } else {
                    inner
                },
                with: with_last(&with, &old.with),
                // A line without it is no error here.
                flags: format!("{}e", flags.trim()),
            };
            st.last_sub = Some(sub.clone());
            return apply_sub(st, &sub, &spans());
        }
    }
    let what = if command.is_empty() { "p" } else { command };
    let ranges: Vec<(usize, usize)> = on
        .iter()
        .map(|&l| info(l))
        .map(|i| (i.start, i.end))
        .collect();
    d::track_ranges(&ranges);
    let marked = |(i, &(s, e)): (usize, &(usize, usize))| Visit::Marked(i, s == e);
    let lines = ranges.iter().enumerate().map(marked).collect();
    visit(st, lines, what.to_owned(), false);
    Ok(())
}

/// `:normal`, on each line of a range.
fn normal(st: &mut St, r: &Lines, keys: &str) {
    if keys.is_empty() {
        return;
    }
    if r.given == 0 {
        d::run_command_after("feed-keys", &notation(keys), None, None);
        return;
    }
    let lines = (r.a..=r.b).map(Visit::Line).collect();
    visit(st, lines, keys.to_owned(), true);
}

/// What was typed as keys in the editor's notation, then `esc` as the end
/// of a command left half typed.
fn notation(keys: &str) -> String {
    let mut out = String::new();
    for c in keys.chars() {
        match c {
            '<' => out.push_str("<lt>"),
            '>' => out.push_str("<gt>"),
            ' ' => out.push_str("<space>"),
            '-' => out.push_str("<minus>"),
            '\t' => out.push_str("<tab>"),
            '\u{1b}' => out.push_str("<esc>"),
            '\r' | '\n' => out.push_str("<ret>"),
            c => out.push(c),
        }
    }
    out + "<esc>"
}

/// Runs `what` at each of `left` as one undo step: through keys, so
/// commands that end later can.
fn visit(st: &mut St, left: std::collections::VecDeque<Visit>, what: String, keys: bool) {
    remember();
    let what = if what.starts_with("norm") {
        let rest = what.trim_start_matches(|c: char| c.is_ascii_alphabetic() || c == '!');
        (rest.trim_start().to_owned(), true)
    } else {
        (what, keys)
    };
    let n = left.len();
    st.each = Each {
        left,
        what: what.0,
        keys: what.1,
    };
    d::run_command_after("feed-keys", &EACH_KEY.to_string(), Some(n), None);
}

/// The line `:g` marked with number `i`, unless it was deleted or joined
/// to another. An `empty` one may be empty still.
fn marked_line(i: usize, empty: bool) -> Option<usize> {
    let (from, to) = d::tracked_range(i)?;
    let here = at(from);
    (here.c == 0 && (empty || from != to)).then_some(here.l)
}

/// The next line of a `:g` or `:normal`.
pub fn each(st: &mut St) {
    while let Some(next) = st.each.left.pop_front() {
        let l = match next {
            Visit::Line(l) if l <= last() => l,
            Visit::Line(_) => return st.each.left.clear(),
            Visit::Marked(i, empty) => match marked_line(i, empty) {
                Some(l) => l,
                None => continue,
            },
        };
        if st.each.left.is_empty() {
            d::track_ranges(&[]);
        }
        put_cursor(p(l, 0));
        let what = st.each.what.clone();
        if st.each.keys {
            d::run_command_after("feed-keys", &notation(&what), None, None);
        } else {
            let last = st.last_ex.clone();
            run(st, &what);
            st.last_ex = last;
        }
        return;
    }
}
