//! Insert sessions: from the command that starts one to `esc`, undone and
//! repeated as one change.

use flash_wasm_sdk as d;
use flash_wasm_sdk::Selections;

use crate::engine::*;
use crate::text::*;

/// What was typed in a session: after removing `back` bytes before the
/// cursor, `text`, the last `tail` bytes of it after the cursor (closing
/// brackets put there).
#[derive(Clone, Debug, Default)]
pub struct Typed {
    pub text: String,
    back: usize,
    tail: usize,
    /// The indent of the line it was typed on, which its own lines have.
    indent: String,
}

/// A session running.
#[derive(Debug)]
pub struct Insert {
    /// Where the primary cursor started, and the text's length and the
    /// cursors then.
    start: usize,
    len: usize,
    cursors: usize,
    /// The line up to there.
    lead: String,
    how: Session,
}

#[derive(Clone, Copy, Debug)]
pub struct Session {
    pub count: usize,
    /// On a line of its own, with the indent it was given: `o`, `O`, `cc`.
    pub open: bool,
    /// `R`: what is typed takes the place of the text there.
    pub over: bool,
    /// A block insert ends on one cursor.
    pub block: bool,
    /// And at this byte, not where the text was typed.
    pub back: Option<usize>,
}

impl Session {
    pub fn new(count: usize) -> Session {
        Session {
            count,
            open: false,
            over: false,
            block: false,
            back: None,
        }
    }
}

/// The text's length.
fn total() -> usize {
    d::line_at(d::buffer_line_count().saturating_sub(1)).map_or(0, |i| i.next)
}

/// Starts a session after `changes`, which are undone with what is typed:
/// back to the cursors `before`.
pub fn begin(st: &mut St, changes: Vec<Change>, primary: usize, before: &[usize], how: Session) {
    let place = primary.min(before.len() - 1);
    let edits = changes.iter().any(|c| !c.edits.is_empty());
    if edits {
        set_points(before, &[], place);
    }
    d::set_mode(if how.over { "replace" } else { "insert" });
    let offs = commit(changes, primary, None, true);
    if !edits {
        d::set_change_origin(&Selections {
            ranges: before.iter().map(|&o| (o, o, None)).collect(),
            primary: place,
        });
    }
    let start = offs.get(primary).copied().unwrap_or(0);
    let mut distinct = offs;
    sort(&mut distinct, usize::cmp);
    distinct.dedup();
    st.ins = Some(Insert {
        start,
        lead: line(at(start).l)[..at(start).c].to_owned(),
        len: total(),
        cursors: distinct.len(),
        how,
    });
    if let Some(again) = st.again.clone() {
        if let Some(t) = again {
            retype(&t);
        }
        end(st);
    }
}

/// Types what an earlier session did, at every cursor.
fn retype(t: &Typed) {
    let sel = selections();
    let delta = t.text.len() - t.tail.min(t.text.len());
    let changes = sel
        .ranges
        .iter()
        .map(|r| {
            let here = indent(at(r.1).l);
            if here == t.indent || !t.text.contains('\n') {
                return Change::one(r.1.saturating_sub(t.back), r.1, t.text.clone(), delta);
            }
            // New lines are indented as this one.
            let body = |s: &str| s.replace(&format!("\n{}", t.indent), &format!("\n{here}"));
            let (before, after) = (body(&t.text[..delta]), &t.text[delta..]);
            let delta = before.len();
            Change::one(r.1.saturating_sub(t.back), r.1, before + after, delta)
        })
        .collect();
    commit(changes, sel.primary, None, true);
}

/// What the session typed at the primary cursor.
fn typed(ins: &Insert, sel: &Selections) -> Typed {
    let cur = sel.ranges[sel.primary].1;
    let grown = (total() as isize - ins.len as isize) / ins.cursors.max(1) as isize;
    let start = ins.start as isize + grown * sel.primary as isize;
    let moved = cur as isize - start;
    let mut typed = Typed::default();
    // What is left of the line before the start, which some of it may
    // have been deleted from.
    let first = start as usize - ins.lead.len().min(start as usize);
    if cur >= first {
        let now = slice(first, cur);
        let same = ins
            .lead
            .char_indices()
            .zip(now.chars())
            .take_while(|((_, a), b)| a == b)
            .last()
            .map_or(0, |((i, a), _)| i + a.len_utf8());
        typed.back = ins.lead.len() - same;
        let added = cur as isize - (first + same) as isize;
        typed.tail = (grown + typed.back as isize - added).max(0) as usize;
        typed.text = slice(first + same, cur + typed.tail);
    } else {
        typed.back = (-moved) as usize;
        typed.tail = (grown - moved).max(0) as usize;
        typed.text = slice(cur, cur + typed.tail);
    }
    typed.indent = indent(at(start as usize).l);
    typed
}

/// `C-u`: deletes what was typed on this line, else all before the cursor.
pub fn kill(st: &mut St) {
    let sel = selections();
    let cur = sel.ranges[sel.primary].1;
    let started = st.ins.as_ref().map(|i| at(i.start)).filter(|a| {
        let here = at(cur);
        a.l == here.l && a.c < here.c && st.ins.as_ref().is_some_and(|i| i.cursors == 1)
    });
    let Some(from) = started else {
        d::run_command("kill-to-line-start", "");
        return;
    };
    commit(
        vec![Change::one(off(from), cur, String::new(), 0)],
        0,
        None,
        true,
    );
}

/// `esc`: repeats a counted insert, remembers the session for `.`, and
/// puts the cursors back on characters.
pub fn end(st: &mut St) {
    let Some(ins) = st.ins.take() else {
        // Insert mode was entered some other way.
        let sel = selections();
        let offs: Vec<usize> = sel.ranges.iter().map(|r| off(left(at(r.1)))).collect();
        d::set_mode("normal");
        return set_points(&offs, &[], sel.primary);
    };
    let sel = selections();
    let typed = typed(&ins, &sel);
    if ins.how.over {
        overwrite(&typed, &sel);
    } else if ins.how.count > 1 && !typed.text.is_empty() {
        let one = if ins.how.open {
            format!("\n{}{}", indent(at(ins.start).l), typed.text)
        } else {
            typed.text.clone()
        };
        let text = one.repeat(ins.how.count - 1);
        let changes = sel
            .ranges
            .iter()
            .map(|r| Change::one(r.1 + typed.tail, r.1 + typed.tail, text.clone(), text.len()))
            .collect();
        commit(changes, sel.primary, None, true);
    }
    let sel = selections();
    let places: Vec<P> = sel.ranges.iter().map(|r| at(r.1)).collect();
    // A line left with nothing but its automatic indent is emptied.
    let untouched = (ins.how.open && typed.text.is_empty() && typed.back == 0)
        || typed.text.rsplit_once('\n').is_some_and(|(_, l)| blank(l));
    let bare = |a: &P| untouched && a.c > 0 && blank(&line(a.l));
    let mut offs: Vec<usize> = if places.iter().any(bare) {
        let changes = places
            .iter()
            .map(|a| {
                let i = info(a.l);
                if bare(a) {
                    Change::one(i.start, i.end, String::new(), 0)
                } else {
                    Change::stay(*a)
                }
            })
            .collect();
        commit(changes, sel.primary, None, true)
    } else {
        places.iter().map(|&a| off(a)).collect()
    };
    let ended = offs[sel.primary.min(offs.len() - 1)];
    d::set_mode("normal");
    d::mark_set("^", true, ended);
    let typing = typed.text.len() > typed.tail;
    st.touched(Some(if typing { off(left(at(ended))) } else { ended }));
    let mut primary = sel.primary;
    offs = offs.iter().map(|&o| off(left(at(o)))).collect();
    if ins.how.block {
        let here = offs[primary.min(offs.len() - 1)];
        offs = vec![ins.how.back.map_or(here, |to| off(clamp(at(to))))];
        primary = 0;
    }
    set_points(&offs, &[], primary);
    if st.again.is_none()
        && let Some(dot) = &mut st.dot
    {
        dot.typed = Some(typed);
    }
}

/// `R`: what was typed takes the place of as many characters after it.
fn overwrite(typed: &Typed, sel: &Selections) {
    let n = typed.text.chars().filter(|&c| c != '\n').count();
    let changes = sel
        .ranges
        .iter()
        .map(|r| {
            let a = at(r.1);
            let s = line(a.l);
            let end = (0..n).fold(a.c, |c, _| if c < s.len() { next_in(&s, c) } else { c });
            Change::one(off(a), off(p(a.l, end)), String::new(), 0)
        })
        .collect();
    commit(changes, sel.primary, None, true);
}

/// `i`, `a`, `I`, `A`, `gI`, `gi`, `o`, `O`, `R`.
pub fn start(st: &mut St, how: &str, count: usize) {
    let c = cursors();
    let open = matches!(how, "o" | "O");
    let unit = if how == "o" { st.unit() } else { String::new() };
    let changes =
        c.at.iter()
            .map(|&a| match how {
                "a" => Change::stay(next_place(a)),
                "I" => Change::stay(p(a.l, indent(a.l).len())),
                "g I" => Change::stay(p(a.l, 0)),
                "A" => Change::stay(p(a.l, len(a.l))),
                "g i" => Change::stay(mark_offset("^").map_or(a, at)),
                "o" => {
                    let mut lead = indent(a.l);
                    if line(a.l).trim_end().ends_with('{') {
                        lead.push_str(&unit);
                    }
                    let end = info(a.l).end;
                    let n = lead.len() + 1;
                    Change::one(end, end, format!("\n{lead}"), n)
                }
                "O" => {
                    let lead = indent(a.l);
                    let start = info(a.l).start;
                    let n = lead.len();
                    Change::one(start, start, format!("{lead}\n"), n)
                }
                _ => Change::stay(a),
            })
            .collect();
    let session = Session {
        open,
        over: how == "R",
        ..Session::new(count)
    };
    begin(st, changes, c.primary, &c.offs(), session);
}
