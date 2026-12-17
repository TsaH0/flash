//! Keymaps: layered bindings per mode, compiled into a trie, resolved
//! without allocating.
//!
//! **Notation** (Helix-style): `x`, `C-s`, `A-z`, `S-left`, `C-A-x`; named
//! keys `ret esc tab backspace del left right up down home end pageup
//! pagedown space minus F1`–`F12`; a sequence is space-separated: `g g`.
//! A character key is written as the character it types (`U`, not
//! `S-u`): Shift is never part of a character key.
//!
//! **Layers:** each mode has layers from the default config, plugins, and
//! the user's config; higher layers win, and [`Bind::Unbound`] hides a
//! lower layer's binding. Any change recompiles that mode's trie.
//!
//! **Resolution:** a key that continues the pending sequence descends; a
//! key that does not resets it and is resolved from the root. A node with
//! both an action and children (an ambiguous prefix) runs its action when
//! the next key does not continue it, or when that key comes after the
//! sequence timeout (input time, so replay is exact).

use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use smallvec::SmallVec;

use super::command::CommandId;
use super::mode::ModeId;
use super::owner::Owner;
use super::{DocumentId, KeyCode, KeyEvent, Modifiers, ViewId};
use crate::document::Timestamp;

#[cfg(test)]
mod tests;

/// A key sequence (inline up to four keys).
pub type KeySeq = SmallVec<[KeyEvent; 4]>;

/// What a sequence is bound to in one layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bind {
    /// Run a command, with an optional argument.
    Command {
        id: CommandId,
        arg: Option<Arc<str>>,
    },
    /// Explicitly unbound: hides lower layers' binding of this sequence.
    Unbound,
    /// A sticky prefix (Helix's `sticky=true`, config `{ sticky = true }`):
    /// after one of its keys runs, the prefix stays pending, with no
    /// timeout; `esc` leaves it and any other key is swallowed.
    Sticky,
}

/// A resolved binding: what to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub command: CommandId,
    pub arg: Option<Arc<str>>,
    /// The plugin whose layer bound it: the command runs with that plugin
    /// acting, so a key the user presses lends a plugin's binding no more
    /// rights than the plugin has. `None` (the built-in, default and user
    /// layers) runs as the user.
    pub acting: Option<Owner>,
}

/// Error parsing key notation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyError(pub String);

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KeyError {}

const NAMED: &[(&str, KeyCode)] = &[
    ("ret", KeyCode::Enter),
    ("esc", KeyCode::Esc),
    ("tab", KeyCode::Tab),
    ("backspace", KeyCode::Backspace),
    ("del", KeyCode::Delete),
    ("left", KeyCode::Left),
    ("right", KeyCode::Right),
    ("up", KeyCode::Up),
    ("down", KeyCode::Down),
    ("home", KeyCode::Home),
    ("end", KeyCode::End),
    ("pageup", KeyCode::PageUp),
    ("pagedown", KeyCode::PageDown),
    ("space", KeyCode::Char(' ')),
    ("minus", KeyCode::Char('-')),
];

/// `key` as bindings see it: on a character key Shift is folded into the
/// character (`z` with Shift is `Z`, as most terminals already send it)
/// and dropped.
pub fn normalize(key: KeyEvent) -> KeyEvent {
    match key.code {
        KeyCode::Char(c) => {
            let c = if key.modifiers.shift {
                let mut upper = c.to_uppercase();
                match (upper.next(), upper.next()) {
                    (Some(u), None) => u,
                    _ => c,
                }
            } else {
                c
            };
            KeyEvent {
                code: KeyCode::Char(c),
                modifiers: Modifiers {
                    shift: false,
                    ..key.modifiers
                },
            }
        }
        _ => key,
    }
}

/// Parses one key in the notation above.
pub fn parse_key(text: &str) -> Result<KeyEvent, KeyError> {
    let bad = |why: &str| KeyError(format!("bad key {text:?}: {why}"));
    let mut rest = text;
    let mut modifiers = Modifiers::NONE;
    loop {
        let mut chars = rest.chars();
        match (chars.next(), chars.next()) {
            (Some(m @ ('C' | 'A' | 'S')), Some('-')) if rest.len() > 2 => {
                let flag = match m {
                    'C' => &mut modifiers.ctrl,
                    'A' => &mut modifiers.alt,
                    _ => &mut modifiers.shift,
                };
                if *flag {
                    return Err(bad("modifier repeated"));
                }
                *flag = true;
                rest = &rest[2..];
            }
            _ => break,
        }
    }
    let mut chars = rest.chars();
    let code = match (chars.next(), chars.next()) {
        (None, _) => return Err(bad("empty")),
        (Some(c), None) if !c.is_whitespace() && !c.is_control() => KeyCode::Char(c),
        _ => match NAMED.iter().find(|(name, _)| *name == rest) {
            Some(&(_, code)) => code,
            None => match rest.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
                Some(n @ 1..=12) => KeyCode::F(n),
                _ => return Err(bad("unknown key name")),
            },
        },
    };
    if modifiers.shift && matches!(code, KeyCode::Char(_)) {
        return Err(bad("write the shifted character instead of S-"));
    }
    Ok(KeyEvent { code, modifiers })
}

/// Parses a space-separated key sequence.
pub fn parse_sequence(text: &str) -> Result<KeySeq, KeyError> {
    let keys = text
        .split(' ')
        .filter(|t| !t.is_empty())
        .map(parse_key)
        .collect::<Result<KeySeq, _>>()?;
    if keys.is_empty() {
        return Err(KeyError(format!("bad key sequence {text:?}: empty")));
    }
    Ok(keys)
}

/// Formats `key` in the notation [`parse_key`] reads.
pub fn key_name(key: KeyEvent) -> String {
    let key = normalize(key);
    let mut s = String::new();
    for (on, prefix) in [
        (key.modifiers.ctrl, "C-"),
        (key.modifiers.alt, "A-"),
        (key.modifiers.shift, "S-"),
    ] {
        if on {
            s.push_str(prefix);
        }
    }
    match NAMED.iter().find(|&&(_, code)| code == key.code) {
        Some((name, _)) => s.push_str(name),
        None => match key.code {
            KeyCode::Char(c) => s.push(c),
            KeyCode::F(n) => s.push_str(&format!("F{n}")),
            other => s.push_str(&format!("{other:?}")),
        },
    }
    s
}

/// A total order on keys for the trie's sorted children, one identifier
/// per key: the kind of key is a tag above every value it can carry (a
/// `char` is below 2^21), so characters, special keys and function keys
/// never collide.
fn sort_key(key: KeyEvent) -> u64 {
    const CHAR: u64 = 0;
    const SPECIAL: u64 = 1 << 32;
    const FUNCTION: u64 = 2 << 32;
    let code: u64 = match key.code {
        KeyCode::Char(c) => CHAR | u64::from(u32::from(c)),
        KeyCode::F(n) => FUNCTION | u64::from(n),
        KeyCode::Enter => SPECIAL,
        KeyCode::Tab => SPECIAL | 1,
        KeyCode::Backspace => SPECIAL | 2,
        KeyCode::Delete => SPECIAL | 3,
        KeyCode::Left => SPECIAL | 4,
        KeyCode::Right => SPECIAL | 5,
        KeyCode::Up => SPECIAL | 6,
        KeyCode::Down => SPECIAL | 7,
        KeyCode::Home => SPECIAL | 8,
        KeyCode::End => SPECIAL | 9,
        KeyCode::PageUp => SPECIAL | 10,
        KeyCode::PageDown => SPECIAL | 11,
        KeyCode::Esc => SPECIAL | 12,
    };
    let m = key.modifiers;
    (code << 3) | u64::from(m.shift) | (u64::from(m.ctrl) << 1) | (u64::from(m.alt) << 2)
}

/// The key sort key `k` stands for: [`sort_key`]'s inverse (to list a
/// prefix's continuations).
fn key_of_sort(k: u64) -> Option<KeyEvent> {
    const SPECIALS: [KeyCode; 13] = [
        KeyCode::Enter,
        KeyCode::Tab,
        KeyCode::Backspace,
        KeyCode::Delete,
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::PageUp,
        KeyCode::PageDown,
        KeyCode::Esc,
    ];
    let modifiers = Modifiers {
        shift: k & 1 != 0,
        ctrl: k & 2 != 0,
        alt: k & 4 != 0,
    };
    let code = k >> 3;
    let value = code & 0xffff_ffff;
    let code = match code >> 32 {
        0 => KeyCode::Char(char::from_u32(u32::try_from(value).ok()?)?),
        1 => *SPECIALS.get(usize::try_from(value).ok()?)?,
        2 => KeyCode::F(u8::try_from(value).ok()?),
        _ => return None,
    };
    Some(KeyEvent::new(code, modifiers))
}

#[derive(Debug, Clone, Default)]
struct Node {
    /// Sorted by key.
    children: Vec<(u64, u32)>,
    action: Option<Action>,
    /// A sticky prefix ([`Bind::Sticky`]).
    sticky: bool,
}

/// One mode's compiled bindings.
#[derive(Debug, Clone)]
struct Trie {
    /// Node 0 is the root.
    nodes: Vec<Node>,
}

impl Trie {
    fn build(bindings: &BTreeMap<Vec<u64>, Action>) -> Trie {
        let mut nodes = vec![Node::default()];
        for (keys, action) in bindings {
            let mut at = 0usize;
            for &k in keys {
                at = match nodes[at].children.binary_search_by_key(&k, |&(c, _)| c) {
                    Ok(i) => nodes[at].children[i].1 as usize,
                    Err(i) => {
                        let next = nodes.len();
                        nodes.push(Node::default());
                        nodes[at].children.insert(i, (k, next as u32));
                        next
                    }
                };
            }
            nodes[at].action = Some(action.clone());
        }
        Trie { nodes }
    }

    fn child(&self, node: u32, key: KeyEvent) -> Option<u32> {
        let children = &self.nodes.get(node as usize)?.children;
        let k = sort_key(normalize(key));
        children
            .binary_search_by_key(&k, |&(c, _)| c)
            .ok()
            .map(|i| children[i].1)
    }

    fn node(&self, node: u32) -> &Node {
        &self.nodes[node as usize]
    }
}

#[derive(Debug, Clone)]
struct Layer {
    owner: Owner,
    mode: ModeId,
    binds: Vec<(KeySeq, Bind)>,
}

#[derive(Debug, Clone)]
struct Pending {
    mode: ModeId,
    /// The pane and buffer whose local layers the sequence's trie holds: a
    /// key in another pane does not continue it.
    local: Option<(ViewId, DocumentId)>,
    node: u32,
    /// Time of the last key of the sequence.
    at: Timestamp,
    keys: KeySeq,
    /// A chord nested in a sticky prefix: that prefix's node and how
    /// many of `keys` lead to it. Finishing the chord (or a key that does
    /// not continue it) goes back to the sticky layer (Helix keeps
    /// `Keymap::sticky` across the chord).
    sticky: Option<(u32, usize)>,
}

impl Pending {
    /// The sticky prefix this chord is nested in, pending again.
    fn sticky_ancestor(&self, now: Timestamp) -> Option<Pending> {
        let (node, len) = self.sticky?;
        Some(Pending {
            mode: self.mode,
            local: self.local,
            node,
            at: now,
            keys: self.keys.iter().take(len).copied().collect(),
            sticky: None,
        })
    }
}

/// What one key did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Run this action.
    Run(Action),
    /// The key extended a pending sequence.
    Pending,
    /// No binding (the pending sequence, if any, was dropped).
    Unbound,
    /// `esc` left a sticky prefix: nothing runs.
    Cancelled,
}

/// The result of feeding one key: an ambiguous prefix's action to run
/// first (the key did not continue it, or came too late), then the key's
/// own step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub first: Option<Action>,
    pub step: Step,
}

/// `mode`'s compiled trie in `tries`: none for a mode whose slot another
/// mode now holds.
fn trie_of(tries: &[Option<(u32, Trie)>], mode: ModeId) -> Option<&Trie> {
    match tries.get(mode.0.index as usize)? {
        Some((generation, trie)) if *generation == mode.0.generation => Some(trie),
        _ => None,
    }
}

/// Every layer, the compiled tries, and the pending sequence.
#[derive(Debug, Clone, Default)]
pub struct Keymap {
    layers: Vec<Layer>,
    /// Commands a trusted frontend component can delegate to the user via keys.
    user_key_commands: FxHashMap<Owner, Vec<CommandId>>,
    /// Owners that rank where another did (a reloaded plugin's new owner
    /// takes its predecessor's place).
    ranks: FxHashMap<Owner, u64>,
    /// Owners whose global layers are whole ([`Keymap::set_whole`]).
    whole: FxHashSet<Owner>,
    /// Indexed by mode slot, with the mode's generation; `None` for a mode
    /// without bindings.
    tries: Vec<Option<(u32, Trie)>>,
    /// Layers local to a buffer or a pane.
    local: Vec<LocalLayer>,
    /// Merged tries (global, then the buffer's, then the pane's layers)
    /// by pane, buffer and mode, built on first use and dropped on any
    /// change; `None` for no bindings.
    local_tries: FxHashMap<(ViewId, DocumentId, ModeId), Option<Trie>>,
    /// The pane and buffer of the key being fed, when they have local
    /// layers.
    active: Option<(ViewId, DocumentId)>,
    pending: Option<Pending>,
    /// The keys of a sequence the last feed or expiry abandoned without
    /// running anything (no binding of its own): a terminal pane sends them
    /// to its program.
    dropped: KeySeq,
    /// A mode whose unbound prefixes time out too (the `terminal` mode:
    /// their keys then go to the program), not only ambiguous ones.
    expiring: Option<ModeId>,
    /// Test builds: every sequence that ran a binding, by mode, so a
    /// behaviour test can prove it pressed the keys it claims
    /// (`test_keys::covers`).
    #[cfg(test)]
    resolved: FxHashSet<(ModeId, KeySeq)>,
}

/// What a local layer is local to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocalTarget {
    /// Every pane showing the buffer.
    Doc(DocumentId),
    /// One pane.
    View(ViewId),
}

#[derive(Debug, Clone)]
struct LocalLayer {
    owner: Owner,
    target: LocalTarget,
    mode: ModeId,
    binds: Vec<(KeySeq, Bind)>,
}

/// What a layer's keys hide in the layers under it, besides themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hides {
    Nothing,
    /// Longer sequences that start with one of its keys (a local layer).
    Longer,
    /// Those, and the keys its own sequences start with
    /// ([`Keymap::set_whole`]).
    Both,
}

/// An ordered layer: owner, bindings, what it hides, and user-delegated
/// commands.
type Ordered<'a> = (Owner, &'a [(KeySeq, Bind)], Hides, &'a [CommandId]);

/// Each sequence's binding from the highest layer of `ordered` (lowest
/// first) that binds it; `Unbound` and sticky hide lower ones.
fn merged_bindings(ordered: &[Ordered<'_>]) -> Vec<(KeySeq, Action)> {
    let mut map: BTreeMap<Vec<u64>, (KeySeq, Action)> = BTreeMap::new();
    for &(owner, binds, hides, user_commands) in ordered {
        if hides != Hides::Nothing {
            for (keys, bind) in binds {
                if matches!(bind, Bind::Command { .. }) {
                    let k: Vec<u64> = keys.iter().map(|&k| sort_key(normalize(k))).collect();
                    // Those that start with `k` follow it in order.
                    let longer: Vec<Vec<u64>> = map
                        .range(k.clone()..)
                        .map(|(seq, _)| seq)
                        .take_while(|seq| seq.starts_with(&k))
                        .filter(|seq| seq.len() > k.len())
                        .cloned()
                        .collect();
                    for seq in longer {
                        map.remove(&seq);
                    }
                    if hides == Hides::Both {
                        for n in 1..k.len() {
                            map.remove(&k[..n]);
                        }
                    }
                }
            }
        }
        for (keys, bind) in binds {
            let k: Vec<u64> = keys.iter().map(|&k| sort_key(normalize(k))).collect();
            match bind {
                Bind::Command { id, arg } => {
                    let normal: KeySeq = keys.iter().map(|&k| normalize(k)).collect();
                    map.insert(
                        k,
                        (
                            normal,
                            Action {
                                command: *id,
                                arg: arg.clone(),
                                acting: (super::owner::is_plugin(owner)
                                    && !user_commands.contains(id))
                                .then_some(owner),
                            },
                        ),
                    );
                }
                // A sticky prefix has no action of its own.
                Bind::Unbound | Bind::Sticky => {
                    map.remove(&k);
                }
            }
        }
    }
    map.into_values().collect()
}

/// The sticky prefixes of `ordered` (each sequence's highest layer).
fn merged_sticky(ordered: &[Ordered<'_>]) -> Vec<Vec<u64>> {
    let mut set: std::collections::BTreeSet<Vec<u64>> = std::collections::BTreeSet::new();
    for &(_, binds, hides, _) in ordered {
        if hides != Hides::Nothing {
            // Such a key is no longer a prefix of a lower layer's: not
            // sticky either.
            for (keys, bind) in binds {
                if matches!(bind, Bind::Command { .. }) {
                    let k: Vec<u64> = keys.iter().map(|&k| sort_key(normalize(k))).collect();
                    set.retain(|seq| !seq.starts_with(&k));
                }
            }
        }
        for (keys, bind) in binds {
            let k: Vec<u64> = keys.iter().map(|&k| sort_key(normalize(k))).collect();
            if matches!(bind, Bind::Sticky) {
                set.insert(k);
            } else {
                set.remove(&k);
            }
        }
    }
    set.into_iter().collect()
}

/// A trie of `bindings` with `sticky` prefixes marked; `None` if empty.
fn build_trie(bindings: &[(KeySeq, Action)], sticky: &[Vec<u64>]) -> Option<Trie> {
    if bindings.is_empty() {
        return None;
    }
    let bindings: BTreeMap<Vec<u64>, Action> = bindings
        .iter()
        .map(|(keys, a)| (keys.iter().map(|&k| sort_key(k)).collect(), a.clone()))
        .collect();
    let mut trie = Trie::build(&bindings);
    for prefix in sticky {
        let mut at = Some(0u32);
        for &k in prefix {
            at = at.and_then(|n| {
                let children = &trie.nodes[n as usize].children;
                children
                    .binary_search_by_key(&k, |&(c, _)| c)
                    .ok()
                    .map(|i| children[i].1)
            });
        }
        if let Some(n) = at.filter(|&n| n != 0) {
            trie.nodes[n as usize].sticky = true;
        }
    }
    Some(trie)
}

/// The trie for `mode`: the merged one of `local`'s pane and buffer if
/// they have local layers, else the mode's own.
fn pick<'a>(
    tries: &'a [Option<(u32, Trie)>],
    local_tries: &'a FxHashMap<(ViewId, DocumentId, ModeId), Option<Trie>>,
    local: Option<(ViewId, DocumentId)>,
    mode: ModeId,
) -> Option<&'a Trie> {
    if let Some((v, d)) = local
        && let Some(merged) = local_tries.get(&(v, d, mode))
    {
        return merged.as_ref();
    }
    trie_of(tries, mode)
}

/// Higher wins: the user's config, then plugins (later owners higher),
/// then the default config. An owner's own rank, before successions.
fn rank(owner: Owner) -> u64 {
    match owner {
        Owner::CONFIG => u64::MAX,
        Owner::DEFAULTS => 0,
        Owner(n) => u64::from(n) + 1,
    }
}

impl Keymap {
    /// Where `owner`'s layers rank.
    fn rank_of(&self, owner: Owner) -> u64 {
        self.ranks
            .get(&owner)
            .copied()
            .unwrap_or_else(|| rank(owner))
    }

    /// `owner` ranks where `predecessor` did.
    pub(crate) fn succeed(&mut self, owner: Owner, predecessor: Owner) {
        let r = self.rank_of(predecessor);
        self.ranks.insert(owner, r);
        for mode in self
            .layers
            .iter()
            .filter(|l| l.owner == owner)
            .map(|l| l.mode)
            .collect::<Vec<_>>()
        {
            self.compile(mode);
        }
    }

    /// Replaces `owner`'s layer for `mode` with `binds` and recompiles the
    /// mode.
    pub fn set_layer(&mut self, owner: Owner, mode: ModeId, binds: Vec<(KeySeq, Bind)>) {
        self.layers
            .retain(|l| !(l.owner == owner && l.mode == mode));
        if !binds.is_empty() {
            self.layers.push(Layer { owner, mode, binds });
        }
        self.compile(mode);
    }

    /// Whether `owner`'s global layers are `layers` (one for each mode;
    /// an empty one is none).
    pub(crate) fn binds_exactly(
        &self,
        owner: Owner,
        layers: &[(ModeId, Vec<(KeySeq, Bind)>)],
    ) -> bool {
        let mut wanted = layers.iter().filter(|(_, binds)| !binds.is_empty());
        let held = || self.layers.iter().filter(|l| l.owner == owner);
        held().count() == wanted.clone().count()
            && wanted.all(|(mode, binds)| held().any(|l| l.mode == *mode && l.binds == *binds))
    }

    /// `owner`'s keys never wait on a lower layer's: each hides what that
    /// binds to longer sequences starting with it, and to the keys its own
    /// sequences start with.
    pub(crate) fn set_whole(&mut self, owner: Owner) {
        self.whole.insert(owner);
        let modes: Vec<_> = self
            .layers
            .iter()
            .filter(|l| l.owner == owner)
            .map(|l| l.mode)
            .collect();
        for mode in modes {
            self.compile(mode);
        }
    }

    pub(crate) fn delegate_global_key_commands(&mut self, owner: Owner, commands: Vec<CommandId>) {
        self.user_key_commands.insert(owner, commands);
        let modes: Vec<_> = self
            .layers
            .iter()
            .filter(|l| l.owner == owner)
            .map(|l| l.mode)
            .collect();
        for mode in modes {
            self.compile(mode);
        }
    }

    /// Points every binding of command `old` at `new` (a stack's bottom
    /// that moved up) and recompiles the modes that changed.
    pub(crate) fn rebind_command(&mut self, old: CommandId, new: CommandId) {
        for layer in &mut self.local {
            for (_, bind) in &mut layer.binds {
                if let Bind::Command { id, .. } = bind
                    && *id == old
                {
                    *id = new;
                }
            }
        }
        self.drop_local_tries();
        let mut modes = Vec::new();
        for layer in &mut self.layers {
            let mut changed = false;
            for (_, bind) in &mut layer.binds {
                if let Bind::Command { id, .. } = bind
                    && *id == old
                {
                    *id = new;
                    changed = true;
                }
            }
            if changed && !modes.contains(&layer.mode) {
                modes.push(layer.mode);
            }
        }
        for mode in modes {
            self.compile(mode);
        }
    }

    /// Removes every layer of `owner` and recompiles the modes it bound.
    pub fn remove_owner(&mut self, owner: Owner) {
        let modes: Vec<ModeId> = self
            .layers
            .iter()
            .filter(|l| l.owner == owner)
            .map(|l| l.mode)
            .collect();
        self.layers.retain(|l| l.owner != owner);
        self.ranks.remove(&owner);
        self.whole.remove(&owner);
        self.user_key_commands.remove(&owner);
        let before = self.local.len();
        self.local.retain(|l| l.owner != owner);
        if self.local.len() != before {
            self.drop_local_tries();
        }
        for mode in modes {
            self.compile(mode);
        }
    }

    /// Removes every layer of `mode` (the mode was removed).
    pub fn remove_mode(&mut self, mode: ModeId) {
        self.layers.retain(|l| l.mode != mode);
        if let Some(slot) = self.tries.get_mut(mode.0.index as usize)
            && slot.as_ref().is_some_and(|(g, _)| *g == mode.0.generation)
        {
            *slot = None;
        }
        if self.pending.as_ref().is_some_and(|p| p.mode == mode) {
            self.pending = None;
        }
    }

    /// The effective bindings of `mode` (each sequence's highest layer),
    /// in key order.
    pub fn bindings(&self, mode: ModeId) -> Vec<(KeySeq, Action)> {
        merged_bindings(&self.ordered(mode, None))
    }

    /// The layers that make up `mode`'s trie, lowest first: the global
    /// ones by rank, then (for `local`) the buffer's by rank, then the
    /// pane's by rank.
    fn ordered(&self, mode: ModeId, local: Option<(ViewId, DocumentId)>) -> Vec<Ordered<'_>> {
        let mut layers: Vec<Ordered<'_>> = self
            .layers
            .iter()
            .filter(|l| l.mode == mode)
            .map(|l| {
                let user_commands = self
                    .user_key_commands
                    .get(&l.owner)
                    .map_or(&[][..], Vec::as_slice);
                let hides = if self.whole.contains(&l.owner) {
                    Hides::Both
                } else {
                    Hides::Nothing
                };
                (l.owner, &l.binds[..], hides, user_commands)
            })
            .collect();
        layers.sort_by_key(|&(o, _, _, _)| self.rank_of(o));
        if let Some((v, d)) = local {
            for target in [LocalTarget::Doc(d), LocalTarget::View(v)] {
                let mut level: Vec<Ordered<'_>> = self
                    .local
                    .iter()
                    .filter(|l| l.mode == mode && l.target == target)
                    .map(|l| (l.owner, &l.binds[..], Hides::Longer, &[][..]))
                    .collect();
                level.sort_by_key(|&(o, _, _, _)| self.rank_of(o));
                layers.extend(level);
            }
        }
        layers
    }

    /// Sets `owner`'s layer local to `target` for `mode` (empty: removes
    /// it).
    pub(crate) fn set_local(
        &mut self,
        owner: Owner,
        target: LocalTarget,
        mode: ModeId,
        binds: Vec<(KeySeq, Bind)>,
    ) {
        self.local
            .retain(|l| !(l.owner == owner && l.target == target && l.mode == mode));
        if !binds.is_empty() {
            self.local.push(LocalLayer {
                owner,
                target,
                mode,
                binds,
            });
        }
        self.drop_local_tries();
    }

    /// Every local layer of `target` goes (it closed).
    pub(crate) fn drop_local_target(&mut self, target: LocalTarget) {
        let before = self.local.len();
        self.local.retain(|l| l.target != target);
        if self.local.len() != before {
            self.drop_local_tries();
        }
    }

    /// Local layers held, over every target.
    pub fn local_layer_count(&self) -> usize {
        self.local.len()
    }

    fn has_local(&self, view: ViewId, doc: DocumentId) -> bool {
        self.local
            .iter()
            .any(|l| l.target == LocalTarget::View(view) || l.target == LocalTarget::Doc(doc))
    }

    /// The merged tries go; a sequence pending in one goes too.
    fn drop_local_tries(&mut self) {
        self.local_tries.clear();
        if self.pending.as_ref().is_some_and(|p| p.local.is_some()) {
            self.pending = None;
        }
    }

    /// Builds the merged trie of `local` for `mode` if it is not built.
    fn ensure_local(&mut self, (view, doc): (ViewId, DocumentId), mode: ModeId) {
        if self.local_tries.contains_key(&(view, doc, mode)) {
            return;
        }
        let ordered = self.ordered(mode, Some((view, doc)));
        let trie = build_trie(&merged_bindings(&ordered), &merged_sticky(&ordered));
        self.local_tries.insert((view, doc, mode), trie);
    }

    /// The binding of exactly `keys` in `mode`, if any.
    pub fn lookup(&self, mode: ModeId, keys: &[KeyEvent]) -> Option<&Action> {
        let trie = trie_of(&self.tries, mode)?;
        let mut node = 0;
        for &k in keys {
            node = trie.child(node, k)?;
        }
        trie.node(node).action.as_ref()
    }

    fn compile(&mut self, mode: ModeId) {
        let i = mode.0.index as usize;
        if self.tries.len() <= i {
            self.tries.resize(i + 1, None);
        }
        // A layer set for a removed mode never replaces its slot's newer
        // occupant (generations only grow).
        if self.tries[i]
            .as_ref()
            .is_some_and(|(g, _)| *g > mode.0.generation)
        {
            return;
        }
        let ordered = self.ordered(mode, None);
        let trie = build_trie(&merged_bindings(&ordered), &merged_sticky(&ordered));
        self.tries[i] = trie.map(|t| (mode.0.generation, t));
        // Every merged trie holds the global layers: they go too.
        self.drop_local_tries();
        // The trie changed under a pending sequence: drop it.
        if self.pending.as_ref().is_some_and(|p| p.mode == mode) {
            self.pending = None;
        }
    }

    /// Test builds: the sequences that ran a binding, by mode.
    #[cfg(test)]
    pub(crate) fn resolved(&self) -> &FxHashSet<(ModeId, KeySeq)> {
        &self.resolved
    }

    /// When the pending sequence times out on its own, if it is an
    /// ambiguous prefix (an action and children, outside any sticky
    /// layer): just past its last key's time plus `timeout_ns`, when
    /// [`feed`](Self::feed) would count it expired. `None` for any other
    /// (a prefix with no action has nothing to run).
    pub(crate) fn pending_deadline(&self, timeout_ns: u64) -> Option<Timestamp> {
        let p = self.pending.as_ref()?;
        let trie = pick(&self.tries, &self.local_tries, p.local, p.mode)?;
        let node = trie.node(p.node);
        let unbound_expires = self.expiring == Some(p.mode);
        if node.sticky || p.sticky.is_some() || (node.action.is_none() && !unbound_expires) {
            return None;
        }
        Some(Timestamp::from_nanos(
            p.at.as_nanos().saturating_add(timeout_ns).saturating_add(1),
        ))
    }

    /// The ambiguous prefix pending in `mode` that has timed out by `now`
    /// (it waited for another key): the sequence is dropped and its action
    /// returned, to run as the next key would have run it.
    pub(crate) fn expire(
        &mut self,
        mode: ModeId,
        now: Timestamp,
        timeout_ns: u64,
    ) -> Option<Action> {
        let due = self.pending_deadline(timeout_ns)?;
        let p = self.pending.as_ref()?;
        if p.mode != mode || now < due {
            return None;
        }
        let p = self.pending.take()?;
        let trie = pick(&self.tries, &self.local_tries, self.active, mode)?;
        let action = trie.node(p.node).action.clone();
        #[cfg(test)]
        if action.is_some() {
            self.resolved.insert((mode, p.keys.clone()));
        }
        if action.is_none() {
            self.dropped = p.keys.clone();
        }
        action
    }

    /// Unbound prefixes pending in `mode` time out too.
    pub(crate) fn set_expiring(&mut self, mode: ModeId) {
        self.expiring = Some(mode);
    }

    /// The keys the last feed or expiry abandoned unbound, once.
    pub(crate) fn take_dropped(&mut self) -> KeySeq {
        std::mem::take(&mut self.dropped)
    }

    /// The keys of the pending sequence, if any.
    pub fn pending(&self) -> &[KeyEvent] {
        self.pending.as_ref().map_or(&[], |p| &p.keys)
    }

    /// What may follow the pending sequence, in key order: each key, the
    /// action it runs (if any), and whether it is itself a prefix. Empty
    /// with none pending.
    pub fn continuations(&self) -> Vec<(KeyEvent, Option<Action>, bool)> {
        let Some(p) = self.pending.as_ref() else {
            return Vec::new();
        };
        let Some(trie) = pick(&self.tries, &self.local_tries, p.local, p.mode) else {
            return Vec::new();
        };
        trie.node(p.node)
            .children
            .iter()
            .filter_map(|&(k, n)| {
                let node = trie.node(n);
                Some((
                    key_of_sort(k)?,
                    node.action.clone(),
                    !node.children.is_empty(),
                ))
            })
            .collect()
    }

    /// When the pending sequence's last key came, if one is pending.
    pub(crate) fn pending_since(&self) -> Option<Timestamp> {
        self.pending.as_ref().map(|p| p.at)
    }

    /// The mode the pending sequence is being resolved in, if any.
    pub fn pending_mode(&self) -> Option<ModeId> {
        self.pending.as_ref().map(|p| p.mode)
    }

    /// Drops the pending sequence (a mode change, a prompt).
    pub fn cancel(&mut self) {
        self.pending = None;
    }

    /// Resolves `key` in `mode` at time `now`; a pending sequence older
    /// than `timeout_ns` (since its last key) expires. Allocates nothing
    /// (sequences up to four keys are stored inline).
    pub fn feed(
        &mut self,
        mode: ModeId,
        key: KeyEvent,
        now: Timestamp,
        timeout_ns: u64,
    ) -> Resolved {
        self.feed_in(mode, None, key, now, timeout_ns)
    }

    /// [`feed`](Self::feed) in pane `local.0` of buffer `local.1`: their
    /// local layers, if any, rank above the mode's own. A sequence pending
    /// in another pane does not continue here.
    pub fn feed_in(
        &mut self,
        mode: ModeId,
        local: Option<(ViewId, DocumentId)>,
        key: KeyEvent,
        now: Timestamp,
        timeout_ns: u64,
    ) -> Resolved {
        let local = local.filter(|&(v, d)| self.has_local(v, d));
        if self.pending.as_ref().is_some_and(|p| p.local != local) {
            self.pending = None;
        }
        self.active = local;
        if let Some(local) = local {
            self.ensure_local(local, mode);
        }
        let Some(trie) = pick(&self.tries, &self.local_tries, self.active, mode) else {
            self.pending = None;
            return Resolved {
                first: None,
                step: Step::Unbound,
            };
        };
        let mut first = None;
        if let Some(p) = self.pending.take() {
            if p.mode == mode && trie.node(p.node).sticky {
                return self.feed_sticky(mode, p, key, now);
            }
            let expired = now.as_nanos().saturating_sub(p.at.as_nanos()) > timeout_ns;
            if p.mode == mode
                && !expired
                && let Some(next) = trie.child(p.node, key)
            {
                let sticky = p.sticky;
                let mut keys = p.keys;
                keys.push(normalize(key));
                return self.descend(mode, next, now, keys, sticky);
            }
            // A chord nested in a sticky prefix, not continued: its own
            // action (if any) runs and the key goes to the sticky layer.
            if p.mode == mode
                && let Some(ancestor) = p.sticky_ancestor(now)
            {
                // `esc` drops the chord only (Helix: the sticky layer
                // stays while keys are pending).
                if normalize(key) == KeyEvent::plain(KeyCode::Esc) {
                    self.pending = Some(ancestor);
                    return Resolved {
                        first: None,
                        step: Step::Pending,
                    };
                }
                let action = trie.node(p.node).action.clone();
                #[cfg(test)]
                if action.is_some() {
                    self.resolved.insert((mode, p.keys.clone()));
                }
                let mut r = self.feed_sticky(mode, ancestor, key, now);
                r.first = action;
                return r;
            }
            // Not continued (or too late, or the mode changed): an
            // ambiguous prefix's own action runs, and the key starts over.
            if p.mode == mode {
                first = trie.node(p.node).action.clone();
                if first.is_none() {
                    self.dropped = p.keys.clone();
                }
                #[cfg(test)]
                if first.is_some() {
                    self.resolved.insert((mode, p.keys.clone()));
                }
            }
        }
        let Some(trie) = pick(&self.tries, &self.local_tries, self.active, mode) else {
            return Resolved {
                first,
                step: Step::Unbound,
            };
        };
        match trie.child(0, key) {
            Some(next) => {
                let mut keys = KeySeq::new();
                keys.push(normalize(key));
                let mut r = self.descend(mode, next, now, keys, None);
                r.first = first;
                r
            }
            None => Resolved {
                first,
                step: Step::Unbound,
            },
        }
    }

    /// A key inside the sticky prefix `p`: a key it binds runs and the
    /// prefix stays pending (a key leading deeper descends as usual); `esc`
    /// leaves it; any other key is swallowed.
    fn feed_sticky(&mut self, mode: ModeId, p: Pending, key: KeyEvent, now: Timestamp) -> Resolved {
        let Some(trie) = pick(&self.tries, &self.local_tries, self.active, mode) else {
            return Resolved {
                first: None,
                step: Step::Unbound,
            };
        };
        if let Some(next) = trie.child(p.node, key) {
            let n = trie.node(next);
            if n.children.is_empty() {
                let action = n.action.clone();
                #[cfg(test)]
                {
                    let mut keys = p.keys.clone();
                    keys.push(normalize(key));
                    self.resolved.insert((mode, keys));
                }
                self.pending = Some(Pending { at: now, ..p });
                return Resolved {
                    first: None,
                    step: action.map_or(Step::Pending, Step::Run),
                };
            }
            let sticky = Some((p.node, p.keys.len()));
            let mut keys = p.keys;
            keys.push(normalize(key));
            return self.descend(mode, next, now, keys, sticky);
        }
        if normalize(key) == KeyEvent::plain(KeyCode::Esc) {
            return Resolved {
                first: None,
                step: Step::Cancelled,
            };
        }
        self.pending = Some(p);
        Resolved {
            first: None,
            step: Step::Pending,
        }
    }

    /// Moves to `node` after `keys`: a leaf runs (back in the sticky
    /// layer `sticky` names, if any), an inner node waits.
    fn descend(
        &mut self,
        mode: ModeId,
        node: u32,
        now: Timestamp,
        keys: KeySeq,
        sticky: Option<(u32, usize)>,
    ) -> Resolved {
        let Some(trie) = pick(&self.tries, &self.local_tries, self.active, mode) else {
            return Resolved {
                first: None,
                step: Step::Unbound,
            };
        };
        let n = trie.node(node);
        if n.children.is_empty() {
            let step = n.action.clone().map_or(Step::Unbound, Step::Run);
            #[cfg(test)]
            if matches!(step, Step::Run(_)) {
                self.resolved.insert((mode, keys.clone()));
            }
            let chord = Pending {
                mode,
                local: self.active,
                node,
                at: now,
                keys,
                sticky,
            };
            self.pending = chord.sticky_ancestor(now);
            // Back in the sticky layer, an unbound leaf is swallowed.
            let step = match step {
                Step::Unbound if self.pending.is_some() => Step::Pending,
                step => step,
            };
            Resolved { first: None, step }
        } else {
            self.pending = Some(Pending {
                mode,
                local: self.active,
                node,
                at: now,
                keys,
                sticky,
            });
            Resolved {
                first: None,
                step: Step::Pending,
            }
        }
    }
}
