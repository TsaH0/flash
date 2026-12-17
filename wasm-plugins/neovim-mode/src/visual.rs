//! Visual mode by characters, lines and blocks, and the commands that act
//! on what it selects.
//!
//! The editor's own selection shows the first; for the other two it is
//! only the cursor, and an overlay shows what is selected.

use flash_wasm_sdk as d;
use flash_wasm_sdk::Selections;

use crate::engine::*;
use crate::insert::{self, Session};
use crate::motion::{self, END, How};
use crate::object::Obj;
use crate::ops::{
    self, Region, block, corner, find_object, match_near, surround_add, syntax_object, target,
};
use crate::text::{self, *};
use crate::{multi, normal};

#[derive(Debug)]
pub struct Visual {
    pub kind: Shape,
    /// Each selection's fixed end, for the line and block modes.
    anchors: Vec<P>,
    /// A block to each line's end (`$`).
    dollar: bool,
}

impl Visual {
    pub fn chars() -> Visual {
        Visual {
            kind: Shape::Chars,
            anchors: Vec::new(),
            dollar: false,
        }
    }
}

/// What `gv` selects again: each one's fixed end and cursor, as bytes.
#[derive(Clone, Debug)]
pub struct LastVisual {
    pub kind: Shape,
    pub ranges: Vec<(usize, usize)>,
    /// The only one's columns: its lines are kept by marks.
    pub cols: (usize, usize),
    pub dollar: bool,
}

/// The marks that show the line and block modes' selections.
pub const OVERLAY: &str = "nvim-visual";

/// Rows of a block that are shown; more would not fit any screen.
const SHOWN: usize = 1000;

/// A selection's fixed end and cursor.
type Pair = (P, P);

/// Where an editor range's fixed end and cursor are: on the characters at
/// its ends.
fn ends(&(a, h, _): &flash_wasm_sdk::SelRange) -> Pair {
    let before = |o: usize| {
        let i = d::line_of(o).unwrap_or(flash_wasm_sdk::LineInfo {
            line: 0,
            start: 0,
            end: 0,
            next: 0,
        });
        if o > 0 && i.start == o {
            let l = i.line - 1;
            return p(l, len(l));
        }
        left(at(o))
    };
    match h.cmp(&a) {
        std::cmp::Ordering::Greater => (at(a), before(h)),
        std::cmp::Ordering::Less => (before(a), at(h)),
        std::cmp::Ordering::Equal => (at(a), at(h)),
    }
}

/// The selections, and their cursors.
pub fn pairs(st: &St) -> (Vec<Pair>, Curs) {
    let sel = selections();
    let pairs: Vec<Pair> = match &st.vis {
        Some(v) if v.kind != Shape::Chars => sel
            .ranges
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let cur = at(r.0.min(r.1));
                (v.anchors.get(i).copied().unwrap_or(cur), cur)
            })
            .collect(),
        _ => sel.ranges.iter().map(ends).collect(),
    };
    let c = Curs {
        at: pairs.iter().map(|p| p.1).collect(),
        goals: sel.ranges.iter().map(|r| r.2).collect(),
        primary: sel.primary,
    };
    (pairs, c)
}

/// Selects `pairs` in the visual mode `kind`.
pub fn show(
    st: &mut St,
    kind: Shape,
    pairs: &[Pair],
    goals: &[Option<usize>],
    primary: usize,
    dollar: bool,
) {
    let mode = match kind {
        Shape::Chars => "extend",
        Shape::Lines => "visual-line",
        Shape::Block => "visual-block",
    };
    if d::get_mode() != mode {
        d::set_mode(mode);
    }
    d::overlay_clear(OVERLAY);
    let first = |i: usize| pairs[i].0.min(pairs[i].1);
    let order = order(pairs.len(), &|a, b| first(a).cmp(&first(b)));
    let after = |at: P| {
        if at.c >= len(at.l) {
            info(at.l).next
        } else {
            off(next(at))
        }
    };
    d::set_selections(&Selections {
        ranges: order
            .iter()
            .map(|&i| {
                let (a, c) = pairs[i];
                let goal = goals.get(i).copied().flatten();
                match kind {
                    Shape::Chars if c >= a => (off(a), after(c), goal),
                    Shape::Chars => (after(a), off(c), goal),
                    _ => (off(c), off(c), goal),
                }
            })
            .collect(),
        primary: order.iter().position(|&i| i == primary).unwrap_or(0),
    });
    for (i, &(a, c)) in pairs.iter().enumerate() {
        match region(kind, dollar, (a, c), goals.get(i).copied().flatten()) {
            Region::Lines(s, e) => {
                d::overlay_add(OVERLAY, info(s).start, info(e).next, "ui.selection.primary");
            }
            Region::Block(rows) => {
                // The rows nearest the cursor.
                let from = if c.l >= a.l {
                    rows.len().saturating_sub(SHOWN)
                } else {
                    0
                };
                for &(l, s, e) in rows[from..].iter().take(SHOWN).filter(|r| r.2 > r.1) {
                    let (s, e) = (off(p(l, s)), off(p(l, e)));
                    d::overlay_add(OVERLAY, s, e, "ui.selection.primary");
                }
            }
            Region::Chars(..) => {}
        }
    }
    st.vis = Some(Visual {
        kind,
        anchors: order.iter().map(|&i| pairs[i].0).collect(),
        dollar,
    });
}

/// What a selection covers.
fn region(kind: Shape, dollar: bool, (a, c): Pair, goal: Option<usize>) -> Region {
    let (s, e) = (a.min(c), a.max(c));
    match kind {
        Shape::Lines => Region::Lines(s.l, e.l),
        Shape::Block => block(a, c, dollar, goal),
        // On the line break: it too, unless it ends the text.
        Shape::Chars if e.c >= len(e.l) && e.l < last() => Region::Chars(s, p(e.l, len(e.l) + 1)),
        Shape::Chars => Region::Chars(s, next_place(e)),
    }
}

/// The regions selected now, with the cursors and the mode.
pub fn regions(st: &St) -> Option<(Vec<Region>, Vec<Pair>, Curs, Shape)> {
    let v = st.vis.as_ref()?;
    let (pairs, c) = pairs(st);
    let regions = pairs
        .iter()
        .zip(&c.goals)
        .map(|(&p, &goal)| region(v.kind, v.dollar, p, goal))
        .collect();
    Some((regions, pairs, c, v.kind))
}

/// Back to normal mode, the selection kept for `gv`.
pub fn leave(st: &mut St, pairs: &[Pair]) {
    let Some(v) = st.vis.take() else { return };
    keep(st, v.kind, v.dollar, pairs);
    d::overlay_clear(OVERLAY);
    d::set_mode("normal");
}

fn keep(st: &mut St, kind: Shape, dollar: bool, pairs: &[Pair]) {
    st.selected(LastVisual {
        kind,
        ranges: pairs.iter().map(|&(a, c)| (off(a), off(c))).collect(),
        cols: pairs.first().map_or((0, 0), |p| (p.0.c, p.1.c)),
        dollar,
    });
    if let Some(&(a, c)) = pairs.first() {
        let (mut s, mut e) = (a.min(c), a.max(c));
        if kind == Shape::Lines {
            s.c = 0;
            e.c = len(e.l);
        }
        d::mark_set("<", true, off(s));
        d::mark_set(">", true, off(e));
        d::mark_set("visual-anchor", true, off(a));
        d::mark_set("visual-cursor", true, off(c));
    }
}

/// `v`, `V`, `C-v`; a count selects that many characters or lines.
pub fn start(st: &mut St, key: &str, n: usize) {
    st.path = Some(vec![Pend {
        n1: Some(n),
        keys: vec![key.to_owned()],
        ..Pend::default()
    }]);
    let kind = kind_of(key);
    let c = cursors();
    let pairs: Vec<Pair> =
        c.at.iter()
            .map(|&a| {
                if kind == Shape::Lines {
                    return (a, p((a.l + n - 1).min(last()), a.c));
                }
                let s = line(a.l);
                let to = (1..n).fold(a.c, |c, _| next_in(&s, c));
                (a, clamp(p(a.l, to)))
            })
            .collect();
    show(st, kind, &pairs, &c.goals, c.primary, false);
}

fn kind_of(key: &str) -> Shape {
    match key {
        "v" => Shape::Chars,
        "V" => Shape::Lines,
        _ => Shape::Block,
    }
}

/// `gv`
pub fn reselect(st: &mut St) {
    st.path = None;
    let Some(v) = st.last_selected() else { return };
    let primary = cursors().primary;
    // One selection is kept by marks, which follow edits.
    let pairs: Vec<Pair> = if v.ranges.len() > 1 {
        v.ranges.iter().map(|&(a, c)| (at(a), at(c))).collect()
    } else {
        let Some(pair) = marked(&v) else { return };
        vec![pair]
    };
    let goals = vec![v.dollar.then_some(END); pairs.len()];
    let primary = primary.min(pairs.len() - 1);
    show(st, v.kind, &pairs, &goals, primary, v.dollar);
}

/// The only selection's ends now.
fn marked(v: &LastVisual) -> Option<Pair> {
    let (a, c) = mark_offset("visual-anchor").zip(mark_offset("visual-cursor"))?;
    Some((clamp(p(at(a).l, v.cols.0)), clamp(p(at(c).l, v.cols.1))))
}

impl St {
    /// Remembers what was selected, for `gv` in this buffer.
    pub fn selected(&mut self, what: LastVisual) {
        if let Some(id) = doc_id() {
            self.last_vis.insert(id, what);
        }
    }

    fn last_selected(&self) -> Option<LastVisual> {
        self.last_vis.get(&doc_id()?).cloned()
    }
}

/// `gn`, `gN`: selects the match here or the next one, from the fixed end
/// of the selection if there is one.
pub fn select_match(st: &mut St, fwd: bool) {
    if st.vis.is_none() {
        st.path = Some(vec![Pend {
            keys: vec!["g".to_owned(), if fwd { "n" } else { "N" }.to_owned()],
            ..Pend::default()
        }]);
    }
    let Some(re) = st.searched() else { return };
    let (anchor, from) = match &st.vis {
        Some(_) => {
            let (pairs, c) = pairs(st);
            (Some(pairs[c.primary].0), pairs[c.primary].1)
        }
        None => (None, primary()),
    };
    if let Some((s, e)) = match_near(&re, from, fwd) {
        let end = left(at(e));
        show(
            st,
            Shape::Chars,
            &[(anchor.unwrap_or(at(s)), end)],
            &[],
            0,
            false,
        );
    }
}

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

pub fn command(st: &mut St, pend: Pend) {
    let before = st.path.take();
    let joined = pend.joined();
    // Scrolling and `gv` are not run again.
    let again = !matches!(
        joined.as_str(),
        "*" | "#"
            | "g v"
            | "ret"
            | "M"
            | "H"
            | "L"
            | "S"
            | "C-d"
            | "C-u"
            | "C-f"
            | "C-b"
            | "C-e"
            | "C-y"
    );
    st.path = before.clone();
    let step = pend.clone();
    if pend.input.is_none() && matches!(joined.as_str(), "/" | "?") {
        // It comes back with the pattern.
        return select(st, pend);
    }
    select(st, pend);
    // Still selecting: that was a motion.
    if st.vis.is_some() && st.again.is_none() && st.path.is_some() {
        st.path = before.filter(|_| again).map(|mut path| {
            path.push(step);
            path
        });
    }
}

/// `.` for a visual command: selects as `path` did from each cursor, and
/// runs it.
pub fn replay(st: &mut St, path: &[Pend], pend: Pend) {
    for (i, step) in path.iter().enumerate() {
        st.missed = false;
        match (i, step.joined().as_str()) {
            (0, "g n" | "g N") => select_match(st, step.keys[1] == "n"),
            (0, key) => start(st, key, step.n()),
            _ => select(st, step.clone()),
        }
        if st.missed || st.vis.is_none() {
            if st.vis.is_some() {
                let (pairs, c) = pairs(st);
                exit(st, &pairs, &c);
            }
            return;
        }
    }
    select(st, pend);
    if st.vis.is_some() {
        // `>` keeps what it shifted selected, to shift it on.
        let (pairs, c) = pairs(st);
        leave(st, &pairs);
        set_points(&c.offs(), &c.goals, c.primary);
    }
}

fn select(st: &mut St, pend: Pend) {
    let (pairs, c) = pairs(st);
    let (kind, dollar) = st
        .vis
        .as_ref()
        .map_or((Shape::Chars, false), |v| (v.kind, v.dollar));
    let joined = pend.joined();
    match joined.as_str() {
        "esc" | "C-c" => return exit(st, &pairs, &c),
        "v" | "V" | "C-v" | "C-q" => {
            let want = kind_of(&joined);
            if want == kind {
                return exit(st, &pairs, &c);
            }
            return show(st, want, &pairs, &c.goals, c.primary, dollar);
        }
        "o" | "O" => {
            let corners = joined == "O" && kind == Shape::Block;
            let pairs: Vec<Pair> = pairs
                .iter()
                .map(|&(a, b)| {
                    if !corners {
                        return (b, a);
                    }
                    let place = |l: usize, v: usize| clamp(p(l, col_at(l, v)));
                    (place(a.l, vcol(b)), place(b.l, vcol(a)))
                })
                .collect();
            return show(st, kind, &pairs, &[], c.primary, dollar);
        }
        ":" => {
            leave(st, &pairs);
            let (a, b) = pairs[c.primary];
            put_cursor(a.min(b));
            d::run_command("command-line", "'<,'>");
            return;
        }
        "/" | "?" if pend.input.is_none() => return ops::ask_pattern(st, &joined, pend),
        "g v" => {
            let old = st.last_selected().map(|v| (marked(&v), v));
            keep(st, kind, dollar, &pairs);
            if let Some((one, v)) = old {
                let pairs: Vec<Pair> = match one.filter(|_| v.ranges.len() == 1) {
                    Some(pair) => vec![pair],
                    None => v.ranges.iter().map(|&(a, b)| (at(a), at(b))).collect(),
                };
                show(st, v.kind, &pairs, &[], 0, v.dollar);
            }
            return;
        }
        "ret" => {
            d::run_command("extend-to-word", "");
            return;
        }
        "g n" | "g N" => return select_match(st, joined == "g n"),
        "Q" => {
            // A cursor in every line, in the cursor's column.
            leave(st, &pairs);
            let (a, b) = pairs[c.primary];
            let want = vcol(b);
            let places = (a.l.min(b.l)..=a.l.max(b.l))
                .map(|l| clamp(p(l, col_at(l, want))))
                .collect();
            return multi::put(st, places, b, true);
        }
        "j" | "down" if kind != Shape::Block && pend.count().is_none() => {
            return with_editor(st, "extend-visual-line-down", None);
        }
        "k" | "up" if kind != Shape::Block && pend.count().is_none() => {
            return with_editor(st, "extend-visual-line-up", None);
        }
        "g j" => return with_editor(st, "extend-visual-line-down", pend.count()),
        "g k" => return with_editor(st, "extend-visual-line-up", pend.count()),
        "C-d" => return with_editor(st, "page-cursor-half-down", pend.count()),
        "C-u" => return with_editor(st, "page-cursor-half-up", pend.count()),
        "C-f" => return with_editor(st, "page-down", pend.count()),
        "C-b" => return with_editor(st, "page-up", pend.count()),
        "M" => return with_editor(st, "goto-window-center", None),
        "C-e" | "C-y" => {
            let name = if joined == "C-e" {
                "scroll-down"
            } else {
                "scroll-up"
            };
            d::run_command_with(name, "", pend.count(), None);
            return;
        }
        "z z" | "z ." => return normal::view("align-view-center", false),
        "z t" => return normal::view("align-view-top", false),
        "z b" => return normal::view("align-view-bottom", false),
        "*" | "#" => return search_selected(st, joined == "*", pend.n()),
        _ => {}
    }
    if matches!(pend.keys[0].as_str(), "i" | "a") {
        return grow_object(st, &pend, kind, &pairs, &c);
    }
    if act(st, &pend, kind, dollar, &pairs, &c) {
        return;
    }
    let mut goals = c.goals.clone();
    let mut moved = pairs;
    let mut to_end = dollar;
    for (pair, goal) in moved.iter_mut().zip(&mut goals) {
        let how = How {
            count: pend.count(),
            op: None,
            visual: true,
            goal: *goal,
        };
        if let Some(g) = target(st, &pend, pair.1, how) {
            pair.1 = g.to;
            *goal = g.goal;
            to_end = g.goal == Some(END);
        } else {
            st.missed = true;
        }
    }
    show(st, kind, &moved, &goals, c.primary, to_end);
}

fn exit(st: &mut St, pairs: &[Pair], c: &Curs) {
    leave(st, pairs);
    let offs: Vec<usize> = pairs.iter().map(|p| off(clamp(p.1))).collect();
    set_points(&offs, &c.goals, c.primary);
}

/// Moves the selections' cursors with the editor's own motion `name`.
fn with_editor(st: &mut St, name: &str, count: Option<usize>) {
    let (old, c) = pairs(st);
    let Some((kind, dollar)) = st.vis.as_ref().map(|v| (v.kind, v.dollar)) else {
        return;
    };
    set_points(&c.offs(), &c.goals, c.primary);
    d::run_command_with(name, "", count, None);
    text::reset();
    let sel = selections();
    if sel.ranges.len() != old.len() {
        // Cursors met.
        let (a, b) = (old[c.primary].0, ends(&sel.ranges[sel.primary]).1);
        return show(st, kind, &[(a, b)], &[], 0, dollar);
    }
    // Not on the empty line after the last line break.
    let moved: Vec<Pair> = old
        .iter()
        .zip(&sel.ranges)
        .zip(&c.goals)
        .map(|((p, r), &goal)| {
            let to = past_last(p.1, goal, r.1).unwrap_or_else(|| ends(r).1);
            (p.0, to)
        })
        .collect();
    st.missed = moved == old;
    let goals: Vec<Option<usize>> = sel.ranges.iter().map(|r| r.2).collect();
    show(st, kind, &moved, &goals, c.primary, dollar);
}

/// `*` and `#`: the selected text's next place, not the word's.
fn search_selected(st: &mut St, fwd: bool, n: usize) {
    let Some((regions, pairs, c, _)) = regions(st) else {
        return;
    };
    let text = regions[c.primary].text();
    leave(st, &pairs);
    let start = regions[c.primary].start();
    put_cursor(start);
    let literal = text.replace('\\', "\\\\").replace('\n', "\\n");
    if let Some(re) = st.set_search(&format!("\\V{literal}"), !fwd)
        && let Some((s, _)) = motion::search(&re, off(start), fwd, n, false)
    {
        remember();
        put_cursor(at(s));
    }
}

/// `iw`, `a"`, …: selects the object, or grows over the next one.
fn grow_object(st: &mut St, pend: &Pend, kind: Shape, pairs: &[Pair], c: &Curs) {
    if syntax_object(st, &pend.keys, pend) {
        return;
    }
    let (which, n) = (pend.keys[1].as_str(), pend.n());
    // These go on to the next one; the others to the one around.
    let runs_on = matches!(which, "w" | "W" | "p" | "s");
    let mut kind = kind;
    let moved: Vec<Pair> = pairs
        .iter()
        .map(|&(a, b)| {
            let wide = if which == "p" { b.l > a.l } else { b > a };
            let from = match wide && runs_on {
                true if which == "p" => p((b.l + 1).min(last()), 0),
                true => {
                    let mut n = b;
                    if inc(&mut n) == 2 {
                        inc(&mut n);
                    }
                    n
                }
                false => b,
            };
            let mut found = find_object(&pend.keys, from, n);
            if let Some(Obj::Chars(s, e)) = found
                && wide
                && !runs_on
                && s >= a
                && e <= next_place(b)
            {
                // Selected already.
                found = find_object(&pend.keys, from, n + 1)
                    .filter(|o| matches!(o, Obj::Chars(s, e) if *s > b || (*s <= a && *e > b)));
            }
            if let (Some(Obj::Lines(s, e)), "B") = (found, which) {
                found = Some(Obj::Chars(p(s, 0), p(e + 1, 0)));
            }
            match found {
                Some(Obj::Chars(s, e)) if s < e => {
                    if kind == Shape::Lines && !(wide && runs_on) {
                        kind = Shape::Chars;
                    }
                    let last = match e.c {
                        0 if e.l > s.l && which == "s" => clamp(p(e.l - 1, len(e.l - 1))),
                        0 if e.l > s.l => p(e.l - 1, len(e.l - 1)),
                        _ => left(e),
                    };
                    (if wide && runs_on { a } else { s }, last)
                }
                Some(Obj::Lines(s, e)) => {
                    if kind == Shape::Chars {
                        kind = Shape::Lines;
                    }
                    (if wide && runs_on { a } else { p(s, 0) }, p(e, 0))
                }
                _ => (a, b),
            }
        })
        .collect();
    show(st, kind, &moved, &[], c.primary, false);
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// `.` for a visual command: on as much text as it had, from each cursor.
pub fn repeat(st: &mut St, pend: Pend, extent: Extent) {
    let c = cursors();
    let pairs: Vec<Pair> =
        c.at.iter()
            .map(|&a| {
                let l = (a.l + extent.lines - 1).min(last());
                let from = match extent.kind {
                    Shape::Chars if extent.lines > 1 => 0,
                    _ => vcol(a),
                };
                (a, clamp(p(l, col_at(l, from + extent.cols - 1))))
            })
            .collect();
    act(st, &pend, extent.kind, extent.dollar, &pairs, &c);
}

/// Runs the command `pend` on the selections `pairs`. Whether it is one.
fn act(st: &mut St, pend: &Pend, kind: Shape, dollar: bool, pairs: &[Pair], c: &Curs) -> bool {
    let joined = pend.joined();
    let is_block = kind == Shape::Block;
    let lines = if is_block { kind } else { Shape::Lines };
    // Upper case letters take whole lines, or a block to its lines' ends.
    let (kind, op) = match joined.as_str() {
        "d" | "x" | "del" => (kind, "d"),
        "X" | "D" => (lines, "d"),
        "y" => (kind, "y"),
        "Y" => (lines, "y"),
        "c" | "s" => (kind, "c"),
        "C" => (lines, "c"),
        "R" => (Shape::Lines, "c"),
        "u" => (kind, "g u"),
        "U" => (kind, "g U"),
        "~" => (kind, "g ~"),
        "p" | "P" | "I" | "A" | "J" | "g J" | "K" | "C-a" | "C-x" | "g C-a" | "g C-x" => (kind, ""),
        k if k.starts_with("r ") || k.starts_with("S ") => (kind, ""),
        k => match OPS.iter().find(|&&o| o == k && o != "z q") {
            Some(&op) => (kind, op),
            None => return false,
        },
    };
    let dollar = dollar || (is_block && matches!(joined.as_str(), "D" | "C"));
    let regions: Vec<Region> = pairs
        .iter()
        .zip(&c.goals)
        .map(|(&p, &goal)| region(kind, dollar, p, goal))
        .collect();
    let (a, b) = pairs[c.primary.min(pairs.len() - 1)];
    let (s, e) = (a.min(b), a.max(b));
    let extent = Extent {
        kind,
        lines: e.l - s.l + 1,
        cols: match kind {
            Shape::Block => vcol(a).abs_diff(vcol(b)) + 1,
            Shape::Chars if s.l == e.l => vcol(e) - vcol(s) + 1,
            _ => vcol(e) + 1,
        },
        dollar,
    };
    leave(st, pairs);
    let at_start = Curs {
        at: regions.iter().map(|r| clamp(r.start())).collect(),
        goals: c
            .at
            .iter()
            .zip(&c.goals)
            .map(|(&at, goal)| Some(goal.unwrap_or_else(|| vcol(at))))
            .collect(),
        primary: c.primary,
    };
    if !op.is_empty() {
        let some = regions.into_iter().map(Some).collect();
        ops::apply(st, op, some, pend.clone(), &at_start, Some(extent));
        if matches!(op, ">" | "<") && st.again.is_none() {
            // Still selected, to shift again.
            text::reset();
            let pairs: Vec<Pair> = pairs.iter().map(|&(a, b)| (clamp(a), clamp(b))).collect();
            show(st, kind, &pairs, &[], c.primary, dollar);
        }
        return true;
    }
    match joined.as_str() {
        "p" | "P" => return put_over(st, &regions, pend, &at_start, extent),
        "J" | "K" => {
            move_lines(st, joined == "J", s.l, e.l, pend.n());
            if kind == Shape::Chars {
                let down = |at: P, l: usize| clamp(p(l, at.c));
                let (pairs, c) = self::pairs(st);
                let (from, to) = pairs[c.primary];
                let pair = if a <= b {
                    (down(a, from.l), down(b, to.l))
                } else {
                    (down(a, to.l), down(b, from.l))
                };
                show(st, kind, &[pair], &[], 0, false);
            }
            return true;
        }
        "I" | "A" => {
            st.changed(pend.clone(), Some(extent));
            let goal = c.goals.get(c.primary).copied().flatten();
            let (changes, block) = edges(&regions, (a, b), goal, joined == "A", dollar);
            if !changes.is_empty() {
                let before = if block {
                    at_start.offs()
                } else {
                    vec![off(clamp(a)).min(off(clamp(b)))]
                };
                let session = Session {
                    block,
                    back: block.then(|| before[0]),
                    ..Session::new(pend.n())
                };
                let primary = if block { 0 } else { c.primary };
                insert::begin(st, changes, primary, &before, session);
            }
            return true;
        }
        _ => {}
    }
    let changes: Vec<Change> = match joined.as_str() {
        "g J" => regions
            .iter()
            .map(|r| {
                let (a, b) = r.lines();
                normal::join(a, b.max((a + 1).min(last())), false)
            })
            .collect(),
        "C-a" | "C-x" | "g C-a" | "g C-x" => {
            let n = pend.n() as i64;
            let by = if joined.ends_with('a') { n } else { -n };
            let mut k = 0;
            regions
                .iter()
                .map(|r| Change {
                    edits: add_to(r, by, joined.starts_with('g'), &mut k),
                    land: Land::Old(off(clamp(r.start()))),
                })
                .collect()
        }
        _ if joined.starts_with("r ") => {
            let Some(with) = pend.arg() else { return true };
            let fill = |t: String| -> String {
                let keep = |c| if matches!(c, '\n' | '\r') { c } else { with };
                t.chars().map(keep).collect()
            };
            regions
                .iter()
                .map(|r| Change {
                    edits: r
                        .spans()
                        .into_iter()
                        .filter(|(s, e)| s < e)
                        .map(|(s, e)| (s, e, fill(slice(s, e))))
                        .collect(),
                    land: Land::Old(off(clamp(r.start()))),
                })
                .collect()
        }
        _ => {
            // `S`: the text, not a line break after it.
            let some = regions
                .into_iter()
                .map(|r| {
                    Some(match r {
                        Region::Chars(s, e) => Region::Chars(s, p(e.l, e.c.min(len(e.l)))),
                        r => r,
                    })
                })
                .collect();
            surround_add(st, some, &pend.keys[1], &at_start);
            st.changed(pend.clone(), Some(extent));
            return true;
        }
    };
    finish_edit(st, changes, &at_start, pend.clone());
    st.changed(pend.clone(), Some(extent));
    true
}

/// Where `I` and `A` put cursors, and whether they are a block's.
fn edges(
    regions: &[Region],
    (a, b): Pair,
    goal: Option<usize>,
    append: bool,
    dollar: bool,
) -> (Vec<Change>, bool) {
    if let [Region::Block(rows)] = regions {
        let (va, vb) = (vcols(a), corner(b, goal));
        let want = if append {
            va.1.max(vb.1) + 1
        } else {
            va.0.min(vb.0)
        };
        let changes = rows
            .iter()
            .filter_map(|&(l, ..)| {
                if append && dollar {
                    return Some(Change::stay(p(l, len(l))));
                }
                let at = p(l, col_at(l, want));
                let short = if at.c == len(l) {
                    want.saturating_sub(vcol(at))
                } else {
                    0
                };
                match (short, append) {
                    (0, _) => Some(Change::stay(at)),
                    // `A` fills a line too short; `I` leaves it alone.
                    (n, true) => Some(Change::one(off(at), off(at), " ".repeat(n), n)),
                    _ => None,
                }
            })
            .collect();
        return (changes, true);
    }
    let changes = regions
        .iter()
        .map(|r| {
            Change::stay(match (r, append) {
                (Region::Lines(a, _), false) => p(*a, 0),
                (Region::Chars(s, _), false) => p(s.l, 0),
                // After the selection's last character, but before one that
                // starts its line.
                (r, true) => {
                    let end = match r {
                        Region::Lines(_, l) => {
                            p(*l, if a.l.max(b.l) == *l { a.max(b).c } else { 0 })
                        }
                        Region::Chars(_, e) => left(p(e.l, e.c.min(len(e.l)))),
                        Region::Block(_) => r.start(),
                    };
                    if end.c == 0 { end } else { next_place(end) }
                }
                (r, _) => r.start(),
            })
        })
        .collect();
    (changes, false)
}

/// The edits that add `by` to the first number of each of `r`'s lines;
/// `grow`: one more `by` for each.
fn add_to(r: &Region, by: i64, grow: bool, k: &mut i64) -> Vec<(usize, usize, String)> {
    let (a, b) = r.lines();
    let mut edits = Vec::new();
    for l in a..=b {
        let (from, to) = match r {
            Region::Block(rows) => (rows[l - a].1, rows[l - a].2),
            Region::Chars(s, e) => (
                if s.l == l { s.c } else { 0 },
                if e.l == l { e.c.min(len(l)) } else { len(l) },
            ),
            Region::Lines(..) => (0, len(l)),
        };
        // Only what is selected of a number.
        if let Some((s, e)) = normal::number_in(&line(l)[from..to.max(from)], 0) {
            let (s, e) = (from + s, from + e);
            *k += 1;
            let text = normal::add(&line(l)[s..e], if grow { by * *k } else { by });
            edits.push((off(p(l, s)), off(p(l, e)), text));
        }
    }
    edits
}

/// `p` over a selection: the register stays as it is, to paste again.
fn put_over(st: &mut St, regions: &[Region], pend: &Pend, c: &Curs, extent: Extent) -> bool {
    let Some(reg) = st.read(pend.reg).filter(|r| !r.pieces.is_empty()) else {
        return true;
    };
    let whole = reg.shape == Shape::Lines;
    let changes = regions
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let text = piece(&reg, i, regions.len()).repeat(pend.n());
            match r {
                Region::Lines(a, b) => {
                    let body = text.strip_suffix('\n').unwrap_or(&text).to_owned();
                    Change::one(info(*a).start, info(*b).end, body, 0)
                }
                Region::Chars(..) => {
                    let (s, e) = r.spans()[0];
                    let text = if whole { format!("\n{text}") } else { text };
                    let land = match (whole, text.contains('\n')) {
                        (true, _) => 1,
                        (_, true) => 0,
                        _ => normal::last_char(&text),
                    };
                    Change::one(s, e, text, land)
                }
                Region::Block(_) => {
                    // A block's rows each to a row; one line to all.
                    let rows: Vec<&str> = text.split('\n').collect();
                    Change {
                        edits: r
                            .spans()
                            .into_iter()
                            .enumerate()
                            .map(|(k, (s, e))| {
                                let row = if rows.len() > 1 {
                                    rows.get(k).copied()
                                } else {
                                    Some(rows[0])
                                };
                                (s, e, row.unwrap_or("").to_owned())
                            })
                            .collect(),
                        land: Land::In(0, 0),
                    }
                }
            }
        })
        .collect();
    finish_edit(st, changes, c, pend.clone());
    st.changed(pend.clone(), Some(extent));
    true
}

/// Moves lines `a..=b` by `n`, and selects them again.
fn move_lines(st: &mut St, down: bool, a: usize, b: usize, n: usize) {
    let n = if down { n.min(last() - b) } else { n.min(a) };
    let to = if down { a + n } else { a - n };
    if n > 0 {
        let text = |a: usize, b: usize| slice(info(a).start, info(b).end);
        let (s, e, new) = if down {
            (a, b + n, format!("{}\n{}", text(b + 1, b + n), text(a, b)))
        } else {
            (to, b, format!("{}\n{}", text(a, b), text(to, a - 1)))
        };
        let change = Change::one(info(s).start, info(e).end, new, 0);
        commit(vec![change], 0, Some(&[info(a).start]), false);
    }
    show(
        st,
        Shape::Lines,
        &[(p(to, 0), p(to + b - a, 0))],
        &[],
        0,
        false,
    );
}

/// `A-j`, `A-k`: moves the cursor's line, or the selected ones.
pub fn shift_lines(st: &mut St, down: bool) {
    st.sync();
    let n = d::command_count().unwrap_or(1);
    if st.vis.is_some() {
        let (pairs, c) = pairs(st);
        let (a, b) = pairs[c.primary];
        leave(st, &pairs);
        return move_lines(st, down, a.l.min(b.l), a.l.max(b.l), n);
    }
    let a = primary();
    let n = if down {
        n.min(last() - a.l)
    } else {
        n.min(a.l)
    };
    move_lines(st, down, a.l, a.l, n);
    st.vis = None;
    d::overlay_clear(OVERLAY);
    d::set_mode("normal");
    put_cursor(p(if down { a.l + n } else { a.l - n }, a.c));
}

/// `A-h`, `A-l`: one character or level of the line, as selected.
pub fn shift_side(st: &mut St, right: bool) {
    st.sync();
    let keys = if right { ">" } else { "<" };
    let pend = Pend {
        n1: d::command_count(),
        keys: vec![keys.to_owned()],
        ..Pend::default()
    };
    if st.vis.is_some() {
        command(st, pend)
    } else {
        ops::operator(st, keys, pend.as_op(keys, keys))
    }
}
