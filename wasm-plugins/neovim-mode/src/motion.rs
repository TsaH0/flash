//! Motions: where one goes from a place, and how an operator takes what
//! is between.

use flash_wasm_sdk as d;

use crate::pattern::Re;
use crate::text::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Up to the target.
    Ex,
    /// The target's character too.
    In,
    /// Whole lines.
    Line,
    /// Up to the target, the start of a line too.
    Raw,
}

/// Where a motion goes.
#[derive(Clone, Copy, Debug)]
pub struct Go {
    pub to: P,
    pub kind: Kind,
    /// The display column vertical motions keep; [`END`] for `$`.
    pub goal: Option<usize>,
    /// Remembered on the jumplist.
    pub jump: bool,
}

/// `$`'s column: the end of every line.
pub const END: usize = 1 << 30;

/// In place of a kept column: the line's first character that is not
/// blank.
pub const FIRST: usize = END + 1;

/// What is asked of a motion.
#[derive(Clone, Copy, Default)]
pub struct How {
    pub count: Option<usize>,
    /// For an operator: its name's last letter.
    pub op: Option<char>,
    pub visual: bool,
    pub goal: Option<usize>,
}

impl How {
    fn n(&self) -> usize {
        self.count.unwrap_or(1)
    }
    /// Whether the line break is a place the motion may stop on.
    fn past_end(&self) -> bool {
        self.op.is_some() || self.visual
    }
}

fn go(to: P, kind: Kind) -> Option<Go> {
    Some(Go {
        to,
        kind,
        goal: None,
        jump: false,
    })
}

fn jump(to: P, kind: Kind) -> Option<Go> {
    Some(Go {
        to,
        kind,
        goal: None,
        jump: true,
    })
}

/// The last `f`, `F`, `t` or `T`.
#[derive(Clone, Copy, Debug)]
pub struct Find {
    pub kind: char,
    pub ch: char,
}

/// `n` lines down or up, as far as there are; `None` from the edge itself.
fn lines_from(l: usize, n: usize, down: bool) -> Option<usize> {
    if down {
        (l < last()).then(|| (l + n).min(last()))
    } else {
        (l > 0).then(|| l.saturating_sub(n))
    }
}

/// The line `l` at the kept column.
pub fn on_line(l: usize, at: P, goal: Option<usize>, past_end: bool) -> Go {
    let want = goal.unwrap_or_else(|| vcol(at));
    let to = p(l, col_at(l, want));
    Go {
        to: if past_end && want == END {
            to
        } else {
            clamp(to)
        },
        kind: Kind::Line,
        goal: Some(want),
        jump: false,
    }
}

/// The motion `keys` from `at`. `None`: it cannot be made.
pub fn run(keys: &str, arg: Option<char>, at: P, how: How) -> Option<Go> {
    let n = how.n();
    let s = line(at.l);
    match keys {
        "h" => {
            if at.c == 0 {
                return None;
            }
            let c = (0..n).fold(at.c, |c, _| prev_in(&s, c));
            go(p(at.l, c), Kind::Ex)
        }
        "l" => {
            let end = if how.past_end() {
                s.len()
            } else {
                prev_in(&s, s.len())
            };
            if at.c >= end {
                // `dl` on the last character still takes it.
                return None;
            }
            let mut c = at.c;
            for _ in 0..n {
                if c >= end {
                    break;
                }
                c = next_in(&s, c);
            }
            go(p(at.l, c.min(end)), Kind::Ex)
        }
        "space" | "backspace" => {
            let mut to = at;
            for _ in 0..n {
                let moved = if keys == "space" {
                    let r = inc(&mut to);
                    if r == 2 && !how.past_end() {
                        inc(&mut to)
                    } else {
                        r
                    }
                } else {
                    let r = dec(&mut to);
                    if r == 1 && !how.past_end() && to.c > 0 {
                        dec(&mut to)
                    } else {
                        r
                    }
                };
                if moved < 0 {
                    break;
                }
            }
            (to != at).then_some(())?;
            go(to, if keys == "space" { Kind::Ex } else { Kind::Raw })
        }
        "j" | "k" => {
            let down = keys == "j";
            let l = lines_from(at.l, n, down)?;
            Some(on_line(l, at, how.goal, how.visual))
        }
        "0" => go(p(at.l, 0), Kind::Ex),
        "^" => go(p(at.l, nonblank(at.l)), Kind::Ex),
        "g _" => {
            let l = (at.l + n - 1).min(last());
            let s = line(l);
            let c = s.trim_end_matches([' ', '\t']).len();
            go(p(l, prev_in(&s, c)), Kind::In)
        }
        "$" => {
            let l = (at.l + n - 1).min(last());
            let s = line(l);
            let to = if how.visual {
                s.len()
            } else {
                prev_in(&s, s.len())
            };
            let mut g = go(p(l, to), Kind::In)?;
            g.goal = Some(END);
            // An empty line has nothing to include.
            if how.op.is_some() && s.is_empty() {
                g.kind = Kind::Ex;
            }
            Some(g)
        }
        "|" => go(clamp(p(at.l, col_at(at.l, n - 1))), Kind::Ex),
        "+" | "-" | "_" => {
            let l = match keys {
                "+" => lines_from(at.l, n, true),
                "-" => lines_from(at.l, n, false),
                _ => Some((at.l + n - 1).min(last())),
            }?;
            go(p(l, nonblank(l)), Kind::Line)
        }
        "G" | "g g" => {
            let l = match (how.count, keys) {
                (Some(n), _) => (n - 1).min(last()),
                (None, "G") => last(),
                _ => 0,
            };
            let mut g = on_line(l, at, how.goal, how.visual);
            g.jump = true;
            Some(g)
        }
        "%" => match how.count {
            Some(n) => {
                let l = (n * (last() + 1)).div_ceil(100).clamp(1, last() + 1) - 1;
                jump(p(l, nonblank(l)), Kind::Line)
            }
            None => jump(matching(at)?, Kind::In),
        },
        "w" | "W" => {
            let big = keys == "W";
            let mut to = at;
            if how.op == Some('c') && cls(at, big) != 0 {
                // `cw` is `ce`, but stays on a word's last character.
                let ok = end_word(&mut to, n, big, true);
                return word_end(to, ok, how);
            }
            let ok = fwd_word(&mut to, n, big, how.op.is_some());
            if !ok && how.op.is_none() && to == at {
                return None;
            }
            let mut kind = Kind::Ex;
            if at < to && to.c > 0 && to.c == len(to.l) && !how.visual {
                to.c = prev_in(&line(to.l), to.c);
                kind = Kind::In;
            }
            if to == at && how.op.is_none() {
                return None;
            }
            go(to, kind)
        }
        "e" | "E" => {
            let mut to = at;
            let ok = end_word(&mut to, n, keys == "E", false);
            if !ok && how.op.is_none() && clamp(to) == at {
                return None;
            }
            word_end(to, ok, how)
        }
        "b" | "B" => {
            let mut to = at;
            let ok = back_word(&mut to, n, keys == "B");
            (to != at && (ok || how.op.is_none())).then_some(())?;
            go(to, Kind::Ex)
        }
        "g e" | "g E" => {
            let mut to = at;
            let ok = back_end(&mut to, n, keys == "g E");
            (to != at && (ok || how.op.is_none())).then_some(())?;
            go(to, Kind::In)
        }
        "{" | "}" => {
            let fwd = keys == "}";
            let mut l = at.l;
            let mut end = None;
            for _ in 0..n {
                // Off the empty lines, then to the next one.
                let next = nearest(l, fwd, Look::Empty(false))
                    .and_then(|l| nearest(l, fwd, Look::Empty(true)));
                let Some(next) = next else {
                    let l = last();
                    end = Some(if fwd {
                        p(l, prev_in(&line(l), len(l)))
                    } else {
                        p(0, 0)
                    });
                    break;
                };
                l = next;
            }
            let to = end.unwrap_or(p(l, 0));
            (to != at).then_some(())?;
            // The last line's last character is taken too.
            let kind = if fwd && end.is_some() && len(to.l) > 0 {
                Kind::In
            } else {
                Kind::Ex
            };
            jump(to, kind)
        }
        "(" | ")" => {
            let mut to = at;
            for _ in 0..n {
                to = sentence(to, keys == ")")?;
            }
            jump(to, Kind::Ex)
        }
        "[ (" | "[ {" | "] )" | "] }" => {
            let open = if keys.ends_with(['(', ')']) { '(' } else { '{' };
            let mut to = at;
            for _ in 0..n {
                to = unmatched(to, open, keys.starts_with(']'))?;
            }
            jump(
                to,
                if keys.starts_with(']') {
                    Kind::In
                } else {
                    Kind::Ex
                },
            )
        }
        "g m" => go(
            clamp(p(at.l, col_at(at.l, 40.min(vcol(p(at.l, s.len())) / 2)))),
            Kind::Ex,
        ),
        "g M" => {
            let v = vcol(p(at.l, s.len())) * how.count.unwrap_or(50).min(100) / 100;
            go(clamp(p(at.l, col_at(at.l, v))), Kind::Ex)
        }
        "g o" => jump(clamp(crate::text::at(n - 1)), Kind::Ex),
        "f" | "F" | "t" | "T" => find(
            Find {
                kind: keys.chars().next()?,
                ch: arg?,
            },
            at,
            n,
            false,
        ),
        _ => None,
    }
}

fn word_end(to: P, _ok: bool, how: How) -> Option<Go> {
    let s = line(to.l);
    if to.c == s.len() && to.c > 0 && !how.visual {
        return go(p(to.l, prev_in(&s, to.c)), Kind::In);
    }
    go(to, if s.is_empty() { Kind::Ex } else { Kind::In })
}

/// `f`, `F`, `t`, `T`; `again` for `;`, where `t` goes past a character it
/// already stands before.
pub fn find(f: Find, at: P, n: usize, again: bool) -> Option<Go> {
    let s = line(at.l);
    let (fwd, till) = (matches!(f.kind, 'f' | 't'), matches!(f.kind, 't' | 'T'));
    let mut left = n;
    if fwd {
        let from = next_in(&s, at.c.min(s.len()));
        let mut hits = s[from..]
            .char_indices()
            .filter(|h| h.1 == f.ch)
            .map(|h| from + h.0);
        if again && till && n == 1 && s[from..].starts_with(f.ch) {
            left = 2;
        }
        let hit = hits.nth(left - 1)?;
        go(p(at.l, if till { prev_in(&s, hit) } else { hit }), Kind::In)
    } else {
        let mut hits = s[..at.c]
            .char_indices()
            .rev()
            .filter(|h| h.1 == f.ch)
            .map(|h| h.0);
        if again && till && n == 1 && s[..at.c].ends_with(f.ch) {
            left = 2;
        }
        let hit = hits.nth(left - 1)?;
        go(
            p(at.l, if till { hit + f.ch.len_utf8() } else { hit }),
            Kind::Ex,
        )
    }
}

fn empty(at: P) -> bool {
    at.c == 0 && len(at.l) == 0
}

/// Past the characters of class `c`; `true` if the text ended first.
fn skip(at: &mut P, c: u8, big: bool, fwd: bool) -> bool {
    while cls(*at, big) == c {
        if (if fwd { inc(at) } else { dec(at) }) == -1 {
            return true;
        }
    }
    false
}

/// `w`. For an operator (`stop`) the last word ends at its line's end.
pub fn fwd_word(at: &mut P, n: usize, big: bool, stop: bool) -> bool {
    for left in (0..n).rev() {
        let c = cls(*at, big);
        let on_last = at.l == last();
        let i = inc(at);
        if i == -1 || (i >= 1 && on_last) {
            return false;
        }
        if i >= 1 && stop && left == 0 {
            return true;
        }
        if c != 0 {
            while cls(*at, big) == c {
                let i = inc(at);
                if i == -1 || (i >= 1 && stop && left == 0) {
                    return true;
                }
            }
        }
        while cls(*at, big) == 0 {
            if empty(*at) {
                break;
            }
            let on_last = at.l == last();
            let i = inc(at);
            if i == -1 || (i >= 1 && on_last) {
                return true;
            }
        }
    }
    true
}

/// `e`; with `stop` (`cw`) the word under the cursor is the first one.
pub fn end_word(at: &mut P, n: usize, big: bool, mut stop: bool) -> bool {
    for _ in 0..n {
        let c = cls(*at, big);
        if inc(at) == -1 {
            return false;
        }
        if cls(*at, big) == c && c != 0 {
            if skip(at, c, big, true) {
                return false;
            }
        } else if !stop || c == 0 {
            while cls(*at, big) == 0 {
                if inc(at) == -1 {
                    return false;
                }
            }
            let c = cls(*at, big);
            if skip(at, c, big, true) {
                return false;
            }
        }
        dec(at);
        stop = false;
    }
    true
}

/// `b`; whether there were as many words.
pub fn back_word(at: &mut P, n: usize, big: bool) -> bool {
    'words: for _ in 0..n {
        if dec(at) == -1 {
            return false;
        }
        while cls(*at, big) == 0 {
            if empty(*at) {
                continue 'words;
            }
            if dec(at) == -1 {
                return true;
            }
        }
        let c = cls(*at, big);
        if skip(at, c, big, false) {
            return true;
        }
        inc(at);
    }
    true
}

/// `ge`; whether there were as many words.
fn back_end(at: &mut P, n: usize, big: bool) -> bool {
    for _ in 0..n {
        let c = cls(*at, big);
        if dec(at) == -1 {
            return false;
        }
        if c != 0 && skip(at, c, big, false) {
            return false;
        }
        while cls(*at, big) == 0 {
            if empty(*at) {
                break;
            }
            if dec(at) == -1 {
                return false;
            }
        }
    }
    true
}

const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// How many lines a bracket search reads.
const REACH: usize = 20_000;

/// `%`: the bracket matching the first one at or after the cursor.
fn matching(at: P) -> Option<P> {
    let s = line(at.l);
    let (i, b) = s[at.c..]
        .char_indices()
        .find(|(_, c)| PAIRS.iter().any(|&(o, e)| *c == o || *c == e))?;
    let from = p(at.l, at.c + i);
    let &(open, close) = PAIRS.iter().find(|&&(o, e)| b == o || b == e)?;
    balance(from, open, close, b == open, 0)
}

/// From `at` towards the end (`fwd`) or the start of the text, the bracket
/// that brings `depth` back to 0.
pub fn balance(at: P, open: char, close: char, fwd: bool, mut depth: i32) -> Option<P> {
    let (more, less) = if fwd { (open, close) } else { (close, open) };
    let mut l = at.l;
    for k in 0..REACH {
        let s = line(l);
        let mut step = |i: usize, c: char| {
            if c == more {
                depth += 1;
            } else if c == less {
                depth -= 1;
                return (depth <= 0).then_some(p(l, i));
            }
            None
        };
        let hit = if fwd {
            let from = if k == 0 { at.c } else { 0 };
            s[from..]
                .char_indices()
                .find_map(|(i, c)| step(from + i, c))
        } else {
            let to = if k == 0 {
                next_in(&s, at.c.min(s.len()))
            } else {
                s.len()
            };
            s[..to].char_indices().rev().find_map(|(i, c)| step(i, c))
        };
        if hit.is_some() {
            return hit;
        }
        l = if fwd {
            Some(l + 1).filter(|&l| l <= last())
        } else {
            l.checked_sub(1)
        }?;
    }
    None
}

/// The bracket around `at`: its closing one if `fwd`.
pub fn unmatched(at: P, open: char, fwd: bool) -> Option<P> {
    let close = PAIRS.iter().find(|b| b.0 == open).map_or('>', |b| b.1);
    let mut from = at;
    if fwd {
        if ch(from) == Some(open) || ch(from) == Some(close) {
            inc(&mut from);
        }
    } else if ch(from) == Some(open) || ch(from) == Some(close) {
        (dec(&mut from) != -1).then_some(())?;
    }
    balance(from, open, close, fwd, 1)
}

/// [`inc`], not stopping on a line's end.
pub fn incl(at: &mut P) -> i32 {
    let r = inc(at);
    if r >= 1 && at.c > 0 { inc(at) } else { r }
}

/// [`dec`], not stopping on a line's end.
pub fn decl(at: &mut P) -> i32 {
    let r = dec(at);
    if r == 1 && at.c > 0 { dec(at) } else { r }
}

fn white(at: P) -> bool {
    matches!(ch(at), Some(' ' | '\t'))
}

/// Whether a paragraph starts at the start of `at`'s line: at an empty one.
fn paragraph_at(at: P) -> bool {
    at.c == 0 && len(at.l) == 0
}

/// The next (`fwd`) or previous sentence's start. As Vim finds them: one
/// ends at `.`, `!` or `?`, with closing brackets and quotes after it,
/// before a blank or a line's end; an empty line is one too.
pub fn sentence(from: P, fwd: bool) -> Option<P> {
    let step = |at: &mut P| if fwd { incl(at) } else { decl(at) };
    let closes = |c: Option<char>| matches!(c, Some(')' | ']' | '"' | '\''));
    let stops = |c: Option<char>| matches!(c, Some('.' | '!' | '?'));
    let before = from;
    let mut at = from;
    loop {
        let mut skip = true;
        'found: {
            if ch(at).is_none() {
                // Off the empty lines.
                while step(&mut at) != -1 && ch(at).is_none() {}
                if fwd {
                    break 'found;
                }
            } else if fwd && paragraph_at(at) {
                if at.l == last() {
                    return None;
                }
                at = p(at.l + 1, 0);
                break 'found;
            } else if !fwd {
                decl(&mut at);
            }
            // Back over the blanks and the end of the sentence before.
            let mut dot = false;
            while white(at) || stops(ch(at)) || closes(ch(at)) {
                let mut back = at;
                if decl(&mut back) == -1 || (fwd && len(back.l) == 0) || dot {
                    break;
                }
                dot |= stops(ch(at));
                if closes(ch(at)) && !stops(ch(back)) && !closes(ch(back)) {
                    break;
                }
                decl(&mut at);
            }
            let first = at.l;
            loop {
                if ch(at).is_none() || paragraph_at(at) {
                    if !fwd && at.l != first {
                        at = p(at.l + 1, 0);
                    }
                    break;
                }
                if stops(ch(at)) {
                    let mut end = at;
                    let mut over = false;
                    loop {
                        if inc(&mut end) == -1 {
                            over = true;
                            break;
                        }
                        if !closes(ch(end)) {
                            break;
                        }
                    }
                    if over || ch(end).is_none() || white(end) {
                        at = end;
                        if ch(at).is_none() {
                            inc(&mut at);
                        }
                        break;
                    }
                }
                // On to the line's next such character, or off the line.
                let s = line(at.l);
                let stop = |c| matches!(c, '.' | '!' | '?');
                if fwd {
                    let rest = &s[next_in(&s, at.c)..];
                    at.c = match rest.find(stop) {
                        Some(i) => prev_in(&s, s.len() - rest.len() + i),
                        None => prev_in(&s, s.len()),
                    };
                } else {
                    at.c = s[..at.c].rfind(stop).map_or(0, |i| next_in(&s, i));
                }
                if step(&mut at) == -1 {
                    skip = false;
                    break;
                }
            }
        }
        while skip && white(at) && incl(&mut at) != -1 {}
        if at != before {
            return Some(at);
        }
        // Where it began: from one character on.
        if step(&mut at) == -1 {
            return None;
        }
    }
}

/// The last match before `end`, reading back in growing steps.
fn last_before(re: &Re, end: usize) -> Option<(usize, usize)> {
    let mut step = 16 * 1024;
    let mut to = end;
    let total = info(last()).next;
    while to > 0 {
        let from = to.saturating_sub(step);
        // A match may reach past the step it starts in.
        let mut best = None;
        let mut at = from;
        loop {
            let hits = d::buffer_search(&re.re, at, total.min(to + 64 * 1024), 512)?;
            let n = hits.len();
            for h in &hits {
                let (s, e) = re.span(h);
                if s < to {
                    best = Some((s, e));
                }
                at = h[0]?.1.max(h[0]?.0 + 1);
            }
            if n < 512 || at >= to {
                break;
            }
        }
        if best.is_some() {
            return best;
        }
        to = from;
        step *= 4;
    }
    None
}

/// The `n`th match from byte `from`, wrapping around. `here` lets one at
/// `from` count.
pub fn search(re: &Re, from: usize, fwd: bool, n: usize, here: bool) -> Option<(usize, usize)> {
    let total = info(last()).next;
    let end = info(last()).end;
    let mut pos = from;
    let mut found = None;
    for k in 0..n {
        let first_here = here && k == 0;
        let hit = if fwd {
            let start = if first_here { pos } else { pos + 1 };
            let next = |start: usize, stop: usize| {
                let mut at = start;
                loop {
                    let h = d::buffer_search(&re.re, at.min(total), stop, 1)?
                        .into_iter()
                        .next()?;
                    let (s, e) = re.span(&h);
                    // Nothing matches after the last line.
                    if s > end || (s == end && s > info(last()).start) && s == e {
                        return None;
                    }
                    if s >= start {
                        return Some((s, e));
                    }
                    at = h[0]?.0 + 1;
                }
            };
            next(start, total).or_else(|| next(0, total))
        } else {
            let stop = if first_here { pos + 1 } else { pos };
            last_before(re, stop).or_else(|| last_before(re, total))
        };
        let (s, e) = hit?;
        pos = s;
        found = Some((s, e));
    }
    found
}
