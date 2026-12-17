//! The focused buffer as lines: positions, characters and word classes.
//! The lines read last are kept until [`reset`], so a motion asks the host
//! for each line once.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::rc::Rc;

use flash_wasm_sdk as d;
use flash_wasm_sdk::LineInfo;

/// A place in the text: a line and a byte column in it. The column may be
/// the line's length (the line break, or the end of the text).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct P {
    pub l: usize,
    pub c: usize,
}

pub fn p(l: usize, c: usize) -> P {
    P { l, c }
}

/// Lines kept, each in the slot its number gives: more slots once two
/// lines want one, up to the most.
const SLOTS: usize = 64;
const MAX_SLOTS: usize = 16 * 1024;

type Entry = (usize, LineInfo, Rc<str>);

#[derive(Default)]
struct Cache {
    lines: Vec<Option<Entry>>,
    last: Option<usize>,
    tab: Option<usize>,
}

impl Cache {
    fn get(&self, l: usize) -> Option<&Entry> {
        let slot = l % self.lines.len().max(1);
        self.lines.get(slot)?.as_ref().filter(|e| e.0 == l)
    }

    fn put(&mut self, entry: Entry) {
        if self.lines.is_empty() {
            self.lines.resize(SLOTS, None);
        }
        let mut n = self.lines.len();
        if self.lines[entry.0 % n].is_some() && n < MAX_SLOTS {
            n *= 4;
            let old = std::mem::take(&mut self.lines);
            self.lines.resize(n, None);
            for e in old.into_iter().flatten() {
                let slot = e.0 % n;
                self.lines[slot] = Some(e);
            }
        }
        let slot = entry.0 % n;
        self.lines[slot] = Some(entry);
    }
}

thread_local! {
    static CACHE: Cell<&'static RefCell<Cache>> = Cell::new(leak());
}

/// State that a command cut off while it was borrowed can be replaced in:
/// the old one is given up, as nothing can tell what is right in it.
pub fn leak<T: Default>() -> &'static RefCell<T> {
    Box::leak(Box::default())
}

/// Forgets what was read: the text may have changed.
pub fn reset() {
    let cache = CACHE.get();
    match cache.try_borrow_mut() {
        Ok(mut c) => {
            c.lines.clear();
            c.last = None;
            c.tab = None;
        }
        Err(_) => CACHE.set(leak()),
    }
}

fn entry(l: usize) -> (LineInfo, Rc<str>) {
    if let Some(e) = CACHE.get().borrow().get(l) {
        return (e.1, e.2.clone());
    }
    let info = d::line_at(l).unwrap_or_default();
    let text: Rc<str> = d::buffer_slice(info.start, info.end)
        .unwrap_or_default()
        .into();
    CACHE.get().borrow_mut().put((l, info, text.clone()));
    (info, text)
}

pub fn line(l: usize) -> Rc<str> {
    entry(l).1
}

pub fn info(l: usize) -> LineInfo {
    if let Some(e) = CACHE.get().borrow().get(l).map(|e| e.1) {
        return e;
    }
    d::line_at(l).unwrap_or_default()
}

/// The last line. The empty line after a final line break is not one.
pub fn last() -> usize {
    if let Some(l) = CACHE.get().borrow().last {
        return l;
    }
    let mut last = d::buffer_line_count().saturating_sub(1);
    if last > 0 {
        let i = d::line_at(last).unwrap_or_default();
        if i.start == i.next {
            last -= 1;
        }
    }
    CACHE.get().borrow_mut().last = Some(last);
    last
}

pub fn tab_width() -> usize {
    if let Some(t) = CACHE.get().borrow().tab {
        return t;
    }
    let t = d::get_option("tab-width")
        .and_then(|v| v.parse().ok())
        .filter(|&t| t > 0)
        .unwrap_or(4);
    CACHE.get().borrow_mut().tab = Some(t);
    t
}

pub fn off(at: P) -> usize {
    let i = info(at.l);
    (i.start + at.c).min(i.end)
}

/// The place of byte `offset`.
pub fn at(offset: usize) -> P {
    let Some(i) = d::line_of(offset) else {
        let l = last();
        return p(l, len(l));
    };
    if i.line > last() {
        let l = last();
        return p(l, len(l));
    }
    p(i.line, offset.min(i.end) - i.start)
}

pub fn len(l: usize) -> usize {
    let i = info(l);
    i.end - i.start
}

/// Marks that join the character before them (accents, variation
/// selectors, joiners, skin tones): never a place of their own.
fn joins(ch: char) -> bool {
    matches!(ch as u32,
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A
        | 0x064B..=0x065F | 0x093C | 0x0941..=0x0948 | 0x094D | 0x0E31 | 0x0E34..=0x0E3A
        | 0x0E47..=0x0E4E | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x200D
        | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0x1F3FB..=0x1F3FF)
}

/// The column after the character at `c` of `s`.
pub fn next_in(s: &str, c: usize) -> usize {
    let mut joined = false;
    let mut n = c;
    for (i, ch) in s[c..].char_indices() {
        if i > 0 && !joins(ch) && !joined {
            return c + i;
        }
        joined = ch == '\u{200D}';
        n = c + i + ch.len_utf8();
    }
    n
}

/// The column of the character before `c` of `s`.
pub fn prev_in(s: &str, c: usize) -> usize {
    let mut n = c;
    while n > 0 {
        n -= 1;
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        let joined = s[n..].chars().next().is_some_and(joins);
        let after_joiner = s[..n].ends_with('\u{200D}');
        if !joined && !after_joiner {
            break;
        }
    }
    n
}

pub fn next(at: P) -> P {
    p(at.l, next_in(&line(at.l), at.c))
}

pub fn ch(at: P) -> Option<char> {
    line(at.l)[at.c..].chars().next()
}

/// `at` kept on a character: off the line break, into the text.
pub fn clamp(at: P) -> P {
    let l = at.l.min(last());
    let s = line(l);
    let mut c = at.c.min(s.len());
    while !s.is_char_boundary(c) {
        c -= 1;
    }
    if c == s.len() {
        c = prev_in(&s, c);
    }
    p(l, c)
}

/// The column of `l`'s first character that is not blank; its last one if
/// all are.
pub fn nonblank(l: usize) -> usize {
    let s = line(l);
    match s.find(|c| c != ' ' && c != '\t') {
        Some(c) => c,
        None => prev_in(&s, s.len()),
    }
}

/// `l`'s leading blanks.
pub fn indent(l: usize) -> String {
    let s = line(l);
    let n = s.find(|c| c != ' ' && c != '\t').unwrap_or(s.len());
    s[..n].to_owned()
}

pub fn blank(s: &str) -> bool {
    s.chars().all(|c| c == ' ' || c == '\t')
}

/// Display width of one character starting at column `at`.
fn width(ch: char, at: usize, tab: usize) -> usize {
    match ch {
        '\t' => tab - at % tab,
        c if joins(c) => 0,
        c => match c as u32 {
            0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1F64F
            | 0x1F900..=0x1F9FF
            | 0x20000..=0x3FFFD => 2,
            _ => 1,
        },
    }
}

/// The display column of `at`.
pub fn vcol(at: P) -> usize {
    let (s, tab) = (line(at.l), tab_width());
    s[..at.c].chars().fold(0, |v, c| v + width(c, v, tab))
}

/// The first and last display columns of the character at `at`.
pub fn vcols(at: P) -> (usize, usize) {
    let v = vcol(at);
    let w = ch(at).map_or(1, |c| width(c, v, tab_width())).max(1);
    (v, v + w - 1)
}

/// The column of `l`'s character covering display column `want`; the
/// line's length past its end.
pub fn col_at(l: usize, want: usize) -> usize {
    let (s, tab) = (line(l), tab_width());
    let mut v = 0;
    for (i, c) in s.char_indices() {
        let w = width(c, v, tab);
        if w > 0 && want < v + w {
            return i;
        }
        v += w;
    }
    s.len()
}

/// A character's word class: 0 blank, 1 punctuation, 2 word. With `big`
/// (WORDs) everything not blank is one class.
pub fn class(c: Option<char>, big: bool) -> u8 {
    match c {
        None | Some(' ' | '\t' | '\0') => 0,
        Some(_) if big => 2,
        Some(c) if c == '_' || c.is_alphanumeric() => 2,
        Some(_) => 1,
    }
}

pub fn cls(at: P, big: bool) -> u8 {
    class(ch(at), big)
}

/// One place on, over line breaks: 0 on this line, 2 onto its end, 1 onto
/// the next line, -1 at the end of the text.
pub fn inc(at: &mut P) -> i32 {
    let s = line(at.l);
    if at.c < s.len() {
        at.c = next_in(&s, at.c);
        return if at.c < s.len() { 0 } else { 2 };
    }
    if at.l < last() {
        *at = p(at.l + 1, 0);
        return 1;
    }
    -1
}

/// One place back: 0 on this line, 1 onto the end of the line before, -1
/// at the start of the text.
pub fn dec(at: &mut P) -> i32 {
    if at.c > 0 {
        at.c = prev_in(&line(at.l), at.c);
        return 0;
    }
    if at.l > 0 {
        *at = p(at.l - 1, len(at.l - 1));
        return 1;
    }
    -1
}

/// What [`nearest`] looks for in a line.
#[derive(Clone, Copy)]
pub enum Look {
    /// Nothing but blanks, or something else.
    Blank(bool),
    /// No characters at all, or some.
    Empty(bool),
}

/// The nearest line from `l` on (`fwd`) or back that is as `look` says.
/// The editor searches once the near lines had none: a file may be long.
pub fn nearest(l: usize, fwd: bool, look: Look) -> Option<usize> {
    const NEAR: usize = 64;
    let fits = |l: usize| match look {
        Look::Blank(want) => blank(&line(l)) == want,
        Look::Empty(want) => (len(l) == 0) == want,
    };
    let near = if fwd {
        (l + NEAR).min(last() + 1)
    } else {
        (l + 1).saturating_sub(NEAR)
    };
    let found = if fwd {
        (l..near).find(|&l| fits(l))
    } else {
        (near..=l).rev().find(|&l| fits(l))
    };
    if found.is_some() || (fwd && near > last()) || (!fwd && near == 0) {
        return found;
    }
    let re = match look {
        Look::Blank(true) => r"(?m)^[ \t]*$",
        Look::Blank(false) => r"(?m)^[ \t]*[^ \t\n]",
        Look::Empty(true) => "(?m)^$",
        Look::Empty(false) => r"(?m)^[^\n]",
    };
    // The first one starting in lines `a..b`.
    let first = |a: usize, b: usize| {
        let found = d::buffer_search(re, info(a).start, info(b - 1).next, 1)?;
        let (s, _) = (*found.first()?.first()?)?;
        Some(at(s).l).filter(|l| (a..b).contains(l))
    };
    if fwd {
        return first(near, last() + 1);
    }
    // Back: the last one, by halves.
    let (mut a, mut b) = (0, near);
    let mut best = first(a, b)?;
    while best + 1 < b {
        a = best + 1;
        let mid = a + (b - a) / 2;
        match first(mid, b).or_else(|| if mid > a { first(a, mid) } else { None }) {
            Some(l) if l >= mid => best = l,
            Some(l) => (best, b) = (l, mid),
            None => break,
        }
    }
    Some(best)
}

/// The order that sorts `n` items as `by` compares two of them; equal ones
/// stay in order. One sort for every kind of item: each costs the plugin
/// kilobytes to load.
pub fn order(n: usize, by: &dyn Fn(usize, usize) -> Ordering) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| by(a, b));
    order
}

/// Sorts `items` with [`order`].
pub fn sort<T>(items: &mut Vec<T>, by: impl Fn(&T, &T) -> Ordering) {
    if items.is_sorted_by(|a, b| by(a, b).is_le()) {
        return;
    }
    let order = order(items.len(), &|a, b| by(&items[a], &items[b]));
    let mut old: Vec<Option<T>> = items.drain(..).map(Some).collect();
    items.extend(order.into_iter().filter_map(|i| old[i].take()));
}

/// The text of `s..e` (byte offsets).
pub fn slice(s: usize, e: usize) -> String {
    if s >= e {
        return String::new();
    }
    d::buffer_slice(s, e).unwrap_or_default()
}
