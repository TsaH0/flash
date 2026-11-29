//! Keymaps (PLAN Stage 7, 2.11): layered bindings per mode, compiled into
//! a trie, resolved without allocating.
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

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::Arc;

use smallvec::SmallVec;

use super::command::CommandId;
use super::mode::ModeId;
use super::owner::Owner;
use super::{KeyCode, KeyEvent, Modifiers};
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
    /// timeout; `esc` leaves it and any other key is swallowed (Stage
    /// 11b-1, owner).
    Sticky,
}

/// A resolved binding: what to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub command: CommandId,
    pub arg: Option<Arc<str>>,
    /// The plugin whose layer bound it: the command runs with that plugin
    /// acting, so a key the user presses lends a plugin's binding no more
    /// rights than the plugin has (owner review of 12c). `None` (the
    /// built-in, default and user layers) runs as the user.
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
/// mode now holds (DECISIONS 123).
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
    /// Owners that rank where another did (a reloaded plugin's new owner
    /// takes its predecessor's place).
    ranks: HashMap<Owner, u64>,
    /// Indexed by mode slot, with the mode's generation; `None` for a mode
    /// without bindings.
    tries: Vec<Option<(u32, Trie)>>,
    pending: Option<Pending>,
    /// Test builds: every sequence that ran a binding, by mode, so a
    /// behaviour test can prove it pressed the keys it claims
    /// (`test_keys::covers`, Stage 11b-1).
    #[cfg(test)]
    resolved: std::collections::HashSet<(ModeId, KeySeq)>,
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

    /// Points every binding of command `old` at `new` (a stack's bottom
    /// that moved up) and recompiles the modes that changed.
    pub(crate) fn rebind_command(&mut self, old: CommandId, new: CommandId) {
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
        let mut layers: Vec<&Layer> = self.layers.iter().filter(|l| l.mode == mode).collect();
        layers.sort_by_key(|l| self.rank_of(l.owner));
        let mut map: BTreeMap<Vec<u64>, (KeySeq, Action)> = BTreeMap::new();
        for layer in layers {
            for (keys, bind) in &layer.binds {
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
                                    acting: super::owner::is_plugin(layer.owner)
                                        .then_some(layer.owner),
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

    /// The sticky prefixes of `mode` (each sequence's highest layer).
    fn sticky_prefixes(&self, mode: ModeId) -> Vec<Vec<u64>> {
        let mut layers: Vec<&Layer> = self.layers.iter().filter(|l| l.mode == mode).collect();
        layers.sort_by_key(|l| self.rank_of(l.owner));
        let mut set: std::collections::BTreeSet<Vec<u64>> = std::collections::BTreeSet::new();
        for layer in layers {
            for (keys, bind) in &layer.binds {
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
        let bindings: BTreeMap<Vec<u64>, Action> = self
            .bindings(mode)
            .into_iter()
            .map(|(keys, a)| (keys.iter().map(|&k| sort_key(k)).collect(), a))
            .collect();
        self.tries[i] = if bindings.is_empty() {
            None
        } else {
            let mut trie = Trie::build(&bindings);
            for prefix in self.sticky_prefixes(mode) {
                let mut at = Some(0u32);
                for &k in &prefix {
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
            Some((mode.0.generation, trie))
        };
        // The trie changed under a pending sequence: drop it.
        if self.pending.as_ref().is_some_and(|p| p.mode == mode) {
            self.pending = None;
        }
    }

    /// Test builds: the sequences that ran a binding, by mode.
    #[cfg(test)]
    pub(crate) fn resolved(&self) -> &std::collections::HashSet<(ModeId, KeySeq)> {
        &self.resolved
    }

    /// When the pending sequence times out on its own, if it is an
    /// ambiguous prefix (an action and children, outside any sticky
    /// layer): just past its last key's time plus `timeout_ns`, when
    /// [`feed`](Self::feed) would count it expired. `None` for any other
    /// (a prefix with no action has nothing to run).
    pub(crate) fn pending_deadline(&self, timeout_ns: u64) -> Option<Timestamp> {
        let p = self.pending.as_ref()?;
        let trie = trie_of(&self.tries, p.mode)?;
        let node = trie.node(p.node);
        if node.sticky || p.sticky.is_some() || node.action.is_none() {
            return None;
        }
        Some(Timestamp::from_nanos(
            p.at.as_nanos().saturating_add(timeout_ns).saturating_add(1),
        ))
    }

    /// The ambiguous prefix pending in `mode` that has timed out by `now`
    /// (owner audit: it waited for another key): the sequence is dropped
    /// and its action returned, to run as the next key would have run it.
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
        let trie = trie_of(&self.tries, mode)?;
        let action = trie.node(p.node).action.clone();
        #[cfg(test)]
        if action.is_some() {
            self.resolved.insert((mode, p.keys.clone()));
        }
        action
    }

    /// The keys of the pending sequence, if any.
    pub fn pending(&self) -> &[KeyEvent] {
        self.pending.as_ref().map_or(&[], |p| &p.keys)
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
        let Some(trie) = trie_of(&self.tries, mode) else {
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
                #[cfg(test)]
                if first.is_some() {
                    self.resolved.insert((mode, p.keys.clone()));
                }
            }
        }
        let Some(trie) = trie_of(&self.tries, mode) else {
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
    /// prefix stays pending (a key leading deeper descends as usual);
    /// `esc` leaves it; any other key is swallowed (owner, design §8).
    fn feed_sticky(&mut self, mode: ModeId, p: Pending, key: KeyEvent, now: Timestamp) -> Resolved {
        let Some(trie) = trie_of(&self.tries, mode) else {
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
        let Some(trie) = trie_of(&self.tries, mode) else {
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
