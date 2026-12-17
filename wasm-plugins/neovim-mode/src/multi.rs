//! Multicursors: `Q` puts one here, `zq{motion}` one wherever the motion
//! stops. They stay put while the primary cursor moves (`q=` makes them
//! follow), and every command acts at each of them.

use flash_wasm_sdk as d;

use crate::engine::*;
use crate::motion::How;
use crate::ops::{self, Region, target};
use crate::text::*;
use crate::visual::{self, LastVisual};

/// Cursors `zq` places at most.
const MAX: usize = 10_000;

fn report(n: usize) {
    say(&format!("{n} multicursor{}", if n == 1 { "" } else { "s" }));
}

/// `Q`: puts a cursor here, or takes the one here away; `1Q` only puts,
/// `2Q` only takes.
pub fn toggle(st: &mut St, count: Option<usize>) {
    st.here = match count {
        Some(n) => n == 1,
        None => !st.here,
    };
    let c = cursors();
    let n = c.at.len() - 1 + usize::from(st.here);
    st.follow = n == 0;
    st.placed = if n == 0 { Vec::new() } else { c.offs() };
    report(n);
}

/// Puts cursors at `places` too, the primary staying at `primary`.
pub fn put(st: &mut St, mut places: Vec<P>, primary: P, follow: bool) {
    let primary = clamp(primary);
    if !st.follow {
        let old = cursors();
        let kept = old.at.iter().enumerate();
        places.extend(
            kept.filter(|(i, _)| *i != old.primary || st.here)
                .map(|(_, &a)| a),
        );
    }
    sort(&mut places, P::cmp);
    places.dedup();
    places.truncate(MAX);
    let n = places.len();
    st.here = places.contains(&primary);
    st.follow = follow;
    if !st.here {
        places.push(primary);
        sort(&mut places, P::cmp);
    }
    let main = places.iter().position(|&a| a == primary).unwrap_or(0);
    let offs: Vec<usize> = places.iter().map(|&a| off(a)).collect();
    set_points(&offs, &[], main);
    st.placed = offs;
    report(n);
}

/// `zq{motion}`: a cursor wherever the motion, made again and again,
/// stops; for a search, on every match. In visual mode only inside the
/// selection.
pub fn place(st: &mut St, pend: Pend) {
    let joined = pend.joined();
    if matches!(joined.as_str(), "/" | "?") && pend.input.is_none() {
        return ops::ask_pattern(st, &joined, pend);
    }
    let mut here = primary();
    let mut limits = vec![(here, p(last(), len(last()) + 1))];
    let visual = st.vis.is_some();
    if let Some((regions, pairs, c, _)) = visual::regions(st) {
        here = pairs[c.primary].1;
        limits = match &regions[c.primary] {
            Region::Chars(s, e) => vec![(*s, *e)],
            Region::Lines(a, b) => vec![(p(*a, 0), p(*b, len(*b) + 1))],
            Region::Block(rows) => rows.iter().map(|&(l, s, e)| (p(l, s), p(l, e))).collect(),
        };
        visual::leave(st, &pairs);
    }
    match joined.as_str() {
        "n" | "N" | "g n" | "g N" => return on_matches(st, here, &limits, visual, true),
        "*" | "#" | "g *" | "g #" | "/" | "?" => {
            // Sets the pattern.
            let _ = target(st, &pend, here, How::default());
            return on_matches(st, here, &limits, visual, false);
        }
        _ => {}
    }
    let mut places = Vec::new();
    for (start, end) in limits {
        let first = places.len();
        let mut a = clamp(start);
        let mut goal = None;
        places.push(a);
        while places.len() < MAX {
            let how = How {
                count: pend.count(),
                op: None,
                visual: false,
                goal,
            };
            let Some(g) = target(st, &pend, a, how) else {
                break;
            };
            let to = clamp(g.to);
            if to <= a || to >= end {
                break;
            }
            goal = g.goal;
            a = to;
            places.push(a);
        }
        // A motion that goes nowhere from here places nothing.
        if places.len() == first + 1 && !visual {
            places.pop();
        }
    }
    if !places.is_empty() {
        put(st, places, here, false);
    }
}

/// A cursor on every match of the search pattern; `gv` then selects each
/// match.
fn on_matches(st: &mut St, here: P, limits: &[(P, P)], visual: bool, near: bool) {
    let Some(re) = st.searched() else { return };
    let hits = d::buffer_search(&re.re, 0, info(last()).next, MAX).unwrap_or_default();
    let mut spans: Vec<(P, P)> = hits
        .iter()
        .map(|h| re.span(h))
        .filter(|(s, e)| e > s)
        .map(|(s, e)| (at(s), at(e)))
        .collect();
    if visual {
        spans.retain(|s| limits.iter().any(|l| s.0 >= l.0 && s.0 < l.1));
    }
    let Some(first) = spans.first() else {
        return st.not_found();
    };
    // From a match's own start, so every cursor is at the same place in
    // its match.
    let to = match spans.iter().find(|s| s.0 <= here && here < s.1) {
        Some(s) => s.0,
        None if near => here,
        None => spans.iter().find(|s| s.0 >= here).unwrap_or(first).0,
    };
    put(st, spans.iter().map(|s| s.0).collect(), to, false);
    let ranges: Vec<(usize, usize)> = spans.iter().map(|&(s, e)| (off(s), off(left(e)))).collect();
    if let [(s, e)] = ranges[..] {
        d::mark_set("visual-anchor", true, s);
        d::mark_set("visual-cursor", true, e);
    }
    st.selected(LastVisual {
        kind: Shape::Chars,
        ranges,
        cols: spans.first().map_or((0, 0), |&(s, e)| (s.c, left(e).c)),
        dollar: false,
    });
}

/// Leaves only the primary cursor. What each cursor yanked becomes one
/// text, a line each.
pub fn clear(st: &mut St) {
    let c = cursors();
    if c.at.len() > 1 || st.here {
        st.placed = c.offs();
        for name in ['"', '+'] {
            if name == '+' && !st.clip {
                continue;
            }
            if let Some(r) = st.read_one(name).filter(|r| r.pieces.len() > 1) {
                let line = |p: &String| format!("{}\n", p.trim_end_matches('\n'));
                let all = Reg {
                    pieces: vec![r.pieces.iter().map(line).collect()],
                    shape: Shape::Lines,
                };
                st.write_reg(name, &all);
            }
        }
        d::run_command("keep-primary", "");
    }
    st.here = false;
    st.follow = true;
}

/// `gQ`: the last cursors again.
pub fn restore(st: &mut St) {
    if cursors().at.len() > 1 || st.here || st.placed.is_empty() {
        return;
    }
    let places: Vec<P> = st.placed.iter().map(|&o| clamp(at(o))).collect();
    let main = places[places.len() - 1];
    put(st, places, main, false);
}

/// `]C`, `[C`: to the next or previous multicursor, around the text's end.
pub fn next(st: &mut St, fwd: bool, n: usize) {
    let c = cursors();
    let here = c.at[c.primary];
    let mut places = c.at.clone();
    if places.len() == 1 {
        places.extend(st.placed.iter().map(|&o| clamp(at(o))));
        sort(&mut places, P::cmp);
        places.dedup();
    }
    let len = places.len();
    if len < 2 {
        return;
    }
    let i = places.iter().position(|&a| a == here).unwrap_or(0);
    let to = places[if fwd {
        (i + n) % len
    } else {
        (i + len - n % len) % len
    }];
    if c.at.len() == 1 {
        remember();
        return put_cursor(to);
    }
    // The primary leaves its place, which stays a cursor only if it was
    // one.
    if !st.here {
        places.retain(|&a| a != here);
    }
    st.here = true;
    let main = places.iter().position(|&a| a == to).unwrap_or(0);
    let offs: Vec<usize> = places.iter().map(|&a| off(a)).collect();
    set_points(&offs, &[], main);
}

/// `g C-a`: 1, 2, 3, … at the cursors, from the count on.
pub fn count_up(st: &mut St, from: usize, pend: Pend) {
    let c = cursors();
    if c.at.len() < 2 {
        return;
    }
    let number = |(i, &a): (usize, &P)| {
        let text = (from + i).to_string();
        let n = text.len();
        Change::one(off(a), off(a), text, n)
    };
    let changes = c.at.iter().enumerate().map(number).collect();
    finish_edit(st, changes, &c, pend);
}
