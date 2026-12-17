//! The key machine and what every command uses: the state, the cursors,
//! edits and registers.
//!
//! A command starts from the keymap (`nvim-key <keys>`) and reads the keys
//! it still needs with `nvim-next`. Every command acts at every cursor.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};

use flash_wasm_sdk as d;
use flash_wasm_sdk::{Edits, SelRange, Selections};

use crate::ex;
use crate::insert::{Insert, Typed};
use crate::motion::{Find, Go};
use crate::pattern::{self, Re};
use crate::text::{self, *};
use crate::visual::{LastVisual, OVERLAY, Visual};
use crate::{normal, ops, visual};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Shape {
    #[default]
    Chars,
    Lines,
    Block,
}

/// A register's contents, a piece per cursor.
#[derive(Clone, Debug, Default)]
pub struct Reg {
    pub pieces: Vec<String>,
    pub shape: Shape,
}

/// A command being typed, or one to repeat.
#[derive(Clone, Debug, Default)]
pub struct Pend {
    pub reg: Option<char>,
    pub n1: Option<usize>,
    pub n2: Option<usize>,
    pub op: Option<String>,
    /// `v`, `V` or `b` (`C-v`) between an operator and its motion.
    pub force: Option<char>,
    pub keys: Vec<String>,
    /// The pattern typed for `/` or `?`.
    pub input: Option<String>,
}

impl Pend {
    pub fn joined(&self) -> String {
        self.keys.join(" ")
    }

    pub fn count(&self) -> Option<usize> {
        match (self.n1, self.n2) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(1).saturating_mul(b.unwrap_or(1))),
        }
    }

    pub fn n(&self) -> usize {
        self.count().unwrap_or(1)
    }

    /// The character the last key types.
    pub fn arg(&self) -> Option<char> {
        key_char(self.keys.last()?)
    }

    /// This command as the operator `op` with the motion `keys`.
    pub fn as_op(&self, op: &str, keys: &str) -> Pend {
        Pend {
            op: Some(op.to_owned()),
            keys: keys.split(' ').map(str::to_owned).collect(),
            ..self.clone()
        }
    }
}

/// The character a key types.
pub fn key_char(k: &str) -> Option<char> {
    match k {
        "space" => Some(' '),
        "tab" => Some('\t'),
        "ret" => Some('\n'),
        _ => {
            let mut c = k.chars();
            c.next().filter(|_| c.next().is_none())
        }
    }
}

/// How much a visual command covered, to repeat it.
#[derive(Clone, Copy, Debug)]
pub struct Extent {
    pub kind: Shape,
    pub lines: usize,
    pub cols: usize,
    pub dollar: bool,
}

/// The last change, for `.`.
#[derive(Clone, Debug)]
pub struct Dot {
    pub pend: Pend,
    pub extent: Option<Extent>,
    /// What selected it.
    pub path: Option<Vec<Pend>>,
    pub typed: Option<Typed>,
}

/// What the editor was asked for, and the command that goes on with it.
#[derive(Debug)]
pub enum Wait {
    /// A syntax object.
    Object(Pend),
    /// A labeled jump's target, from this byte.
    Jump(Pend, usize),
}

pub struct St {
    pub pend: Pend,
    pub dot: Option<Dot>,
    /// Set while `.` runs: what its insert types.
    pub again: Option<Option<Typed>>,
    pub find: Option<Find>,
    pub core_find: Option<(char, bool, bool)>,
    /// The last search went back.
    pub back: bool,
    pub pat: String,
    pub ic: bool,
    pub scs: bool,
    /// Yanks and deletes also go to the system clipboard.
    pub clip: bool,
    shapes: HashMap<char, Reg>,
    numbered: VecDeque<Reg>,
    pub vis: Option<Visual>,
    /// What was selected last in each buffer.
    pub last_vis: HashMap<u64, LastVisual>,
    pub ins: Option<Insert>,
    /// Multicursors: whether motions move them, whether one is where the
    /// primary is, and where the last ones were.
    pub follow: bool,
    pub here: bool,
    pub placed: Vec<usize>,
    pub recording: Option<char>,
    pub last_macro: Option<char>,
    pub wait: Option<Wait>,
    /// The command waiting for a pattern to be typed.
    pub asked: Option<Pend>,
    pub confirm: Option<ex::Confirm>,
    pub last_sub: Option<ex::Sub>,
    pub last_ex: String,
    pub each: ex::Each,
    /// The buffers used, the latest last.
    pub docs: Vec<u64>,
    /// Each buffer's indentation, once its text showed one.
    units: HashMap<u64, String>,
    /// The commands that selected what is selected, from the one that
    /// started visual mode; `None` if `.` cannot run them again.
    pub path: Option<Vec<Pend>>,
    /// A visual motion went nowhere.
    pub missed: bool,
}

impl Default for St {
    fn default() -> Self {
        St {
            pend: Pend::default(),
            dot: None,
            again: None,
            find: None,
            core_find: None,
            back: false,
            pat: String::new(),
            ic: true,
            scs: true,
            clip: true,
            shapes: HashMap::new(),
            numbered: VecDeque::new(),
            vis: None,
            last_vis: HashMap::new(),
            ins: None,
            follow: true,
            here: false,
            placed: Vec::new(),
            recording: None,
            last_macro: None,
            wait: None,
            asked: None,
            confirm: None,
            last_sub: None,
            last_ex: String::new(),
            each: ex::Each::default(),
            docs: Vec::new(),
            units: HashMap::new(),
            path: None,
            missed: false,
        }
    }
}

thread_local! {
    static ST: Cell<&'static RefCell<St>> = Cell::new(text::leak());
}

/// Runs `f` on the state, the text read before forgotten. A command cut
/// off at its budget left the state in use: the next starts with a new one.
pub fn with<R>(f: impl FnOnce(&mut St) -> R) -> R {
    text::reset();
    if ST.get().try_borrow_mut().is_err() {
        ST.set(text::leak());
        d::overlay_clear(crate::visual::OVERLAY);
    }
    f(&mut ST.get().borrow_mut())
}

pub fn say(text: &str) {
    d::set_message(text);
}

/// A command could not do its part: a macro running ends here.
pub fn fail() {
    d::stop_replay();
}

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

/// A command from the keymap: its first keys.
pub fn key(st: &mut St, keys: &str) {
    start(st, keys, None);
}

/// `keys` with the register `reg`, unless another was selected.
pub fn key_with(st: &mut St, keys: &str, reg: char) {
    start(st, keys, Some(reg));
}

fn start(st: &mut St, keys: &str, reg: Option<char>) {
    st.wait = None;
    st.confirm = None;
    st.sync();
    st.pend = Pend {
        n1: d::command_count(),
        reg: d::command_register().or(reg),
        ..Pend::default()
    };
    let mut more = false;
    for k in keys.split(' ').filter(|k| !k.is_empty()) {
        more = step(st, k);
    }
    if more {
        d::read_key("nvim-next");
    }
}

/// `ggVG`
pub fn select_all(st: &mut St) {
    remember();
    let pair = (p(0, 0), p(last(), 0));
    visual::show(st, Shape::Lines, &[pair], &[], 0, false);
}

/// `C-^`: the buffer used before this one.
pub fn last_buffer(st: &mut St) {
    let here = doc_id();
    if let Some(old) = st.docs.iter().rev().copied().find(|&d| Some(d) != here) {
        if d::switch_buffer(old) {
            return;
        }
        st.docs.retain(|&d| d != old);
    }
    say("E23: No alternate file");
}

/// A typed search pattern as a regular expression, without the editor.
pub fn search_syntax(typed: &str) -> Option<String> {
    // A search the plugin itself started finds the state in use.
    let (ic, scs) = ST
        .get()
        .try_borrow()
        .map_or((true, true), |st| (st.ic, st.scs));
    pattern::translate(typed, ic, scs).ok().map(|re| re.re)
}

/// The next key of the command being typed.
pub fn next_key(st: &mut St, key: &str) {
    let more = if st.confirm.is_some() {
        ex::confirm_key(st, key)
    } else {
        step(st, key)
    };
    if more {
        d::read_key("nvim-next");
    }
}

enum Parse {
    More,
    Op(&'static str),
    Done,
}

/// Operators by their keys; `z q` places cursors.
pub const OPS: &[&str] = &[
    "d", "c", "y", ">", "<", "=", "g u", "g U", "g ~", "g c", "g q", "g w", "g ?", "z q",
];

/// Takes one key; whether the command needs another.
fn step(st: &mut St, key: &str) -> bool {
    let key = match key {
        "minus" => "-",
        "lt" => "<",
        "gt" => ">",
        k => k,
    };
    let visual = st.vis.is_some();
    let recording = st.recording.is_some();
    let pend = &mut st.pend;
    if matches!(key, "esc" | "C-c" | "C-[") && (pend.op.is_some() || !pend.keys.is_empty()) {
        st.pend = Pend::default();
        return false;
    }
    let surround = matches!(pend.op.as_deref(), Some("ds" | "cs"));
    if pend.op.is_some() && pend.keys.is_empty() && !surround {
        let digit = key.parse::<usize>().ok().filter(|_| key.len() == 1);
        if let Some(n) = digit.filter(|&n| n > 0 || pend.n2.is_some()) {
            let so_far = pend.n2.unwrap_or(0);
            pend.n2 = Some(so_far.saturating_mul(10).saturating_add(n));
            return true;
        }
        let force = match key {
            "v" => Some('v'),
            "V" => Some('V'),
            "C-v" => Some('b'),
            _ => None,
        };
        if force.is_some() {
            pend.force = force;
            return true;
        }
    }
    pend.keys.push(key.to_owned());
    match parse(pend.op.as_deref(), &pend.keys, visual, recording) {
        Parse::More => true,
        Parse::Op(op) => {
            pend.op = Some(op.to_owned());
            pend.keys.clear();
            true
        }
        Parse::Done => {
            let pend = std::mem::take(&mut st.pend);
            exec(st, pend);
            false
        }
    }
}

/// How many keys the motion or object at the start of `keys` has; `None`
/// if more are needed to tell.
fn motion_keys(keys: &[String], objects: bool) -> Option<usize> {
    let n = match keys.first()?.as_str() {
        "g" if matches!(keys.get(1).map(String::as_str), Some("'" | "`")) => 3,
        "f" | "F" | "t" | "T" | "'" | "`" | "[" | "]" | "g" | "z" => 2,
        // The next or last object: `in(`, `al"`.
        "i" | "a" if objects && matches!(keys.get(1).map(String::as_str), Some("n" | "l")) => 3,
        "i" | "a" if objects => 2,
        _ => 1,
    };
    (keys.len() >= n).then_some(n)
}

/// Whether `keys` is the operator `op` typed again (`dd`, `gUU`, `gUgU`).
pub fn doubled(op: &str, keys: &[String]) -> bool {
    let joined = keys.join(" ");
    joined == op || op.rsplit(' ').next() == Some(joined.as_str()) || (op == "ys" && joined == "s")
}

fn parse(op: Option<&str>, keys: &[String], visual: bool, recording: bool) -> Parse {
    let joined = keys.join(" ");
    let want = |n: usize| {
        if keys.len() < n {
            Parse::More
        } else {
            Parse::Done
        }
    };
    if let Some(op) = op {
        return match (op, joined.as_str()) {
            ("ds", _) => Parse::Done,
            ("cs", _) => want(2),
            ("d", "s") => Parse::Op("ds"),
            ("c", "s") => Parse::Op("cs"),
            ("y", "s") => Parse::Op("ys"),
            // The motion, then what to put around it.
            ("ys", _) if doubled(op, &keys[..1]) => want(2),
            ("ys", _) => motion_keys(keys, true).map_or(Parse::More, |n| want(n + 1)),
            _ if op != "z q" && doubled(op, keys) => Parse::Done,
            _ => motion_keys(keys, true).map_or(Parse::More, |_| Parse::Done),
        };
    }
    if (!visual || joined == "z q")
        && let Some(op) = OPS.iter().find(|&&o| o == joined)
    {
        return Parse::Op(op);
    }
    match keys[0].as_str() {
        "q" if !visual && recording => Parse::Done,
        "m" | "r" | "@" | "q" | "Z" | "C-w" => want(2),
        "S" if visual => want(2),
        _ => motion_keys(keys, visual).map_or(Parse::More, |_| Parse::Done),
    }
}

/// Runs a whole command.
pub fn exec(st: &mut St, pend: Pend) {
    match pend.op.clone() {
        Some(op) => ops::operator(st, &op, pend),
        None if st.vis.is_some() => visual::command(st, pend),
        None => normal::command(st, pend),
    }
}

// ---------------------------------------------------------------------------
// Cursors
// ---------------------------------------------------------------------------

/// The cursors in text order, with the display columns they keep.
#[derive(Clone, Debug)]
pub struct Curs {
    pub at: Vec<P>,
    pub goals: Vec<Option<usize>>,
    pub primary: usize,
}

impl Curs {
    pub fn one(at: P) -> Curs {
        Curs {
            at: vec![at],
            goals: vec![None],
            primary: 0,
        }
    }

    pub fn offs(&self) -> Vec<usize> {
        self.at.iter().map(|&a| off(a)).collect()
    }
}

pub fn selections() -> Selections {
    d::selections()
        .filter(|s| !s.ranges.is_empty())
        .unwrap_or(Selections {
            ranges: vec![(0, 0, None)],
            primary: 0,
        })
}

pub fn cursors() -> Curs {
    let sel = selections();
    Curs {
        at: sel.ranges.iter().map(|r| at(r.0.min(r.1))).collect(),
        goals: sel.ranges.iter().map(|r| r.2).collect(),
        primary: sel.primary,
    }
}

/// Puts the cursors at `offs`; the primary is `offs[primary]`.
pub fn set_points(offs: &[usize], goals: &[Option<usize>], primary: usize) {
    let mut ranges: Vec<(SelRange, bool)> = offs
        .iter()
        .enumerate()
        .map(|(i, &o)| ((o, o, goals.get(i).copied().flatten()), i == primary))
        .collect();
    sort(&mut ranges, |a, b| a.0.0.cmp(&b.0.0));
    ranges.dedup_by(|b, a| {
        let same = a.0.0 == b.0.0;
        a.1 |= same && b.1;
        same
    });
    d::set_selections(&Selections {
        primary: ranges.iter().position(|r| r.1).unwrap_or(0),
        ranges: ranges.into_iter().map(|r| r.0).collect(),
    });
}

pub fn set_cursors(c: &Curs) {
    set_points(&c.offs(), &c.goals, c.primary);
}

pub fn primary() -> P {
    let c = cursors();
    c.at[c.primary]
}

/// Leaves one cursor, at `to`, on a character.
pub fn put_cursor(to: P) {
    set_points(&[off(clamp(to))], &[None], 0);
}

/// Remembers the place on the jumplist and as `''`.
pub fn remember() {
    d::mark_set("'", true, off(primary()));
    d::run_command("save-selection", "quiet");
}

pub fn go_to_line(l: usize) {
    remember();
    let l = l.min(last());
    put_cursor(p(l, nonblank(l)));
}

/// Where a cursor from `from` belongs if the editor moved it to the empty
/// line after the last line break: on the last line, or where it was.
pub fn past_last(from: P, goal: Option<usize>, to: usize) -> Option<P> {
    let end = last();
    d::line_of(to).filter(|i| i.line > end)?;
    if from.l == end {
        return Some(from);
    }
    Some(clamp(p(
        end,
        col_at(end, goal.unwrap_or_else(|| vcol(from))),
    )))
}

/// `at`, or the place after its character if it is on one.
pub fn next_place(at: P) -> P {
    if at.c < len(at.l) { next(at) } else { at }
}

/// One character left, on the line.
pub fn left(a: P) -> P {
    p(a.l, prev_in(&line(a.l), a.c))
}

/// Where a motion takes a cursor: from a place, with the count typed.
type Move<'a> = &'a mut dyn FnMut(&mut St, P, Option<usize>) -> Option<Go>;

impl St {
    /// Another buffer or pane has the focus.
    pub fn shown(&mut self) {
        if let Some(id) = doc_id() {
            self.docs.retain(|&d| d != id);
            self.docs.push(id);
        }
    }

    /// One level of indentation. The first answer for a buffer stays: what
    /// `>` adds to a short text must not change it.
    pub fn unit(&mut self) -> String {
        let id = doc_id().unwrap_or_default();
        if let Some(unit) = self.units.get(&id) {
            return unit.clone();
        }
        match d::indent_unit() {
            Some(unit) => {
                self.units.insert(id, unit.clone());
                unit
            }
            None => " ".repeat(tab_width()),
        }
    }

    /// Catches up with a mode changed outside the plugin.
    pub fn sync(&mut self) {
        let mode = d::get_mode();
        match (mode.as_str(), self.vis.as_ref().map(|v| v.kind)) {
            ("extend", Some(Shape::Chars))
            | ("visual-line", Some(Shape::Lines))
            | ("visual-block", Some(Shape::Block)) => {}
            ("extend", _) => {
                self.vis = Some(Visual::chars());
                self.path = None;
            }
            (_, Some(_)) => {
                self.vis = None;
                d::overlay_clear(OVERLAY);
            }
            _ => {}
        }
    }

    /// `pat` as a regular expression; says why if it cannot be one.
    pub fn re(&self, pat: &str) -> Option<Re> {
        match pattern::translate(pat, self.ic, self.scs) {
            Ok(re) => Some(re),
            Err(e) => {
                say(&format!("E486: {e}"));
                None
            }
        }
    }

    /// Makes `pat` the search pattern.
    pub fn set_search(&mut self, pat: &str, back: bool) -> Option<Re> {
        let re = self.re(pat)?;
        if !d::set_search(pat, &re.re) {
            say(&format!("E486: bad pattern: {pat}"));
            return None;
        }
        self.pat = pat.to_owned();
        self.back = back;
        Some(re)
    }

    /// The last search pattern, which the editor's own `/` may have set.
    pub fn searched(&mut self) -> Option<Re> {
        if let Some(pat) = d::get_register('/').filter(|p| !p.is_empty()) {
            self.pat = pat;
        }
        if self.pat.is_empty() {
            say("E35: No previous regular expression");
            return None;
        }
        let pat = self.pat.clone();
        self.re(&pat)
    }

    pub fn not_found(&self) {
        fail();
        say(&format!("E486: Pattern not found: {}", self.pat));
    }

    /// Moves the cursors that motions move: all of them, or only the
    /// primary while multicursors stay put. Whether the primary moved.
    pub fn move_cursors(&mut self, f: Move<'_>) -> bool {
        let mut c = cursors();
        let (mut moved, mut jumped) = (false, false);
        let old = c.at[c.primary];
        for i in 0..c.at.len() {
            if i != c.primary && !self.follow {
                continue;
            }
            if let Some(g) = f(self, c.at[i], c.goals[i]) {
                c.at[i] = clamp(g.to);
                c.goals[i] = g.goal;
                moved |= i == c.primary;
                jumped |= g.jump && i == c.primary;
            }
        }
        if jumped {
            remember();
        }
        self.leave_behind(&mut c, old);
        set_cursors(&c);
        moved
    }

    /// With multicursors staying put: keeps the one the primary left at
    /// `old`, and takes the one it arrived at.
    fn leave_behind(&mut self, c: &mut Curs, old: P) {
        let new = c.at[c.primary];
        if self.follow || new == old {
            return;
        }
        let goal = c.goals[c.primary];
        let mut others = c.at.clone();
        others.remove(c.primary);
        if self.here {
            others.push(old);
        }
        let met = others.iter().position(|&o| o == new);
        self.here = met.is_some();
        if let Some(k) = met {
            others.remove(k);
        }
        others.push(new);
        sort(&mut others, P::cmp);
        c.primary = others.iter().position(|&o| o == new).unwrap_or(0);
        c.goals = vec![None; others.len()];
        c.goals[c.primary] = goal;
        c.at = others;
    }

    /// Runs the editor's own motion `name` on the cursors motions move.
    pub fn core_motion(&mut self, name: &str, count: Option<usize>) {
        let mut c = cursors();
        let old = c.at[c.primary];
        if self.follow {
            d::run_command_with(name, "", count, None);
            let moved = selections();
            if moved.ranges.len() == c.at.len() {
                // The editor has a line after the last line break.
                let mut over = false;
                for (i, r) in moved.ranges.iter().enumerate() {
                    if let Some(to) = past_last(c.at[i], c.goals[i], r.0.min(r.1)) {
                        c.at[i] = to;
                        over = true;
                    } else {
                        c.at[i] = at(r.0.min(r.1));
                        c.goals[i] = r.2;
                    }
                }
                if over {
                    set_cursors(&c);
                }
                if c.at[c.primary] == old {
                    fail();
                }
            }
            return;
        }
        set_points(&[off(old)], &[c.goals[c.primary]], 0);
        d::run_command_with(name, "", count, None);
        let moved = selections().ranges[0];
        let to = moved.0.min(moved.1);
        match past_last(old, c.goals[c.primary], to) {
            Some(to) => c.at[c.primary] = to,
            None => {
                c.at[c.primary] = clamp(at(to));
                c.goals[c.primary] = moved.2;
            }
        }
        self.leave_behind(&mut c, old);
        set_cursors(&c);
    }

    /// Remembers a change for `.`.
    pub fn changed(&mut self, pend: Pend, extent: Option<Extent>) {
        if self.again.is_none() {
            self.dot = Some(Dot {
                pend,
                path: self.path.clone().filter(|_| extent.is_some()),
                extent,
                typed: None,
            });
        }
    }

    /// `'.`: where the last change was.
    pub fn touched(&mut self, at: Option<usize>) {
        if let Some(o) = at {
            d::mark_set(".", true, o);
        }
    }
}

// ---------------------------------------------------------------------------
// Edits
// ---------------------------------------------------------------------------

/// Where a cursor is after its edits.
#[derive(Clone, Copy, Debug)]
pub enum Land {
    /// At this byte of the text before.
    Old(usize),
    /// This many bytes into its `n`th edit's new text.
    In(usize, usize),
}

/// One cursor's edits, as `(start, end, text)`, sorted.
#[derive(Clone, Debug)]
pub struct Change {
    pub edits: Vec<(usize, usize, String)>,
    pub land: Land,
}

impl Change {
    /// `s..e` replaced with `text`, the cursor `delta` bytes into it.
    pub fn one(s: usize, e: usize, text: String, delta: usize) -> Change {
        Change {
            edits: vec![(s, e, text)],
            land: Land::In(0, delta),
        }
    }

    /// No edit, the cursor at `at`.
    pub fn stay(at: P) -> Change {
        Change {
            edits: Vec::new(),
            land: Land::Old(off(at)),
        }
    }
}

struct Made {
    s: usize,
    e: usize,
    text: String,
    of: (usize, usize),
}

/// Makes every cursor's edits as one undo step and answers where each
/// cursor is. Where two cursors' edits meet, the first one's is made.
/// `before` is where undo puts the cursors back; `group` joins the insert
/// session.
pub fn commit(
    changes: Vec<Change>,
    primary: usize,
    before: Option<&[usize]>,
    group: bool,
) -> Vec<usize> {
    if let Some(before) = before {
        set_points(before, &[], primary.min(before.len().saturating_sub(1)));
    }
    let lands: Vec<Land> = changes.iter().map(|c| c.land).collect();
    let mut all: Vec<Made> = Vec::new();
    for (i, c) in changes.into_iter().enumerate() {
        for (k, (s, e, text)) in c.edits.into_iter().enumerate() {
            let of = (i, k);
            all.push(Made { s, e, text, of });
        }
    }
    sort(&mut all, |a, b| (a.s, a.e).cmp(&(b.s, b.e)));
    let mut made: Vec<Made> = Vec::new();
    for m in all {
        if made.last().is_none_or(|b| m.s >= b.e) {
            made.push(m);
        }
    }
    // Each edit's start in the new text.
    let mut starts = Vec::with_capacity(made.len());
    let mut shift = 0isize;
    for m in &made {
        starts.push((m.s as isize + shift) as usize);
        shift += m.text.len() as isize - (m.e - m.s) as isize;
    }
    let moved = |o: usize| {
        // The edits that start before `o`.
        let n = made.partition_point(|m| m.s < o);
        match n.checked_sub(1) {
            Some(b) if o < made[b].e => starts[b],
            Some(b) => o - made[b].e + starts[b] + made[b].text.len(),
            None => o,
        }
    };
    let mut places: Vec<((usize, usize), usize)> =
        made.iter().enumerate().map(|(n, m)| (m.of, n)).collect();
    sort(&mut places, |a, b| a.0.cmp(&b.0));
    let mut offs: Vec<usize> = Vec::with_capacity(lands.len());
    for (i, land) in lands.iter().enumerate() {
        offs.push(match *land {
            Land::Old(o) => moved(o),
            Land::In(k, delta) => match places.binary_search_by(|e| e.0.cmp(&(i, k))) {
                Ok(n) => starts[places[n].1] + delta,
                // Another cursor made this edit: with that one.
                Err(_) => offs.last().copied().unwrap_or(0),
            },
        });
    }
    let mut sorted: Vec<(usize, bool)> = offs
        .iter()
        .enumerate()
        .map(|(i, &o)| (o, i == primary))
        .collect();
    sort(&mut sorted, |a, b| a.cmp(b));
    d::buffer_edit(&Edits {
        selections: Some(Selections {
            primary: sorted.iter().position(|s| s.1).unwrap_or(0),
            ranges: sorted.iter().map(|s| (s.0, s.0, None)).collect(),
        }),
        edits: made.into_iter().map(|m| (m.s, m.e, m.text)).collect(),
        group,
    });
    text::reset();
    offs
}

/// Makes a plain change, leaves the cursors on characters and remembers it
/// for `.`.
pub fn finish_edit(st: &mut St, changes: Vec<Change>, c: &Curs, pend: Pend) {
    if changes.iter().all(|c| c.edits.is_empty()) {
        return;
    }
    let offs = commit(changes, c.primary, Some(&c.offs()), false);
    let offs: Vec<usize> = offs.iter().map(|&o| off(clamp(at(o)))).collect();
    set_points(&offs, &[], c.primary);
    st.touched(offs.get(c.primary).copied());
    st.changed(pend, None);
}

// ---------------------------------------------------------------------------
// Registers and marks
// ---------------------------------------------------------------------------

impl St {
    pub fn write_reg(&mut self, name: char, reg: &Reg) {
        if d::set_register_pieces(name, &reg.pieces) {
            self.shapes.insert(name, reg.clone());
        }
    }

    /// Puts text where Vim does: yanked to `"0`, deleted (`deleted`) to
    /// `"1` and on, or to `"-` if it is small (not `big`).
    pub fn store(&mut self, name: Option<char>, reg: Reg, deleted: bool, big: bool) {
        match name {
            Some('_') => return,
            Some(c) if c.is_ascii_uppercase() => {
                let low = c.to_ascii_lowercase();
                let old = self.read_one(low).unwrap_or_default();
                let mut text = old.pieces.join("\n");
                let lines = old.shape == Shape::Lines || reg.shape == Shape::Lines;
                if lines && !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&reg.pieces.concat());
                if lines && !text.ends_with('\n') {
                    text.push('\n');
                }
                let all = Reg {
                    pieces: vec![text],
                    shape: if lines { Shape::Lines } else { old.shape },
                };
                self.write_reg(low, &all);
                self.write_reg('"', &all);
                return;
            }
            Some(c) if c != '"' => {
                self.write_reg(c, &reg);
                if !matches!(c, '+' | '*') {
                    self.write_reg('"', &reg);
                }
                return;
            }
            _ => {}
        }
        if !deleted {
            self.write_reg('0', &reg);
        } else if big {
            self.numbered.push_front(reg.clone());
            self.numbered.truncate(9);
        } else {
            self.write_reg('-', &reg);
        }
        self.write_reg('"', &reg);
        if self.clip && name.is_none() {
            self.write_reg('+', &reg);
        }
    }

    pub fn read(&self, name: Option<char>) -> Option<Reg> {
        let chars = |text: String| {
            Some(Reg {
                pieces: vec![text],
                shape: Shape::Chars,
            })
        };
        match name {
            // The clipboard, unless it cannot be read.
            None if self.clip => match self.read_one('+') {
                Some(r) if r.pieces.iter().any(|p| !p.is_empty()) => Some(r),
                _ => self.read_one('"'),
            },
            None => self.read_one('"'),
            Some(c @ '1'..='9') => self.numbered.get(c as usize - '1' as usize).cloned(),
            Some(':') => chars(self.last_ex.clone()),
            Some('.') => chars(self.dot.as_ref()?.typed.as_ref()?.text.clone()),
            Some(c) => self.read_one(c.to_ascii_lowercase()),
        }
    }

    pub fn read_one(&self, name: char) -> Option<Reg> {
        let pieces = d::register_pieces(name)?;
        // Ours, if nobody wrote it since: then its shape is known.
        if let Some(r) = self.shapes.get(&name)
            && (r.pieces == pieces || r.pieces.join("\n") == pieces.join("\n"))
        {
            return Some(r.clone());
        }
        let lines = !pieces.is_empty() && pieces.iter().all(|p| p.ends_with('\n'));
        Some(Reg {
            pieces,
            shape: if lines { Shape::Lines } else { Shape::Chars },
        })
    }

    /// A mark's place. A mark of another buffer shows that buffer.
    pub fn mark(&mut self, name: char) -> Option<P> {
        let name = if name == '`' { '\'' } else { name };
        let local = !name.is_ascii_uppercase();
        let key = name.to_string();
        let mark = d::marks()
            .into_iter()
            .find(|m| m.name == key && m.local == local);
        let Some(mark) = mark else {
            say("E20: Mark not set");
            return None;
        };
        if !local && doc_id() != Some(mark.doc_id) {
            d::switch_buffer(mark.doc_id);
            text::reset();
        }
        Some(at(mark.offset))
    }
}

/// The byte of the local mark `name`.
pub fn mark_offset(name: &str) -> Option<usize> {
    d::marks()
        .into_iter()
        .find(|m| m.local && m.name == name)
        .map(|m| m.offset)
}

/// `reg`'s text for cursor `i` of `n`.
pub fn piece(reg: &Reg, i: usize, n: usize) -> String {
    if reg.pieces.len() == n {
        return reg.pieces[i].clone();
    }
    match reg.shape {
        Shape::Lines => reg.pieces.concat(),
        _ => reg.pieces.join("\n"),
    }
}

pub fn buffer_info() -> serde_json::Value {
    serde_json::from_str(&d::get_buffer_info()).unwrap_or_default()
}

pub fn doc_id() -> Option<u64> {
    d::buffer_id()
}
