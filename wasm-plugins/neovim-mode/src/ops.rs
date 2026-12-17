//! Operators: what each takes from a motion or an object, and what it does
//! with it. The surround keys are here too.

use flash_wasm_sdk as d;
use flash_wasm_sdk::Selections;

use crate::engine::*;
use crate::insert::{self, Session};
use crate::motion::{self, END, FIRST, Find, Go, How, Kind};
use crate::object::{self, Obj};
use crate::pattern::{self, Re};
use crate::text::*;
use crate::{multi, text};

/// What an operator acts on.
#[derive(Clone, Debug)]
pub enum Region {
    /// Up to the second place; a column past its line's length takes the
    /// line break too.
    Chars(P, P),
    /// Whole lines, both ends included.
    Lines(usize, usize),
    /// A rectangle's rows, as `(line, start, end)` columns.
    Block(Vec<(usize, usize, usize)>),
}

impl Region {
    pub fn start(&self) -> P {
        match self {
            Region::Chars(s, _) => *s,
            Region::Lines(l, _) => p(*l, 0),
            Region::Block(rows) => p(rows[0].0, rows[0].1),
        }
    }

    pub fn lines(&self) -> (usize, usize) {
        match self {
            Region::Lines(a, b) => (*a, *b),
            Region::Chars(s, e) if e.c == 0 && e.l > s.l => (s.l, e.l - 1),
            Region::Chars(s, e) => (s.l, e.l),
            Region::Block(rows) => (rows[0].0, rows[rows.len() - 1].0),
        }
    }

    /// Its pieces as bytes.
    pub fn spans(&self) -> Vec<(usize, usize)> {
        match self {
            Region::Chars(s, e) => vec![(off(*s), end_off(*e))],
            Region::Lines(a, b) => vec![(info(*a).start, info(*b).next)],
            Region::Block(rows) => rows
                .iter()
                .map(|&(l, s, e)| (off(p(l, s)), off(p(l, e))))
                .collect(),
        }
    }

    pub fn text(&self) -> String {
        let mut t = self
            .spans()
            .iter()
            .map(|&(s, e)| slice(s, e))
            .collect::<Vec<_>>()
            .join("\n");
        if matches!(self, Region::Lines(..)) && !t.ends_with('\n') {
            t.push('\n');
        }
        t
    }

    pub fn shape(&self) -> Shape {
        match self {
            Region::Chars(..) => Shape::Chars,
            Region::Lines(..) => Shape::Lines,
            Region::Block(_) => Shape::Block,
        }
    }
}

fn end_off(e: P) -> usize {
    if e.c > len(e.l) {
        info(e.l).next
    } else {
        off(e)
    }
}

/// The display columns of a block's corner.
pub fn corner(at: P, want: Option<usize>) -> (usize, usize) {
    let (s, e) = vcols(at);
    match want {
        Some(w) if w > e && w < END && next_place(at).c == len(at.l) => (w, w),
        _ => (s, e),
    }
}

/// The rectangle with corners `a` and `b`; `dollar`: to each line's end.
/// `b` may be past its line's end, at the column it keeps (`want`).
pub fn block(a: P, b: P, dollar: bool, want: Option<usize>) -> Region {
    let (va, vb) = (vcols(a), corner(b, want));
    let (left, right) = (va.0.min(vb.0), va.1.max(vb.1));
    Region::Block(
        (a.l.min(b.l)..=a.l.max(b.l))
            .map(|l| {
                let s = col_at(l, left);
                let e = if dollar { len(l) } else { col_at(l, right + 1) };
                (l, s, e.max(s))
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// Motions with state
// ---------------------------------------------------------------------------

/// Keys that mean another motion.
fn alias(keys: String) -> String {
    let k = match keys.as_str() {
        "H" | "g ^" => "^",
        "L" | "end" | "g $" => "$",
        "g H" | "home" | "g 0" => "0",
        "left" | "C-h" => "h",
        "right" => "l",
        "down" | "C-n" | "C-j" | "g j" => "j",
        "up" | "C-p" | "g k" => "k",
        "ret" | "C-m" => "+",
        "C-home" => "g g",
        "C-end" => "G",
        "C-right" => "W",
        "C-left" => "B",
        "S-right" => "w",
        "S-left" => "b",
        _ => return keys,
    };
    k.to_owned()
}

/// Where the motion `pend.keys` goes from `at`, with the ones that need
/// state: marks, searches and finds.
pub fn target(st: &mut St, pend: &Pend, at: P, how: How) -> Option<Go> {
    let joined = alias(pend.joined());
    let n = how.count.unwrap_or(1);
    let jump = |to: P, kind| {
        Some(Go {
            to,
            kind,
            goal: None,
            jump: true,
        })
    };
    let first = joined.split(' ').next()?.to_owned();
    match joined.as_str() {
        "n" | "N" => {
            let re = st.searched()?;
            let hit = motion::search(&re, off(at), (joined == "n") != st.back, n, false);
            if hit.is_none() {
                st.not_found();
            }
            jump(text::at(hit?.0), Kind::Ex)
        }
        "/" | "?" => {
            let pat = pend.input.clone()?;
            let back = joined == "?";
            let re = if pat.is_empty() {
                st.back = back;
                st.searched()?
            } else {
                st.set_search(&pat, back)?
            };
            let hit = motion::search(&re, off(at), !back, n, false);
            if hit.is_none() {
                st.not_found();
            }
            jump(text::at(hit?.0), Kind::Ex)
        }
        "*" | "#" | "g *" | "g #" => {
            let (s, e) = cursor_word(at)?;
            let word = slice(off(s), off(e));
            let whole = first != "g" && class(word.chars().next(), false) == 2;
            let mut pat = pattern::escape(&word);
            if whole {
                pat = format!("\\<{pat}\\>");
            }
            // 'smartcase' is not for these.
            if st.ic && word.chars().any(char::is_uppercase) {
                pat.push_str("\\c");
            }
            let back = joined.ends_with('#');
            let re = st.set_search(&pat, back)?;
            jump(
                text::at(motion::search(&re, off(s), !back, n, false)?.0),
                Kind::Ex,
            )
        }
        ";" | "," => {
            // The editor's labeled finds count as the last find too.
            let core = d::last_find();
            if let Some((ch, till, back)) = core.filter(|_| core != st.core_find) {
                st.core_find = core;
                let kind = match (till, back) {
                    (false, false) => 'f',
                    (false, true) => 'F',
                    (true, false) => 't',
                    (true, true) => 'T',
                };
                st.find = Some(Find { kind, ch });
            }
            let mut f = st.find?;
            if joined == "," {
                f.kind = match f.kind {
                    'f' => 'F',
                    'F' => 'f',
                    't' => 'T',
                    _ => 't',
                };
            }
            motion::find(f, at, n, true)
        }
        _ if matches!(first.as_str(), "f" | "F" | "t" | "T") => {
            let f = Find {
                kind: first.chars().next()?,
                ch: pend.arg()?,
            };
            st.find = Some(f);
            st.core_find = d::last_find();
            motion::find(f, at, n, false)
        }
        _ if matches!(first.as_str(), "'" | "`")
            || joined.starts_with("g '")
            || joined.starts_with("g `") =>
        {
            let to = clamp(st.mark(pend.arg()?)?);
            if pend.keys[pend.keys.len() - 2] == "'" {
                jump(p(to.l, nonblank(to.l)), Kind::Line)
            } else {
                jump(to, Kind::Ex)
            }
        }
        k => motion::run(k, None, at, how),
    }
}

/// The word `*` takes: under the cursor, else the next one on the line.
pub fn cursor_word(at: P) -> Option<(P, P)> {
    let s = line(at.l);
    let find = |k: u8| {
        s[at.c..]
            .char_indices()
            .find(|&(_, c)| class(Some(c), false) == k)
            .map(|(i, _)| at.c + i)
    };
    let c = find(2).or_else(|| find(1))?;
    let c = if cls(at, false) == 2 { at.c } else { c };
    match object::find("w", false, p(at.l, c), 1)? {
        Obj::Chars(s, e) => Some((s, e)),
        Obj::Lines(..) => None,
    }
}

/// The match holding `a`, else the nearest one that way: `gn`.
pub fn match_near(re: &Re, a: P, fwd: bool) -> Option<(usize, usize)> {
    let o = off(a);
    motion::search(re, o, false, 1, true)
        .filter(|m| m.0 <= o && o < m.1)
        .or_else(|| motion::search(re, o, fwd, 1, true))
}

/// Whether `at` is in its line's leading blanks, or right after them.
fn in_indent(at: P) -> bool {
    blank(&line(at.l)[..at.c])
}

/// What `op` takes for a motion from `from`, and whether a motion that
/// takes characters became whole lines.
fn span(from: P, g: Go, op: &str, force: Option<char>) -> (Region, bool) {
    let (s, mut e) = (from.min(g.to), from.max(g.to));
    let kind = match (force, g.kind) {
        (None, k) => k,
        (Some('V'), _) => Kind::Line,
        (Some('b'), _) => return (block(s, e, false, None), false),
        (Some(_), Kind::Ex | Kind::Raw) => Kind::In,
        (Some(_), _) => Kind::Ex,
    };
    match kind {
        Kind::Line => return (Region::Lines(s.l, e.l), false),
        Kind::In => e = next_place(e),
        // Up to a line's start: the line before it, or its end.
        Kind::Ex if e.c == 0 && e.l > s.l => {
            if in_indent(s) {
                return (Region::Lines(s.l, e.l - 1), true);
            }
            e = p(e.l - 1, len(e.l - 1));
        }
        Kind::Ex | Kind::Raw => {}
    }
    // A delete of several lines with nothing left around it takes them
    // whole.
    if op == "d" && e.l > s.l && force.is_none() && in_indent(s) && blank(&line(e.l)[e.c..]) {
        return (Region::Lines(s.l, e.l), false);
    }
    (Region::Chars(s, e), false)
}

// ---------------------------------------------------------------------------
// The operator command
// ---------------------------------------------------------------------------

pub fn operator(st: &mut St, op: &str, full: Pend) {
    match op {
        "z q" => return multi::place(st, full),
        "ds" | "cs" => return change_surround(st, op, full),
        _ => {}
    }
    let mut pend = full.clone();
    let around_with = if op == "ys" { pend.keys.pop() } else { None };
    let first = pend.keys[0].clone();
    let joined = pend.joined();
    let twice = doubled(op, &pend.keys);
    if matches!(first.as_str(), "/" | "?") && pend.input.is_none() && !twice {
        return ask_pattern(st, &first, full);
    }
    if matches!(first.as_str(), "ret" | "r" | "S") {
        if first != "ret" || op == "ys" {
            say(&format!("{first} after an operator is not supported"));
            return;
        }
        // A labeled jump, as in normal mode.
        st.wait = Some(Wait::Jump(full, off(primary())));
        d::run_command("goto-word", "");
        return;
    }
    let object = matches!(first.as_str(), "i" | "a");
    if object && syntax_object(st, &pend.keys, &full) {
        return;
    }
    let mut c = cursors();
    let count = pend.count();
    let n = pend.n();
    let mut regions = Vec::with_capacity(c.at.len());
    for (i, &at) in c.at.iter().enumerate() {
        let mut settled = false;
        regions.push(if twice {
            let l = (at.l + n - 1).min(last());
            if n > 1 && at.l == last() {
                None
            } else if op == "ys" {
                Some(Region::Chars(
                    p(at.l, indent(at.l).len()),
                    p(l, line(l).trim_end().len()),
                ))
            } else {
                Some(Region::Lines(at.l, l))
            }
        } else if object {
            find_object(&pend.keys, at, n).map(|o| match o {
                Obj::Chars(s, e) if pend.keys[1] == "s" => {
                    let g = Go {
                        to: e,
                        kind: Kind::Ex,
                        goal: None,
                        jump: false,
                    };
                    let (region, lines) = span(s, g, op, None);
                    settled = lines;
                    region
                }
                Obj::Chars(s, e) => Region::Chars(s, e),
                Obj::Lines(a, b) => {
                    settled = pend.keys[1] == "B";
                    Region::Lines(a, b)
                }
            })
        } else if matches!(joined.as_str(), "g n" | "g N") {
            st.searched()
                .and_then(|re| match_near(&re, at, joined == "g n"))
                .map(|(s, e)| Region::Chars(text::at(s), text::at(e)))
        } else {
            let how = How {
                count,
                op: op.chars().last(),
                visual: false,
                goal: c.goals[i],
            };
            target(st, &pend, at, how).map(|g| {
                let (region, lines) = span(at, g, op, pend.force);
                settled = lines;
                region
            })
        });
        if settled {
            c.goals[i] = Some(FIRST);
        }
    }
    if regions.iter().all(Option::is_none) {
        // At a line's end there is just nothing to take.
        if !matches!(joined.as_str(), "h" | "l") {
            fail();
        }
        return;
    }
    match around_with {
        Some(with) => {
            surround_add(st, regions, &with, &c);
            st.changed(full, None);
        }
        None => apply(st, op, regions, full, &c, None),
    }
}

/// Objects that only the editor's syntax trees know: asks it, and goes on
/// when it answers. Whether this is one.
pub fn syntax_object(st: &mut St, keys: &[String], full: &Pend) -> bool {
    let name = match keys[1].as_str() {
        "f" => "f",
        "c" => "t",
        "C" => "c",
        "h" => {
            say("ih (a git hunk) is not supported; space g p, space g h and space g r act on it");
            return true;
        }
        _ => return false,
    };
    if st.vis.is_none() {
        st.wait = Some(Wait::Object(full.clone()));
    }
    let command = if keys[0] == "a" {
        "select-textobject-around"
    } else {
        "select-textobject-inner"
    };
    d::run_command(command, name);
    true
}

/// The object `keys` name (`iw`, `in(`) at `at`.
pub fn find_object(keys: &[String], at: P, n: usize) -> Option<Obj> {
    let around = keys[0] == "a";
    match keys.get(2) {
        Some(which) => object::beyond(which, around, at, n, keys[1] == "l"),
        None => object::find(&keys[1], around, at, n),
    }
}

/// Asks for the pattern `pend` needs.
pub fn ask_pattern(st: &mut St, label: &str, pend: Pend) {
    st.asked = Some(pend);
    d::read_line(label, "", "nvim-pattern");
}

/// The pattern asked for was typed.
pub fn answered(st: &mut St, text: &str) {
    let Some(mut pend) = st.asked.take() else {
        return;
    };
    st.sync();
    pend.input = Some(text.to_owned());
    exec(st, pend);
}

/// The selection changed: goes on with the command that waited for it.
pub fn selection_changed(st: &mut St) {
    let Some(wait) = st.wait.take() else {
        return;
    };
    let sel = selections();
    let r = sel.ranges[sel.primary];
    let (s, e) = (at(r.0.min(r.1)), at(r.0.max(r.1)));
    let (full, region, from) = match wait {
        Wait::Object(full) => {
            // Whole lines count as lines.
            let region = if s.c == 0 && e.c == 0 && e.l > s.l {
                Region::Lines(s.l, e.l - 1)
            } else if full.keys[0] == "a" && in_indent(s) && e.c == len(e.l) {
                Region::Lines(s.l, e.l)
            } else {
                Region::Chars(s, e)
            };
            (full, region, s)
        }
        Wait::Jump(full, from) => {
            let from = at(from);
            let g = Go {
                to: s,
                kind: Kind::Ex,
                goal: None,
                jump: true,
            };
            let op = full.op.clone().unwrap_or_default();
            let (region, _) = span(from, g, &op, full.force);
            (full, region, from)
        }
    };
    let c = Curs::one(from);
    match full.op.clone().as_deref() {
        Some("ys") => {
            let with = full.keys.last().cloned().unwrap_or_default();
            surround_add(st, vec![Some(region)], &with, &c);
            st.changed(full, None);
        }
        Some(op) => apply(st, op, vec![Some(region)], full, &c, None),
        None => {}
    }
}

/// The characters of `text` with their case changed by `op`.
pub fn recase(text: &str, op: &str) -> String {
    match op {
        "g u" if text.is_ascii() => return text.to_ascii_lowercase(),
        "g U" if text.is_ascii() => return text.to_ascii_uppercase(),
        _ => {}
    }
    let mut out = String::with_capacity(text.len());
    let rot = |c: char, a: u8| ((c as u8 - a + 13) % 26 + a) as char;
    for c in text.chars() {
        match op {
            "g u" => out.extend(c.to_lowercase()),
            "g U" => out.extend(c.to_uppercase()),
            "g ?" => out.push(match c {
                'a'..='z' => rot(c, b'a'),
                'A'..='Z' => rot(c, b'A'),
                c => c,
            }),
            "g ~" if c.is_ascii_lowercase() => out.push(c.to_ascii_uppercase()),
            "g ~" if c.is_ascii() => out.push(c.to_ascii_lowercase()),
            _ if c.is_lowercase() => out.extend(c.to_uppercase()),
            _ => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// The bytes that go with lines `a..=b`: with the break before them if
/// they end a text without a last one.
pub fn line_bytes(a: usize, b: usize) -> (usize, usize) {
    let (s, e) = (info(a).start, info(b).next);
    if a == 0 && b >= last() {
        // A text always keeps one line.
        return (s, info(b).end);
    }
    if b >= last() && info(b).end == e && a > 0 {
        return (info(a - 1).end, e);
    }
    (s, e)
}

/// The edits that delete `r`.
fn cut(r: &Region) -> Vec<(usize, usize, String)> {
    match r {
        Region::Lines(a, b) => {
            let (s, e) = line_bytes(*a, *b);
            vec![(s, e, String::new())]
        }
        r => r
            .spans()
            .into_iter()
            .filter(|(s, e)| s < e)
            .map(|(s, e)| (s, e, String::new()))
            .collect(),
    }
}

/// The place on line `l` in the column a cursor keeps, or had at `at`.
fn kept(l: usize, goal: Option<usize>, at: P) -> P {
    match goal {
        Some(FIRST) => p(l, nonblank(l)),
        goal => clamp(p(l, col_at(l, goal.unwrap_or_else(|| vcol(at)).min(END)))),
    }
}

/// Lines `a..=b` `n` levels further right or left, at whole levels.
fn shifted(a: usize, b: usize, n: usize, right: bool, unit: &str) -> Vec<(usize, usize, String)> {
    let tabs = unit == "\t";
    let width = if tabs { tab_width() } else { unit.len() };
    let mut edits = Vec::new();
    for l in a..=b {
        let old = indent(l);
        if old.len() == len(l) {
            continue;
        }
        let have = vcol(p(l, old.len()));
        let level = if right {
            have / width + n
        } else {
            have.div_ceil(width).saturating_sub(n)
        };
        let new = if tabs {
            "\t".repeat(level)
        } else {
            " ".repeat(level * width)
        };
        if new != old {
            let start = info(l).start;
            edits.push((start, start + old.len(), new));
        }
    }
    edits
}

/// Runs `op` on each cursor's region. `c` is where they were, with the
/// columns they keep. `extent` is set for a visual
/// command: what it covered.
pub fn apply(
    st: &mut St,
    op: &str,
    regions: Vec<Option<Region>>,
    pend: Pend,
    c: &Curs,
    extent: Option<Extent>,
) {
    let Some(first) = regions.iter().flatten().next().cloned() else {
        return;
    };
    let visual = extent.is_some();
    // Where undo puts the cursors: at the change's start, or, for whole
    // lines, in the column they had.
    let starts: Vec<P> = regions
        .iter()
        .zip(c.at.iter().zip(&c.goals))
        .map(|(r, (&at, &goal))| match r {
            Some(Region::Lines(a, _)) => kept(*a, goal.filter(|&g| g != FIRST), at),
            Some(r) => clamp(r.start()),
            None => at,
        })
        .collect();
    // Undo goes back to where the command began, if that is in or next to
    // the lines it changed.
    let before: Vec<usize> = starts
        .iter()
        .zip(&regions)
        .zip(c.at.iter().zip(&c.goals))
        .map(|((&start, r), (&at, &goal))| {
            let near = r
                .as_ref()
                .map(Region::lines)
                .is_some_and(|(a, b)| (a.saturating_sub(1)..=b + 1).contains(&at.l));
            off(match (visual, near) {
                (true, _) => start,
                (_, true) => at,
                _ => kept(start.l, goal.filter(|&g| g != FIRST), at),
            })
        })
        .collect();
    if matches!(op, "y" | "d" | "c") {
        take(st, op, &regions, &pend, &first);
    }
    let cols: Vec<usize> = c
        .goals
        .iter()
        .zip(&c.at)
        .map(|(goal, &at)| goal.unwrap_or_else(|| vcol(at)))
        .collect();
    let lines: Vec<(usize, usize)> = regions.iter().flatten().map(Region::lines).collect();
    match op {
        "y" => {
            let spans = first.spans();
            d::mark_set("[", true, spans[0].0);
            d::mark_set("]", true, spans[spans.len() - 1].1.saturating_sub(1));
            let offs: Vec<usize> = regions
                .iter()
                .zip(&starts)
                .zip(&c.at)
                .map(|((r, &start), &at)| match r {
                    // Lines from the cursor down: it stays.
                    Some(Region::Lines(a, _)) if !visual && *a == at.l => off(at),
                    Some(Region::Lines(a, _)) if visual => off(p(*a, 0)),
                    Some(_) => off(start),
                    None => off(at),
                })
                .collect();
            set_points(&offs, &[], c.primary);
            let n = lines[0].1 - lines[0].0 + 1;
            if n > 2 {
                say(&format!("{n} lines yanked"));
            }
            return;
        }
        "d" => {
            let changes = regions
                .iter()
                .zip(&c.at)
                .map(|(r, &at)| match r {
                    Some(r) => Change {
                        edits: cut(r),
                        land: Land::Old(off(r.start())),
                    },
                    None => Change::stay(at),
                })
                .collect();
            let offs = commit(changes, c.primary, Some(&before), false);
            let offs: Vec<usize> = offs
                .iter()
                .zip(&regions)
                .zip(cols)
                .map(|((&o, r), want)| {
                    let to = at(o);
                    off(match r {
                        Some(Region::Lines(..)) => kept(to.l, Some(want), to),
                        _ => clamp(to),
                    })
                })
                .collect();
            set_points(&offs, &[], c.primary);
            st.touched(offs.get(c.primary).copied());
            if let Region::Lines(a, b) = first
                && b - a > 1
            {
                say(&format!("{} fewer lines", b - a + 1));
            }
        }
        "c" => {
            let mut changes = Vec::new();
            let mut session = Session::new(1);
            for (r, &at) in regions.iter().zip(&c.at) {
                match r {
                    Some(Region::Lines(a, b)) => {
                        let lead = indent(*a);
                        let n = lead.len();
                        session.open = true;
                        changes.push(Change::one(info(*a).start, info(*b).end, lead, n));
                    }
                    Some(Region::Block(rows)) => {
                        session.block = true;
                        changes.extend(rows.iter().filter(|r| r.2 > r.1 || **r == rows[0]).map(
                            |&(l, s, e)| Change::one(off(p(l, s)), off(p(l, e)), String::new(), 0),
                        ));
                    }
                    Some(r) => changes.push(Change {
                        edits: cut(r),
                        land: Land::Old(off(r.start())),
                    }),
                    None => changes.push(Change::stay(at)),
                }
            }
            st.changed(pend, extent);
            let primary = if session.block { 0 } else { c.primary };
            return insert::begin(st, changes, primary, &before, session);
        }
        "g c" => {
            // The editor knows each language's comments.
            d::set_selections(&Selections {
                ranges: lines
                    .iter()
                    .map(|&(a, b)| (info(a).start, info(b).end.max(info(a).start), None))
                    .collect(),
                primary: c.primary.min(lines.len() - 1),
            });
            d::run_command("toggle-comments", "");
            text::reset();
            let offs: Vec<usize> = lines
                .iter()
                .zip(&starts)
                .map(|(&(a, _), &start)| off(clamp(p(a, start.c))))
                .collect();
            set_points(&offs, &[], c.primary.min(offs.len() - 1));
            st.touched(offs.first().copied());
        }
        ">" | "<" | "=" | "g q" | "g w" => {
            let unit = st.unit();
            let levels = if visual { pend.n() } else { 1 };
            let changes: Vec<Change> = lines
                .iter()
                .map(|&(a, b)| Change {
                    edits: match op {
                        "=" => reindent(a, b, &unit),
                        ">" | "<" => shifted(a, b, levels, op == ">", &unit),
                        _ => vec![(info(a).start, info(b).end, reflow(a, b))],
                    },
                    land: Land::Old(info(a).start),
                })
                .collect();
            // How many lines each wrapped text is.
            let mut wrapped = changes
                .iter()
                .map(|c: &Change| c.edits.first().map_or(1, |e| e.2.matches('\n').count() + 1))
                .collect::<Vec<_>>()
                .into_iter();
            let mut starts_at = c.offs().into_iter();
            let clamped = |o: usize| off(clamp(at(o)));
            let offs = commit(changes, c.primary, Some(&before), false);
            let offs: Vec<usize> = offs
                .iter()
                .zip(cols)
                .map(|(&o, want)| {
                    // These keep the column a motion began in.
                    let want = if want == FIRST { 0 } else { want };
                    let l = at(o).l;
                    off(match op {
                        "g q" => {
                            let rows = wrapped.next().unwrap_or(1);
                            let l = l + rows - 1;
                            p(l, nonblank(l))
                        }
                        "g w" => return clamped(starts_at.next().unwrap_or(o)),
                        _ => kept(l, Some(want), p(l, 0)),
                    })
                })
                .collect();
            set_points(&offs, &[], c.primary.min(offs.len() - 1));
            st.touched(offs.first().copied());
        }
        _ => {
            // Case. A cursor in whole lines keeps its column.
            let changes = regions
                .iter()
                .zip(&starts)
                .map(|(r, &start)| Change {
                    edits: r
                        .iter()
                        .flat_map(Region::spans)
                        .filter(|(s, e)| s < e)
                        .map(|(s, e)| (s, e, recase(&slice(s, e), op)))
                        .collect(),
                    land: Land::Old(off(start)),
                })
                .collect();
            commit(changes, c.primary, Some(&before), false);
            let offs: Vec<usize> = starts.iter().map(|&a| off(clamp(a))).collect();
            set_points(&offs, &[], c.primary);
            st.touched(offs.get(c.primary).copied());
        }
    }
    st.changed(pend, extent);
}

/// Puts the regions' text in the registers, and shows a yank.
fn take(st: &mut St, op: &str, regions: &[Option<Region>], pend: &Pend, first: &Region) {
    let pieces: Vec<String> = regions.iter().flatten().map(Region::text).collect();
    if op != "y" && pieces.iter().all(String::is_empty) {
        return;
    }
    let (a, b) = first.lines();
    // These motions fill "1 however little they took.
    let far = matches!(
        pend.joined().as_str(),
        "%" | "(" | ")" | "/" | "?" | "n" | "N" | "{" | "}"
    ) || pend.keys.first().is_some_and(|k| k == "`");
    let big = far || b > a || matches!(first, Region::Lines(..)) || pieces[0].contains('\n');
    if op == "y" && pend.reg != Some('_') {
        let flash: Vec<(usize, usize)> = regions
            .iter()
            .flatten()
            .flat_map(Region::spans)
            .filter(|(s, e)| s < e)
            .collect();
        d::yank_flash(&flash);
    }
    let reg = Reg {
        pieces,
        shape: first.shape(),
    };
    st.store(pend.reg, reg, op != "y", big);
}

/// New leading blanks for lines `a..=b`: one level deeper after a line
/// that opens a block, one back for a line that closes one.
fn reindent(a: usize, b: usize, unit: &str) -> Vec<(usize, usize, String)> {
    let opens = |s: &str| s.trim_end().ends_with(['{', '(', '[', ':']);
    let mut above = (0..a).rev().find(|&l| !blank(&line(l)));
    let mut level = above.map(indent).unwrap_or_default();
    let mut edits = Vec::new();
    for l in a..=b {
        let (s, old, start) = (line(l), indent(l), info(l).start);
        if blank(&s) {
            if !old.is_empty() {
                edits.push((start, info(l).end, String::new()));
            }
            continue;
        }
        if above.is_some_and(|l| opens(&line(l))) {
            level.push_str(unit);
        }
        if s.trim_start().starts_with(['}', ')', ']']) {
            level.truncate(level.len().saturating_sub(unit.len()));
        }
        if level != old {
            edits.push((start, start + old.len(), level.clone()));
        }
        above = Some(l);
    }
    edits
}

/// Lines `a..=b` wrapped at 79 columns, a paragraph at a time.
fn reflow(a: usize, b: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut l = a;
    while l <= b {
        if blank(&line(l)) {
            out.push(String::new());
            l += 1;
            continue;
        }
        let lead = indent(l);
        let mut row = lead.clone();
        while l <= b && !blank(&line(l)) {
            for word in line(l).split_whitespace() {
                let some = row.len() > lead.len();
                if some && row.chars().count() + 1 + word.chars().count() > 79 {
                    out.push(std::mem::replace(&mut row, lead.clone()));
                } else if some {
                    row.push(' ');
                }
                row.push_str(word);
            }
            l += 1;
        }
        out.push(row);
    }
    out.join("\n")
}

// ---------------------------------------------------------------------------
// Surround
// ---------------------------------------------------------------------------

/// What the key `k` puts around text.
fn delimiters(k: &str) -> Option<(String, String)> {
    let (a, b) = match k {
        "(" => ("( ", " )"),
        ")" | "b" => ("(", ")"),
        "[" => ("[ ", " ]"),
        "]" => ("[", "]"),
        "{" => ("{ ", " }"),
        "}" | "B" => ("{", "}"),
        "<" => ("< ", " >"),
        ">" => ("<", ">"),
        "q" => ("\"", "\""),
        "t" | "f" | "?" => {
            say("surrounding with a tag or a call is not supported");
            return None;
        }
        k => {
            let c = key_char(k).filter(|c| !c.is_control())?.to_string();
            return Some((c.clone(), c));
        }
    };
    Some((a.to_owned(), b.to_owned()))
}

pub fn surround_add(st: &mut St, regions: Vec<Option<Region>>, with: &str, c: &Curs) {
    let Some((open, close)) = delimiters(with) else {
        return;
    };
    let around = |s: P, e: P| {
        [
            (off(s), off(s), open.clone()),
            (off(e), off(e), close.clone()),
        ]
    };
    let changes = regions
        .iter()
        .zip(&c.at)
        .map(|(r, &at)| Change {
            edits: match r {
                None => return Change::stay(at),
                Some(Region::Chars(s, e)) => around(*s, *e).to_vec(),
                Some(Region::Lines(a, b)) => {
                    around(p(*a, indent(*a).len()), p(*b, line(*b).trim_end().len())).to_vec()
                }
                Some(Region::Block(rows)) => rows
                    .iter()
                    .flat_map(|&(l, s, e)| around(p(l, s), p(l, e)))
                    .collect(),
            },
            land: Land::In(0, open.len()),
        })
        .collect();
    let offs = commit(changes, c.primary, Some(&c.offs()), false);
    let offs: Vec<usize> = offs.iter().map(|&o| off(clamp(at(o)))).collect();
    set_points(&offs, &[], c.primary);
    st.touched(offs.first().copied());
}

fn change_surround(st: &mut St, op: &str, pend: Pend) {
    let Some(old) = pend.keys.first().and_then(|k| key_char(k)) else {
        return;
    };
    let (open, close) = match op {
        "cs" => match delimiters(&pend.keys[1]) {
            Some(d) => d,
            None => return,
        },
        _ => Default::default(),
    };
    let c = cursors();
    let changes: Vec<Change> =
        c.at.iter()
            .map(|&a| match object::surrounding(a, old) {
                Some(((os, oe), (cs, ce))) => Change {
                    edits: vec![
                        (off(os), off(oe), open.clone()),
                        (off(cs), off(ce), close.clone()),
                    ],
                    land: Land::In(0, open.len()),
                },
                None => Change::stay(a),
            })
            .collect();
    if changes.iter().all(|c| c.edits.is_empty()) {
        say(&format!("no surrounding {old} found"));
        return;
    }
    finish_edit(st, changes, &c, pend);
}
