//! Normal mode's commands that are neither operators nor motions.

use flash_wasm_sdk as d;

use crate::engine::*;
use crate::insert;
use crate::motion::{Go, How};
use crate::ops::{self, recase, target};
use crate::text::{self, *};
use crate::{ex, multi, visual};

pub fn command(st: &mut St, pend: Pend) {
    let joined = pend.joined();
    let (n, count) = (pend.n(), pend.count());
    let op = |st: &mut St, op: &str, keys: &str| ops::operator(st, op, pend.as_op(op, keys));
    match joined.as_str() {
        "x" | "del" => op(st, "d", "l"),
        "X" => op(st, "d", "h"),
        "D" => op(st, "d", "$"),
        "C" => op(st, "c", "$"),
        "Y" => op(st, "y", "$"),
        "s" if cursors().at.iter().all(|a| len(a.l) == 0) => insert::start(st, "i", 1),
        "s" => op(st, "c", "l"),
        "S" => op(st, "c", "c"),
        "i" | "a" | "I" | "A" | "g I" | "g i" | "o" | "O" | "R" => {
            // What is typed is added when the session ends.
            st.changed(pend, None);
            insert::start(st, &joined, n);
        }
        "p" | "P" | "g p" | "g P" | "] p" | "[ p" | "] P" | "[ P" => paste(st, &joined, pend),
        "J" | "g J" => {
            let c = cursors();
            let changes =
                c.at.iter()
                    .map(|&a| match (a.l + n.max(2) - 1).min(last()) {
                        b if b == a.l => Change::stay(a),
                        b => join(a.l, b, joined == "J"),
                    })
                    .collect();
            finish_edit(st, changes, &c, pend);
        }
        "~" => {
            let c = cursors();
            let changes =
                c.at.iter()
                    .map(|&a| {
                        let s = line(a.l);
                        let e = along(&s, a.c, n);
                        let t = recase(&s[a.c..e], "g ~");
                        let delta = t.len();
                        Change::one(off(a), off(p(a.l, e)), t, delta)
                    })
                    .collect();
            finish_edit(st, changes, &c, pend);
        }
        _ if joined.starts_with("r ") => replace_char(st, pend),
        "C-a" | "C-x" => {
            let by = if joined == "C-a" {
                n as i64
            } else {
                -(n as i64)
            };
            let c = cursors();
            let changes =
                c.at.iter()
                    .map(|&a| match number_at(a) {
                        Some((s, e)) => {
                            let t = add(&line(a.l)[s..e], by);
                            let delta = t.len() - 1;
                            Change::one(off(p(a.l, s)), off(p(a.l, e)), t, delta)
                        }
                        None => Change::stay(a),
                    })
                    .collect();
            finish_edit(st, changes, &c, pend);
        }
        "u" | "C-r" => {
            let many = cursors().at.len();
            let mut began = None;
            for i in 1..=n.min(10_000) {
                if joined == "C-r" && (i == n || i == 10_000) {
                    text::reset();
                    began = d::redo_origin().map(at);
                }
                d::run_command(if joined == "u" { "undo" } else { "redo" }, "");
            }
            text::reset();
            let c = cursors();
            let mut to = c.at[c.primary];
            // Redo goes where the change began too, if that is in or next
            // to the lines it changed.
            if let Some(began) = began.filter(|b| b.l.abs_diff(to.l) <= 1) {
                to = clamp(began);
            }
            // One command's many cursors (a block insert) are not kept.
            if many == 1 && (c.at.len() > 1 || to != c.at[0]) {
                put_cursor(to);
            }
        }
        "U" => say("U (undo a line) is not supported; u undoes"),
        "." => repeat(st, count),
        "v" | "V" | "C-v" | "C-q" => visual::start(st, &joined, n),
        "g v" => visual::reselect(st),
        "g n" | "g N" => visual::select_match(st, joined == "g n"),
        "g h" => visual::start(st, "v", 1),
        _ if joined.starts_with("m ") => set_mark(pend.arg()),
        "q" => stop_recording(st),
        "q =" => {
            st.follow = match count {
                None => !st.follow,
                Some(n) => n == 1,
            };
            say(if st.follow {
                "multicursors follow motions"
            } else {
                "multicursors stay put"
            });
        }
        "q :" | "q /" | "q ?" => {
            say("the command-line window is not supported; up and down go through the history");
        }
        _ if joined.starts_with("q ") => {
            if let Some(c) = pend
                .arg()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '"')
            {
                st.recording = Some(c);
                d::run_command_with("record-macro", "", None, Some(c));
            }
        }
        "@ :" => {
            st.last_macro = Some(':');
            for _ in 0..n {
                let line = st.last_ex.clone();
                ex::run(st, &line);
            }
        }
        "@ @" if st.last_macro == Some(':') => {
            for _ in 0..n {
                let line = st.last_ex.clone();
                ex::run(st, &line);
            }
        }
        _ if joined.starts_with("@ ") => {
            let name = match pend.arg() {
                Some('@') => st.last_macro,
                c => c.map(|c| c.to_ascii_lowercase()),
            };
            if let Some(c) = name {
                st.last_macro = Some(c);
                // After this command: the macro's keys come back here.
                d::run_command_after("replay-macro", "", count, Some(c));
            }
        }
        "&" => {
            ex::run(st, "s");
        }
        "g &" => {
            ex::run(st, "%&&");
        }
        ":" => {
            let range = match count {
                None => String::new(),
                Some(1) => ".".to_owned(),
                Some(n) => format!(".,.+{}", n - 1),
            };
            d::run_command("command-line", &range);
        }
        "/" | "?" => {
            st.back = joined == "?";
            remember();
            d::run_command(if st.back { "search-backward" } else { "search" }, "");
        }
        "esc" | "C-c" => {
            d::run_command("search-clear", "");
            // Cursors that were not placed with Q or zq go.
            if st.follow && !st.here && st.placed.is_empty() && cursors().at.len() > 1 {
                d::run_command("keep-primary", "");
            }
        }
        "Q" => multi::toggle(st, count),
        "g Q" => multi::restore(st),
        "[ C" | "] C" => multi::next(st, joined == "] C", n),
        "g C-a" => multi::count_up(st, n, pend),
        "g ;" | "g ," => {
            if let Some(to) = st.mark('.') {
                remember();
                put_cursor(to);
            }
        }
        "z z" | "z ." => view("align-view-center", joined == "z ."),
        "z t" | "z ret" => view("align-view-top", joined == "z ret"),
        "z b" | "z -" => view("align-view-bottom", joined == "z -"),
        "z h" | "z l" | "z H" | "z L" | "z s" | "z e" => {}
        _ if joined.starts_with("z ") => {
            say("folds and spelling (z…) are not supported by Flash yet");
        }
        "C-d" | "C-u" => {
            let down = joined == "C-d";
            let name = if down {
                "page-cursor-half-down"
            } else {
                "page-cursor-half-up"
            };
            st.core_motion(name, count);
            d::run_command("align-view-center", "");
        }
        "C-f" | "C-b" => {
            st.core_motion(
                if joined == "C-f" {
                    "page-down"
                } else {
                    "page-up"
                },
                count,
            );
        }
        "C-e" | "C-y" => {
            let name = if joined == "C-e" {
                "scroll-down"
            } else {
                "scroll-up"
            };
            d::run_command_with(name, "", count, None);
        }
        "M" => st.core_motion("goto-window-center", None),
        // Lines on screen, unless counted.
        "j" | "down" | "C-n" if count.is_none() => st.core_motion("move-visual-line-down", None),
        "k" | "up" | "C-p" if count.is_none() => st.core_motion("move-visual-line-up", None),
        "g j" => st.core_motion("move-visual-line-down", count),
        "g k" => st.core_motion("move-visual-line-up", count),
        "g a" => {
            if let Some(c) = ch(primary()) {
                let u = u32::from(c);
                say(&format!("<{c}> {u}, Hex {u:x}, Oct {u:o}"));
            }
        }
        "C-g" | "g C-g" => {
            let a = primary();
            let info = buffer_info();
            let name = info.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let total = last() + 1;
            let percent = (a.l + 1) * 100 / total;
            say(&format!(
                "\"{name}\" line {} of {total} --{percent}%-- col {}",
                a.l + 1,
                vcol(a) + 1
            ));
        }
        "Z Z" => {
            ex::run(st, "x");
        }
        "Z Q" => {
            ex::run(st, "q!");
        }
        _ => {
            let mut f = |st: &mut St, at: P, goal: Option<usize>| -> Option<Go> {
                let how = How {
                    count,
                    op: None,
                    visual: false,
                    goal,
                };
                target(st, &pend, at, how)
            };
            let moved = st.move_cursors(&mut f);
            if !moved {
                fail();
            } else if matches!(joined.as_str(), "n" | "N") {
                d::run_command("align-view-center", "");
            }
        }
    }
}

/// The column `n` characters after `c`, at most the line's end.
fn along(s: &str, c: usize, n: usize) -> usize {
    (0..n).fold(c, |c, _| if c < s.len() { next_in(s, c) } else { c })
}

pub fn view(name: &str, to_text: bool) {
    if to_text {
        let a = primary();
        put_cursor(p(a.l, nonblank(a.l)));
    }
    d::run_command(name, "");
}

pub fn set_mark(name: Option<char>) {
    let here = off(primary());
    match name {
        Some('`' | '\'') => d::mark_set("'", true, here),
        Some(c @ ('a'..='z' | '[' | ']' | '<' | '>')) => d::mark_set(&c.to_string(), true, here),
        Some(c @ 'A'..='Z') => d::mark_set(&c.to_string(), false, here),
        _ => false,
    };
}

/// `q` while recording. An upper case register was recorded apart, and is
/// added to the lower case one.
fn stop_recording(st: &mut St) {
    let reg = st.recording.take();
    d::run_command("record-macro", "");
    if let Some(c) = reg.filter(char::is_ascii_uppercase) {
        let low = c.to_ascii_lowercase();
        let keys = |c| d::get_register(c).unwrap_or_default();
        d::set_register(low, &format!("{}{}", keys(low), keys(c)));
    }
}

fn replace_char(st: &mut St, pend: Pend) {
    let Some(with) = pend.arg() else { return };
    let n = pend.n();
    let c = cursors();
    let changes: Vec<Change> =
        c.at.iter()
            .map(|&a| {
                let s = line(a.l);
                // Fewer characters than asked for: nothing.
                if s[a.c..].chars().count() < n {
                    return Change::stay(a);
                }
                let end = off(p(a.l, along(&s, a.c, n)));
                if with == '\n' {
                    let t = format!("\n{}", indent(a.l));
                    let delta = t.len() - usize::from(t.len() > 1);
                    return Change::one(off(a), end, t, delta);
                }
                let t = with.to_string().repeat(n);
                let delta = t.len() - with.len_utf8();
                Change::one(off(a), end, t, delta)
            })
            .collect();
    finish_edit(st, changes, &c, pend);
}

/// Lines `a..=b` as one; `space`: blanks between them become one space.
pub fn join(a: usize, b: usize, space: bool) -> Change {
    let mut out = line(a).to_string();
    let mut at = out.len();
    for l in a + 1..=b {
        let s = line(l);
        at = out.len();
        if !space {
            out.push_str(&s);
            continue;
        }
        let t = s.trim_start_matches([' ', '\t']);
        let apart = !t.is_empty() && !t.starts_with(')');
        if apart && !out.is_empty() && !out.ends_with([' ', '\t']) {
            out.push(' ');
        }
        out.push_str(t);
    }
    Change::one(info(a).start, info(b).end, out, at)
}

/// The columns of the number at `a`, or the first one after it on its
/// line.
pub fn number_at(a: P) -> Option<(usize, usize)> {
    number_in(&line(a.l), a.c)
}

/// The columns of the number at `c` of `s`, or the first one after it.
pub fn number_in(s: &str, c: usize) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let hex = |i: usize| b.get(i).is_some_and(u8::is_ascii_hexdigit);
    let is_0x = |i: usize| b.get(i) == Some(&b'0') && matches!(b.get(i + 1), Some(b'x' | b'X'));
    // From the start of the number the cursor is in.
    let mut h = c;
    while h > 0 && hex(h - 1) {
        h -= 1;
    }
    let mut i = c;
    if h >= 2 && is_0x(h - 2) && hex(h) {
        i = h - 2;
    } else {
        while digit(i) && i > 0 && digit(i - 1) {
            i -= 1;
        }
        while i < b.len() && !digit(i) {
            i += 1;
        }
    }
    if i >= b.len() {
        return None;
    }
    let mut e = i;
    if is_0x(i) && hex(i + 2) {
        e = i + 2;
        while hex(e) {
            e += 1;
        }
        return Some((i, e));
    }
    while digit(e) {
        e += 1;
    }
    Some((if i > 0 && b[i - 1] == b'-' { i - 1 } else { i }, e))
}

/// The number `text` plus `by`, written alike.
pub fn add(text: &str, by: i64) -> String {
    if let Some(digits) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        let n = u64::from_str_radix(digits, 16)
            .unwrap_or(0)
            .wrapping_add(by as u64);
        let w = digits.len();
        let head = &text[..2];
        return if digits.contains(|c: char| c.is_ascii_uppercase()) {
            format!("{head}{n:0w$X}")
        } else {
            format!("{head}{n:0w$x}")
        };
    }
    let n = text.parse::<i128>().unwrap_or(0) + i128::from(by);
    let digits = text.trim_start_matches('-');
    if digits.len() > 1 && digits.starts_with('0') {
        let w = digits.len();
        return format!("{}{:0w$}", if n < 0 { "-" } else { "" }, n.abs());
    }
    n.to_string()
}

/// `p`, `P`, `gp`, `gP`, `]p`, `[p`.
fn paste(st: &mut St, how: &str, pend: Pend) {
    let reg = st
        .read(pend.reg)
        .filter(|r| r.pieces.iter().any(|p| !p.is_empty()));
    let Some(reg) = reg else {
        say(&format!(
            "E353: Nothing in register {}",
            pend.reg.unwrap_or('"')
        ));
        return;
    };
    let n = pend.n();
    let c = cursors();
    let past = how.starts_with('g');
    let above = how.ends_with('P') || how == "[ p";
    let changes: Vec<Change> =
        c.at.iter()
            .enumerate()
            .map(|(i, &a)| {
                let text = piece(&reg, i, c.at.len());
                match reg.shape {
                    Shape::Lines => {
                        let text = if how.starts_with(['[', ']']) {
                            with_indent(&text, &indent(a.l))
                        } else {
                            text
                        };
                        paste_lines(text.repeat(n), a.l, above, past)
                    }
                    Shape::Chars => {
                        let to = off(if above { a } else { next_place(a) });
                        let many = text.contains('\n');
                        let text = text.repeat(n);
                        let land = match (past, many) {
                            (true, _) => text.len(),
                            (_, true) => 0,
                            _ => last_char(&text),
                        };
                        Change::one(to, to, text, land)
                    }
                    Shape::Block => paste_block(&text, a, above, n, past),
                }
            })
            .collect();
    let size = changes[c.primary].edits.first().map_or(0, |e| e.2.len());
    let offs = commit(changes, c.primary, Some(&c.offs()), false);
    let offs: Vec<usize> = offs
        .iter()
        .map(|&o| match (reg.shape, past) {
            (Shape::Lines, false) => {
                let l = at(o).l;
                off(p(l, nonblank(l)))
            }
            _ => off(clamp(at(o))),
        })
        .collect();
    let here = offs[c.primary.min(offs.len() - 1)];
    d::mark_set("[", true, here);
    d::mark_set("]", true, (here + size).saturating_sub(1));
    set_points(&offs, &[], c.primary);
    st.touched(Some(here));
    st.changed(pend, None);
}

fn paste_lines(mut text: String, l: usize, above: bool, past: bool) -> Change {
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let i = info(l);
    let len = text.len();
    let land = |at: usize| if past { at + len } else { at };
    if above {
        return Change::one(i.start, i.start, text, land(0));
    }
    if i.next == i.end {
        // The last line, with no line break after it.
        text.pop();
        return Change::one(i.end, i.end, format!("\n{text}"), land(1).min(len));
    }
    Change::one(i.next, i.next, text, land(0))
}

pub fn last_char(t: &str) -> usize {
    t.len() - t.chars().next_back().map_or(0, char::len_utf8)
}

/// `text`'s lines moved to the indentation `want`.
fn with_indent(text: &str, want: &str) -> String {
    let lead = |s: &str| s.len() - s.trim_start_matches([' ', '\t']).len();
    let have = text.lines().next().map_or(0, lead);
    text.lines()
        .map(|l| match l.trim().is_empty() {
            true => "\n".to_owned(),
            false => format!("{want}{}\n", &l[lead(l).min(have)..]),
        })
        .collect()
}

/// Puts a block's rows on the lines from `a`, adding lines and blanks
/// where the text is short.
fn paste_block(text: &str, a: P, above: bool, n: usize, past: bool) -> Change {
    let rows: Vec<&str> = text.split('\n').collect();
    let chars = |r: &str| r.chars().count();
    let width = rows.iter().map(|r| chars(r)).max().unwrap_or(0);
    let want = vcol(if above { a } else { next_place(a) });
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut extra = String::new();
    for (i, row) in rows.iter().enumerate() {
        let padded = format!("{row}{}", " ".repeat(width - chars(row)));
        let l = a.l + i;
        // Nothing after it on its line: no blanks after it either.
        let ends = l > last() || col_at(l, want) == len(l);
        let body = if ends {
            format!("{}{row}", padded.repeat(n - 1))
        } else {
            padded.repeat(n)
        };
        if l > last() {
            extra.push_str(&format!("\n{}{body}", " ".repeat(want)));
            continue;
        }
        let to = p(l, col_at(l, want));
        let short = if ends {
            want.saturating_sub(vcol(to))
        } else {
            0
        };
        edits.push((off(to), off(to), format!("{}{body}", " ".repeat(short))));
    }
    if !extra.is_empty() {
        let end = info(last()).end;
        match edits.last_mut().filter(|e| e.0 == end) {
            Some(e) => e.2.push_str(&extra),
            None => edits.push((end, end, extra)),
        }
    }
    let land = if past { edits[0].2.len() } else { 0 };
    Change {
        edits,
        land: Land::In(0, land),
    }
}

/// `.`
fn repeat(st: &mut St, count: Option<usize>) {
    let Some(mut dot) = st.dot.clone() else {
        return;
    };
    if count.is_some() {
        dot.pend.n1 = count;
        dot.pend.n2 = None;
    }
    // `"1p` goes on through the numbered registers.
    if let Some(r @ '1'..='8') = dot.pend.reg {
        dot.pend.reg = Some((r as u8 + 1) as char);
    }
    st.again = Some(dot.typed.clone());
    match dot.extent {
        Some(extent) => match dot.path.clone().filter(|_| count.is_none()) {
            Some(path) => visual::replay(st, &path, dot.pend.clone()),
            None => visual::repeat(st, dot.pend.clone(), extent),
        },
        None => exec(st, dot.pend.clone()),
    }
    st.again = None;
    st.dot = Some(dot);
}
