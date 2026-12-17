//! Text objects: the text `iw`, `a(`, `ip` and the others name.

use crate::motion::{balance, decl, incl, sentence as to_sentence, unmatched};
use crate::text::*;

/// An object's text.
#[derive(Clone, Copy, Debug)]
pub enum Obj {
    /// Up to, not including, the second place.
    Chars(P, P),
    /// Whole lines, both ends included.
    Lines(usize, usize),
}

/// The object `which` (after `i`, or `a` if `around`) at `at`.
pub fn find(which: &str, around: bool, at: P, count: usize) -> Option<Obj> {
    let c = which.chars().next().filter(|_| which.chars().count() == 1);
    match c? {
        'w' => word(at, around, count, false),
        'W' => word(at, around, count, true),
        'p' => paragraph(at.l, around, count),
        's' => sentence(at, around, count),
        '(' => pair(at, '(', ')', around, count, true),
        ')' => pair(at, '(', ')', around, count, false),
        '[' => pair(at, '[', ']', around, count, true),
        ']' => pair(at, '[', ']', around, count, false),
        '{' | 'o' => pair(at, '{', '}', around, count, true),
        '}' => pair(at, '{', '}', around, count, false),
        'B' => braces(at, around, count),
        '<' => pair(at, '<', '>', around, count, true),
        '>' => pair(at, '<', '>', around, count, false),
        'b' => ['(', '[', '{']
            .into_iter()
            .filter_map(|o| covering(at, o, count))
            .max_by_key(|e| e.0)
            .or_else(|| next_pair(at, &['(', '[', '{']))
            .map(|e| inside(e, around, false)),
        q @ ('"' | '\'' | '`') if count > 1 => beyond(&q.to_string(), around, at, count - 1, false),
        q @ ('"' | '\'' | '`') => quote(at, q, around),
        'q' => ['"', '\'', '`']
            .into_iter()
            .filter_map(|q| quote(at, q, around))
            .min_by_key(|o| match *o {
                Obj::Chars(s, e) => (s > at, if s > at { s.c } else { e.c - s.c }),
                Obj::Lines(..) => (true, usize::MAX),
            }),
        't' => tag(at, around, count),
        'a' => argument(at, around, count),
        'e' => Some(Obj::Lines(0, last())),
        'i' => indented(at.l, around),
        _ => None,
    }
}

fn run(s: &str, c: usize, big: bool) -> (usize, usize) {
    let k = class(s[c..].chars().next(), big);
    let mut start = c;
    while start > 0 {
        let b = prev_in(s, start);
        if class(s[b..].chars().next(), big) != k {
            break;
        }
        start = b;
    }
    let mut end = c;
    while end < s.len() && class(s[end..].chars().next(), big) == k {
        end = next_in(s, end);
    }
    (start, end)
}

fn word(at: P, around: bool, count: usize, big: bool) -> Option<Obj> {
    let s = line(at.l);
    if s.is_empty() {
        return Some(Obj::Chars(at, at));
    }
    let on_blank = cls(at, big) == 0;
    let (mut start, mut end) = run(&s, at.c, big);
    if !around {
        for _ in 1..count {
            if end >= s.len() {
                break;
            }
            end = run(&s, end, big).1;
        }
        return Some(Obj::Chars(p(at.l, start), p(at.l, end)));
    }
    let mut white = false;
    for k in 0..count {
        if k > 0 {
            if end >= s.len() {
                break;
            }
            end = run(&s, end, big).1;
        }
        if end < s.len() && (on_blank || class(s[end..].chars().next(), big) == 0) {
            end = run(&s, end, big).1;
            white = true;
        } else {
            white = on_blank;
        }
    }
    if !white {
        // No blanks after it: those before.
        start = s[..start].trim_end_matches([' ', '\t']).len();
        // Not a line's indent.
        if start == 0 {
            start = run(&s, at.c, big).0;
        }
    }
    Some(Obj::Chars(p(at.l, start), p(at.l, end)))
}

fn paragraph(l: usize, around: bool, count: usize) -> Option<Obj> {
    let is_blank = |l: usize| blank(&line(l));
    let here = is_blank(l);
    // The first and last of the lines alike around one.
    let top = |l: usize| nearest(l, false, Look::Blank(!is_blank(l))).map_or(0, |l| l + 1);
    let grow = |l: usize| nearest(l, true, Look::Blank(!is_blank(l))).map_or(last(), |l| l - 1);
    let mut s = top(l);
    let mut e = grow(l);
    let mut extra = count - 1;
    if around {
        extra = 2 * count - 1;
    }
    for k in 0..extra {
        if e >= last() {
            // No blank lines after it: those before.
            if around && k == extra - 1 && !here {
                if s > 0 && is_blank(s - 1) {
                    s = top(s - 1);
                }
                break;
            }
            if around { return None } else { break }
        }
        e = grow(e + 1);
    }
    Some(Obj::Lines(s, e))
}

fn white(at: P) -> bool {
    matches!(ch(at), Some(' ' | '\t'))
}

/// Back to the first of the blanks before `at`.
fn first_blank(at: &mut P) {
    while decl(at) != -1 {
        if !white(*at) {
            incl(at);
            break;
        }
    }
}

/// `is`, `as`: a sentence, the blanks between two counting as one for
/// `is`.
fn sentence(at: P, around: bool, count: usize) -> Option<Obj> {
    let mut next = at;
    while white(next) && incl(&mut next) != -1 {}
    let following = to_sentence(at, true);
    // On the blanks before a sentence.
    let on_blank = following == Some(next) && white(at);
    let mut end = following.unwrap_or_else(|| p(last(), len(last())));
    let mut start = at;
    if on_blank {
        first_blank(&mut start);
    } else {
        start = if following.is_some() {
            to_sentence(end, false)
        } else {
            to_sentence(at, false)
        }
        .unwrap_or(p(0, 0));
        end = start;
    }
    let mut parts = if around { count * 2 } else { count };
    if on_blank && !around {
        parts -= 1;
    }
    if parts == 0 {
        decl(&mut end);
    }
    // On from sentence to blanks and to the next sentence.
    let mut at_start = true;
    while parts > 0 {
        parts -= 1;
        end = to_sentence(end, true).unwrap_or_else(|| p(last(), len(last())));
        if at_start {
            first_blank(&mut end);
        }
        if parts == 0 || at_start {
            decl(&mut end);
        }
        at_start = !at_start;
    }
    if around {
        if on_blank {
            first_blank(&mut end);
            if white(end) {
                decl(&mut end);
            }
        } else if !white(end) {
            first_blank(&mut start);
        }
    }
    // The line break after it too.
    incl(&mut end);
    Some(Obj::Chars(start, end))
}

type Ends = (P, P);

/// The `count`th pair of `open` around `at`: its brackets.
fn covering(at: P, open: char, count: usize) -> Option<Ends> {
    let close = closing(open);
    let mut start = at;
    if ch(at) != Some(open) {
        start = if ch(at) == Some(close) {
            balance(at, open, close, false, 0)?
        } else {
            unmatched(at, open, false)?
        };
    }
    for _ in 1..count {
        start = unmatched(start, open, false)?;
    }
    Some((start, balance(start, open, close, true, 0)?))
}

fn closing(open: char) -> char {
    match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        _ => '>',
    }
}

/// How far ahead an object is looked for when none is around the cursor.
const AHEAD: usize = 500;

fn next_pair(at: P, opens: &[char]) -> Option<Ends> {
    for l in at.l..=last().min(at.l + AHEAD) {
        let s = line(l);
        let from = if l == at.l { at.c } else { 0 };
        for (i, c) in s[from..].char_indices() {
            if opens.contains(&c) {
                let open = p(l, from + i);
                if let Some(end) = balance(open, c, closing(c), true, 0) {
                    return Some((open, end));
                }
            }
        }
    }
    None
}

/// What is between the brackets, or with them; `trim` leaves the blanks
/// at the edges out.
fn inside((open, close): Ends, around: bool, trim: bool) -> Obj {
    if around {
        return Obj::Chars(open, next(close));
    }
    let (mut s, mut e) = (next(open), close);
    if trim {
        let blank_at = |at: P| ch(at).is_none_or(|c| c.is_whitespace());
        while s < e && blank_at(s) {
            if inc(&mut s) == -1 {
                break;
            }
        }
        while e > s {
            let mut b = e;
            dec(&mut b);
            if !blank_at(b) {
                break;
            }
            e = b;
        }
    }
    Obj::Chars(s, e)
}

/// The `count`th object `which` that starts after `at`, or ends before it
/// (`before`): `in(`, `al"`.
pub fn beyond(which: &str, around: bool, at: P, count: usize, before: bool) -> Option<Obj> {
    let (opens, quotes): (&[char], &[char]) = match which {
        "(" | ")" => (&['('], &[]),
        "[" | "]" => (&['['], &[]),
        "{" | "}" | "B" => (&['{'], &[]),
        "<" | ">" => (&['<'], &[]),
        "b" => (&['(', '[', '{'], &[]),
        "\"" => (&[], &['"']),
        "'" => (&[], &['\'']),
        "`" => (&[], &['`']),
        "q" => (&[], &['"', '\'', '`']),
        _ => return None,
    };
    let trim = matches!(which, "(" | "[" | "{" | "<");
    let mut found: Vec<Ends> = Vec::new();
    let mut l = at.l;
    for _ in 0..AHEAD {
        let s = line(l);
        for (i, c) in s.char_indices() {
            let here = p(l, i);
            if before && opens.iter().any(|&o| closing(o) == c) && here < at {
                let open = opens
                    .iter()
                    .copied()
                    .find(|&o| closing(o) == c)
                    .unwrap_or(c);
                found.extend(balance(here, open, c, false, 0).map(|o| (o, here)));
            } else if !before && opens.contains(&c) && here > at {
                found.extend(balance(here, c, closing(c), true, 0).map(|e| (here, e)));
            }
        }
        for &q in quotes {
            found.extend(
                strings(l, q)
                    .into_iter()
                    .filter(|e| if before { e.1 < at } else { e.0 > at }),
            );
        }
        if found.len() >= count {
            break;
        }
        match if before {
            l.checked_sub(1)
        } else {
            Some(l + 1).filter(|&l| l <= last())
        } {
            Some(to) => l = to,
            None => break,
        }
    }
    if before {
        sort(&mut found, |a, b| b.1.cmp(&a.1));
    } else {
        sort(&mut found, |a, b| a.cmp(b));
    }
    let ends = found.into_iter().nth(count - 1)?;
    Some(inside(ends, around, trim))
}

fn pair(at: P, open: char, _close: char, around: bool, count: usize, trim: bool) -> Option<Obj> {
    let ends = covering(at, open, count).or_else(|| next_pair(at, &[open]))?;
    if around && trim {
        return Some(inside(ends, true, false));
    }
    Some(inside(ends, around, trim))
}

/// `iB`, `aB`: the braces' whole lines, if what is between them has lines
/// of its own.
fn braces(at: P, around: bool, count: usize) -> Option<Obj> {
    let (open, close) = covering(at, '{', count)?;
    let own_lines = blank(&line(open.l)[next(open).c..]) && blank(&line(close.l)[..close.c]);
    if !around && close.l > open.l + 1 && own_lines {
        return Some(Obj::Lines(open.l + 1, close.l - 1));
    }
    Some(inside((open, close), around, false))
}

/// The pair of brackets or quotes `c` names, for the surround keys: its
/// ends, and the blanks inside them if `c` is an opening bracket.
pub fn surrounding(at: P, c: char) -> Option<(Ends, Ends)> {
    let whole = |o: Obj| match o {
        Obj::Chars(s, e) => (s, e),
        Obj::Lines(a, b) => (p(a, 0), p(b, len(b))),
    };
    match c {
        '(' | '[' | '{' | '<' => {
            let (o, e) = covering(at, c, 1).or_else(|| next_pair(at, &[c]))?;
            let (s, t) = whole(inside((o, e), false, true));
            Some(((o, s), (t, next(e))))
        }
        ')' | ']' | '}' | '>' | 'b' => {
            let opens: &[char] = match c {
                ')' => &['('],
                ']' => &['['],
                '}' => &['{'],
                '>' => &['<'],
                _ => &['(', '[', '{'],
            };
            let (o, e) = opens
                .iter()
                .filter_map(|&o| covering(at, o, 1))
                .max_by_key(|e| e.0)
                .or_else(|| next_pair(at, opens))?;
            Some(((o, next(o)), (e, next(e))))
        }
        't' => {
            let (os, oe, cs, ce) = tags(at, 1)?;
            Some(((os, oe), (cs, ce)))
        }
        'f' => {
            // A call: its name and brackets.
            let (o, e) = covering(at, '(', 1).or_else(|| next_pair(at, &['(']))?;
            let s = line(o.l);
            let name = s[..o.c]
                .trim_end_matches(|c: char| c.is_alphanumeric() || "_.:".contains(c))
                .len();
            Some(((p(o.l, name), next(o)), (e, next(e))))
        }
        'q' => ['"', '\'', '`']
            .into_iter()
            .filter_map(|q| quoted(at, q))
            .min_by_key(|e| (e.0 > at, e.1.c - e.0.c))
            .map(|(s, e)| ((s, next(s)), (e, next(e)))),
        c if !c.is_alphanumeric() => {
            let (s, e) = quoted(at, c)?;
            Some(((s, next(s)), (e, next(e))))
        }
        _ => None,
    }
}

/// Where the `q`s on line `l` are, one after the other as pairs.
fn strings(l: usize, q: char) -> Vec<Ends> {
    quotes(l, q)
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[open, close]| (p(l, open), p(l, close)))
        .collect()
}

/// The columns of the `q`s on line `l` that no backslash is before.
fn quotes(l: usize, q: char) -> Vec<usize> {
    let s = line(l);
    let mut places = Vec::new();
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == q {
            places.push(i);
        }
    }
    places
}

/// The `q`s around the cursor on its line, else the next two.
fn quoted(at: P, q: char) -> Option<Ends> {
    let places = quotes(at.l, q);
    let pair = places
        .as_chunks::<2>()
        .0
        .iter()
        .find(|w| at.c <= w[1])
        .map(|w| &w[..]);
    // Between two strings: what is between them (as `ci"` does with an
    // odd quote before the cursor).
    let pair = pair.or_else(|| places.windows(2).rfind(|w| w[0] <= at.c && at.c <= w[1]));
    pair.map(|w| (p(at.l, w[0]), p(at.l, w[1])))
}

fn quote(at: P, q: char, around: bool) -> Option<Obj> {
    let (s, e) = quoted(at, q)?;
    if !around {
        return Some(Obj::Chars(next(s), e));
    }
    Some(Obj::Chars(s, next(e)))
}

/// The `count`th element around `at`: its opening tag's ends and its
/// closing tag's.
fn tags(at: P, count: usize) -> Option<(P, P, P, P)> {
    // The tags of the lines near it, in order.
    let (lo, hi) = (at.l.saturating_sub(2000), (at.l + 2000).min(last()));
    let mut open: Vec<(String, P, P)> = Vec::new();
    let mut around = Vec::new();
    let mut l = lo;
    while l <= hi {
        let s = line(l);
        let mut c = 0;
        while let Some(i) = s[c..].find('<').map(|i| c + i) {
            c = i + 1;
            let rest = &s[c..];
            let close = rest.starts_with('/');
            let name: String = rest
                .trim_start_matches('/')
                .chars()
                .take_while(|c| c.is_alphanumeric() || "-_:.".contains(*c))
                .collect();
            let Some(end) = rest.find('>').filter(|_| !name.is_empty()) else {
                continue;
            };
            let (from, to) = (p(l, i), p(l, c + end + 1));
            if close {
                if let Some(k) = open.iter().rposition(|t| t.0 == name) {
                    let (_, s, e) = open.swap_remove(k);
                    open.truncate(k);
                    if s <= at && at < to {
                        around.push((s, e, from, to));
                    }
                }
            } else if !rest[..end].ends_with('/') {
                open.push((name, from, to));
            }
            c += end + 1;
        }
        l += 1;
    }
    around.into_iter().nth(count - 1)
}

fn tag(at: P, around: bool, count: usize) -> Option<Obj> {
    let (os, oe, cs, ce) = tags(at, count)?;
    Some(if around {
        Obj::Chars(os, ce)
    } else {
        Obj::Chars(oe, cs)
    })
}

/// The argument at `at`, between its brackets and commas. `around` takes
/// one comma with it; a count goes on to later ones.
fn argument(at: P, around: bool, count: usize) -> Option<Obj> {
    let (open, close) = ['(', '[', '{']
        .into_iter()
        .filter_map(|o| {
            covering(at, o, 1).and_then(|e| {
                // On a bracket: the list it opens or closes.
                (e.0 <= at && at <= e.1).then_some(e)
            })
        })
        .max_by_key(|e| e.0)
        .or_else(|| next_pair(at, &['(', '[', '{']))?;
    let mut commas = vec![open];
    let mut depth = 0;
    let mut quote = None;
    let mut here = next(open);
    while here < close {
        match (ch(here), quote) {
            (Some('\\'), Some(_)) => {
                inc(&mut here);
            }
            (c, Some(q)) if c == Some(q) => quote = None,
            (_, Some(_)) => {}
            (Some(c @ ('"' | '\'')), None) => quote = Some(c),
            (Some('(' | '[' | '{'), None) => depth += 1,
            (Some(')' | ']' | '}'), None) => depth -= 1,
            (Some(','), None) if depth == 0 => commas.push(here),
            _ => {}
        }
        if inc(&mut here) == -1 {
            break;
        }
    }
    commas.push(close);
    let k = commas.windows(2).position(|w| at <= w[1]).unwrap_or(0) + count - 1;
    if k + 1 >= commas.len() {
        return None;
    }
    let (from, to) = (commas[k], commas[k + 1]);
    let Obj::Chars(s, e) = inside((from, to), false, true) else {
        return None;
    };
    if !around {
        return Some(Obj::Chars(s, e));
    }
    // The comma before it; the first has only one after it.
    Some(match (from == open, to == close) {
        (true, true) => Obj::Chars(s, e),
        (true, false) => Obj::Chars(s, next(to)),
        _ => Obj::Chars(from, e),
    })
}

/// The lines indented at least as the cursor's; `around` takes the line
/// above them.
fn indented(l: usize, around: bool) -> Option<Obj> {
    let depth = |l: usize| vcol(p(l, indent(l).len()));
    let want = depth(l);
    let inner = |l: usize| blank(&line(l)) || depth(l) >= want;
    let (mut s, mut e) = (l, l);
    while s > 0 && inner(s - 1) {
        s -= 1;
    }
    while e < last() && inner(e + 1) {
        e += 1;
    }
    while e > l && blank(&line(e)) {
        e -= 1;
    }
    while s < l && blank(&line(s)) {
        s += 1;
    }
    Some(Obj::Lines(if around { s.saturating_sub(1) } else { s }, e))
}
