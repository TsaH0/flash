//! The command registry.
//!
//! Every user-visible action is a named command, so anything the editor can
//! do can be bound to a key, run from the `:` command line, or called by a
//! plugin. A command takes a [`Context`] (view, count, argument), never a
//! key. Registrations have an owner and can be removed; a removed command's
//! slot is reused under a new generation, so a stale ID fails cleanly and
//! never reaches the new occupant.

use rustc_hash::FxHashMap;
use std::fmt;
use std::num::NonZeroUsize;
use std::sync::Arc;

use super::owner::Owner;
use super::slots::{SlotKey, Slots};
use super::{Editor, Effects, ViewId};

#[cfg(test)]
mod tests;

/// Commands no plugin may override: the user's way to manage plugins and to
/// leave a plugin's mode.
pub const RESERVED: &[&str] = &[
    "plugin-load",
    "plugin-unload",
    "plugin-reload",
    "plugin-list",
    "plugin-recover",
    "lua",
    "config-reload",
    "command-line",
    "quit",
    "quit-force",
];

/// A registered command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CommandId(pub(crate) SlotKey);

impl CommandId {
    /// The ID at `index`, generation 0 (tests).
    #[cfg(test)]
    pub(crate) const fn at(index: u32) -> CommandId {
        CommandId(SlotKey::builtin(index))
    }
}

/// What a command runs on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Context<'a> {
    /// The view to act on; the focused view if `None`.
    pub view: Option<ViewId>,
    /// A repeat count (motions, edits), if one was given.
    pub count: Option<NonZeroUsize>,
    /// The argument: from the binding (`"count 3"`), the command line, or
    /// the caller.
    pub arg: Option<&'a str>,
}

impl Context<'_> {
    /// The count, or 1.
    pub fn count(&self) -> usize {
        self.count.map_or(1, NonZeroUsize::get)
    }
}

/// A command's body.
pub type CommandFn = dyn Fn(&mut Editor, &Context<'_>) -> Effects;

/// Error from registering a command.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommandError {
    /// A live command already has this name.
    Duplicate(String),
    /// Names are non-empty and contain no whitespace.
    BadName(String),
    /// No live command has this ID.
    Unknown(CommandId),
    /// The owner was removed.
    Retired(Owner),
    /// No live command has this name, so there is nothing to override.
    NothingToOverride(String),
    /// The user's way to manage or leave plugins: no plugin overrides it.
    Reserved(String),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::Duplicate(n) => write!(f, "command {n:?} already exists"),
            CommandError::BadName(n) => write!(f, "bad command name {n:?}"),
            CommandError::Unknown(id) => write!(f, "no command #{}", id.0.index),
            CommandError::Retired(o) => write!(f, "owner {} was removed", o.get()),
            CommandError::NothingToOverride(n) => write!(f, "no command {n:?} to override"),
            CommandError::Reserved(n) => {
                write!(f, "command {n:?} is reserved: plugins cannot override it")
            }
        }
    }
}

impl std::error::Error for CommandError {}

#[derive(Clone)]
struct Entry {
    name: String,
    owner: Owner,
    doc: String,
    run: Arc<CommandFn>,
    /// The override registered over this one, if any.
    above: Option<CommandId>,
    /// The command this one overrides, if any.
    beneath: Option<CommandId>,
}

/// One command as listed by [`Commands::iter`].
#[derive(Debug, Clone, Copy)]
pub struct CommandInfo<'a> {
    pub id: CommandId,
    pub name: &'a str,
    pub owner: Owner,
    pub doc: &'a str,
}

/// The registry. A name's live commands form a stack of overrides:
/// `by_name` maps to the top, each entry links to the ones above and
/// beneath it, and running any of them runs the top.
#[derive(Clone, Default)]
pub struct Commands {
    entries: Slots<Entry>,
    by_name: FxHashMap<String, CommandId>,
}

impl fmt::Debug for Commands {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Commands")
            .field("live", &self.by_name.len())
            .finish()
    }
}

impl Commands {
    pub(crate) fn register(
        &mut self,
        name: &str,
        owner: Owner,
        doc: &str,
        run: Arc<CommandFn>,
    ) -> Result<CommandId, CommandError> {
        if name.is_empty() || name.chars().any(char::is_whitespace) {
            return Err(CommandError::BadName(name.to_owned()));
        }
        if self.by_name.contains_key(name) {
            return Err(CommandError::Duplicate(name.to_owned()));
        }
        let id = self.insert(name, owner, doc, run, None)?;
        self.by_name.insert(name.to_owned(), id);
        Ok(id)
    }

    /// Puts a command named `name` on top of the live one; `owner` must
    /// not own a command of that name already.
    pub(crate) fn push_override(
        &mut self,
        name: &str,
        owner: Owner,
        doc: &str,
        run: Arc<CommandFn>,
    ) -> Result<CommandId, CommandError> {
        let top = self
            .id(name)
            .ok_or_else(|| CommandError::NothingToOverride(name.to_owned()))?;
        if self.find(top, owner).is_some() {
            return Err(CommandError::Duplicate(name.to_owned()));
        }
        let id = self.insert(name, owner, doc, run, Some(top))?;
        self.entries.get_mut(top.0).expect("live top").above = Some(id);
        self.by_name.insert(name.to_owned(), id);
        Ok(id)
    }

    fn insert(
        &mut self,
        name: &str,
        owner: Owner,
        doc: &str,
        run: Arc<CommandFn>,
        beneath: Option<CommandId>,
    ) -> Result<CommandId, CommandError> {
        let key = self
            .entries
            .insert(Entry {
                name: name.to_owned(),
                owner,
                doc: doc.to_owned(),
                run,
                above: None,
                beneath,
            })
            .ok_or_else(|| CommandError::BadName(name.into()))?;
        Ok(CommandId(key))
    }

    /// `owner`'s entry in the stack from `top` down, if any.
    fn find(&self, top: CommandId, owner: Owner) -> Option<CommandId> {
        let mut at = Some(top);
        while let Some(id) = at {
            let e = self.entries.get(id.0)?;
            if e.owner == owner {
                return Some(id);
            }
            at = e.beneath;
        }
        None
    }

    /// Removes `id`, splicing it out of its name's stack: what it
    /// overrode is back where it was.
    /// Removes command `id`. If it was the bottom of a stack with an
    /// override above it, that override is the stack's bottom now:
    /// returned, so key bindings, which hold the bottom, can follow it.
    pub(crate) fn remove(&mut self, id: CommandId) -> Result<Option<CommandId>, CommandError> {
        let entry = self.entries.remove(id.0).ok_or(CommandError::Unknown(id))?;
        let new_base = entry.beneath.is_none().then_some(entry.above).flatten();
        if let Some(b) = entry.beneath.and_then(|b| self.entries.get_mut(b.0)) {
            b.above = entry.above;
        }
        match entry.above.and_then(|a| self.entries.get_mut(a.0)) {
            Some(a) => a.beneath = entry.beneath,
            None => match entry.beneath {
                Some(b) => {
                    self.by_name.insert(entry.name, b);
                }
                None => {
                    self.by_name.remove(&entry.name);
                }
            },
        }
        Ok(new_base)
    }

    /// Removes every command of `owner`, overridden or not; returns each
    /// stack bottom that moved up, `(old, new)`, in order.
    pub(crate) fn remove_owner(&mut self, owner: Owner) -> Vec<(CommandId, CommandId)> {
        let ids: Vec<CommandId> = self
            .entries
            .iter()
            .filter(|(_, e)| e.owner == owner)
            .map(|(key, _)| CommandId(key))
            .collect();
        ids.into_iter()
            .filter_map(|id| Some((id, self.remove(id).ok().flatten()?)))
            .collect()
    }

    pub fn id(&self, name: &str) -> Option<CommandId> {
        self.by_name.get(name).copied()
    }

    /// The command at the bottom of `name`'s stack of overrides: what a key
    /// binding holds. Running it runs the top, so the binding follows
    /// overrides as they come and go.
    pub fn base(&self, name: &str) -> Option<CommandId> {
        let mut id = self.id(name)?;
        while let Some(beneath) = self.entries.get(id.0).and_then(|e| e.beneath) {
            id = beneath;
        }
        Some(id)
    }

    pub fn info(&self, id: CommandId) -> Option<CommandInfo<'_>> {
        let e = self.entries.get(id.0)?;
        Some(CommandInfo {
            id,
            name: &e.name,
            owner: e.owner,
            doc: &e.doc,
        })
    }

    /// Every live command a name runs (the top of each stack of
    /// overrides), by slot: the built-ins in registration order, then the
    /// rest (a removed command's slot is reused).
    pub fn iter(&self) -> impl Iterator<Item = CommandInfo<'_>> {
        self.entries
            .iter()
            .filter(|(_, e)| e.above.is_none())
            .map(|(key, e)| CommandInfo {
                id: CommandId(key),
                name: &e.name,
                owner: e.owner,
                doc: &e.doc,
            })
    }

    /// Slots in use or free (bounded by the most commands live at once).
    pub(crate) fn capacity(&self) -> usize {
        self.entries.capacity()
    }

    /// The body of `id` (a reference count, no allocation).
    pub(crate) fn body(&self, id: CommandId) -> Option<Arc<CommandFn>> {
        Some(Arc::clone(&self.entries.get(id.0)?.run))
    }

    /// The command that runs for `id`: the top of its stack (one branch
    /// when it is not overridden).
    pub(crate) fn top(&self, id: CommandId) -> CommandId {
        let mut id = id;
        while let Some(above) = self.entries.get(id.0).and_then(|e| e.above) {
            id = above;
        }
        id
    }

    /// What `owner`'s override of `name` overrides.
    pub(crate) fn beneath(&self, owner: Owner, name: &str) -> Option<CommandId> {
        let mine = self.find(self.id(name)?, owner)?;
        self.entries.get(mine.0)?.beneath
    }
}

impl Editor {
    /// The command registry.
    pub fn commands(&self) -> &Commands {
        &self.commands
    }

    /// Registers a command. Names are unique among live commands and
    /// contain no whitespace; a removed owner registers nothing.
    pub fn register_command(
        &mut self,
        name: &str,
        owner: Owner,
        doc: &str,
        run: impl Fn(&mut Editor, &Context<'_>) -> Effects + 'static,
    ) -> Result<CommandId, CommandError> {
        self.owners
            .check(owner)
            .map_err(|_| CommandError::Retired(owner))?;
        self.commands.register(name, owner, doc, Arc::new(run))
    }

    /// Overrides the live command named `name` (another owner's): `run`
    /// runs wherever the name runs (its key bindings, the palette, `:name`)
    /// until `owner` is removed, which restores what was beneath.
    pub fn override_command(
        &mut self,
        name: &str,
        owner: Owner,
        doc: &str,
        run: impl Fn(&mut Editor, &Context<'_>) -> Effects + 'static,
    ) -> Result<CommandId, CommandError> {
        self.owners
            .check(owner)
            .map_err(|_| CommandError::Retired(owner))?;
        if RESERVED.contains(&name) {
            return Err(CommandError::Reserved(name.to_owned()));
        }
        self.commands.push_override(name, owner, doc, Arc::new(run))
    }

    /// Runs the command `owner`'s override of `name` hides, so the
    /// override can wrap it.
    pub fn run_beneath(&mut self, owner: Owner, name: &str, cx: &Context<'_>) -> Effects {
        match self.commands.beneath(owner, name) {
            Some(id) => self.run_exact(id, cx),
            None => {
                let who = self
                    .owner_name(owner)
                    .map_or_else(|| owner.get().to_string(), str::to_owned);
                self.notify(format_args!("owner {who} does not override {name:?}"))
            }
        }
    }

    /// Removes a command. Key bindings to it then do nothing (and say so).
    pub fn remove_command(&mut self, id: CommandId) -> Result<(), CommandError> {
        if let Some(new) = self.commands.remove(id)? {
            self.keymap.rebind_command(id, new);
        }
        Ok(())
    }

    /// Runs command `id`. An unknown ID changes nothing and sets the
    /// message.
    pub fn run(&mut self, id: CommandId, cx: &Context<'_>) -> Effects {
        let id = self.commands.top(id);
        self.run_exact(id, cx)
    }

    /// Runs `id` itself, not what overrides it.
    fn run_exact(&mut self, id: CommandId, cx: &Context<'_>) -> Effects {
        self.delivering(|ed| match ed.commands.body(id) {
            Some(body) => body(ed, cx),
            None => ed.notify(CommandError::Unknown(id)),
        })
    }

    /// Runs the command named `name`.
    pub fn run_named(&mut self, name: &str, cx: &Context<'_>) -> Effects {
        match self.commands.id(name) {
            Some(id) => self.run(id, cx),
            None => self.notify(format_args!("unknown command {name:?}")),
        }
    }

    /// Removes everything `owner` registered: modes (their views return to
    /// normal mode), key layers, commands, options, hooks, markers (its
    /// own, and all in its namespaces, which go too) and languages. An
    /// owner from [`Editor::new_owner`] is retired first, so it registers
    /// nothing again, even from a body of its own still running. The
    /// built-in owner cannot be removed (this does nothing); `DEFAULTS`
    /// and `CONFIG` are emptied, not retired.
    pub fn remove_owner(&mut self, owner: Owner) {
        // The built-ins are what every key layer and option ID refers to.
        if owner == Owner::BUILTIN {
            return;
        }
        self.owners.retire(owner);
        self.remove_modes_of(owner);
        self.keymap.remove_owner(owner);
        // A key bound to a stack whose bottom goes follows the override
        // above it.
        for (old, new) in self.commands.remove_owner(owner) {
            self.keymap.rebind_command(old, new);
        }
        self.options.remove_owner(owner);
        self.hooks.remove_owner(owner);
        self.remove_markers_of(owner);
        self.remove_languages_of(owner);
        self.remove_plugin_work(owner);
        self.close_panels_of(owner);
        self.remove_plugin_io(owner);
        self.close_scratch_of(owner);
        self.set_plugin_theme(owner, std::collections::BTreeMap::new());
        self.set_plugin_base_theme(owner, std::collections::BTreeMap::new());
        self.refresh_options();
    }
}

/// Why [`Editor::bind_keys`] refused a layer (nothing was bound).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindError {
    /// The owner was removed.
    Retired(Owner),
    /// A key sequence did not parse.
    Keys { keys: String, reason: String },
    /// No live command has this name.
    UnknownCommand(String),
    /// Two entries bind one key sequence (two spellings of one key: `F1`
    /// and `F01`): which wins would depend on their order.
    Duplicate(String),
    /// A local layer's buffer or pane is not open.
    NoTarget,
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BindError::Retired(o) => write!(f, "owner {} was removed", o.get()),
            BindError::Keys { keys, reason } => write!(f, "keys {keys:?}: {reason}"),
            BindError::UnknownCommand(n) => write!(f, "unknown command {n:?}"),
            BindError::Duplicate(k) => write!(f, "keys {k:?} are bound twice"),
            BindError::NoTarget => write!(f, "no such buffer or pane"),
        }
    }
}

impl std::error::Error for BindError {}

impl Editor {
    /// Sets `owner`'s key layer for `mode`, replacing the one it had: each
    /// `(keys, command)` binds a key sequence (`"g Q"`) to a live command by
    /// name, with an optional argument after a space (`"count 3"`, as in the
    /// config). Layers rank as in the keymap: the user's config above
    /// plugins above the default config. The layer goes when its owner or
    /// its mode is removed; a removed owner binds nothing (for plugins).
    pub fn bind_keys(
        &mut self,
        owner: Owner,
        mode: super::ModeId,
        binds: &[(&str, &str)],
    ) -> Result<(), BindError> {
        let layer = self.parse_layer(owner, binds)?;
        self.keymap.set_layer(owner, mode, layer);
        Ok(())
    }

    /// Makes `owner`'s key layers whole, as a keymap's are: its keys never
    /// wait on those of the layers under it. `space q` bound by it hides
    /// their `space q b`, and its `space f f` hides their `space f`. Until
    /// the owner is removed.
    pub fn set_whole_keys(&mut self, owner: Owner) -> Result<(), super::OwnerError> {
        self.owners.check(owner)?;
        self.keymap.set_whole(owner);
        Ok(())
    }

    /// Allows a trusted frontend component's global bindings to dispatch
    /// specific commands, built-in ones or its own, as user keypresses. The
    /// bindings still belong to `owner`, and local bindings still act as
    /// their plugin.
    /// Never expose this to guests or apply it to disk overrides.
    pub fn delegate_global_key_commands(
        &mut self,
        owner: Owner,
        commands: &[&str],
    ) -> Result<(), super::OwnerError> {
        self.owners.check(owner)?;
        let ids = commands
            .iter()
            .filter_map(|name| self.commands.base(name))
            .filter(|id| {
                self.commands
                    .info(*id)
                    .is_some_and(|info| info.owner == Owner::BUILTIN || info.owner == owner)
            })
            .collect();
        self.keymap.delegate_global_key_commands(owner, ids);
        Ok(())
    }

    /// Sets `owner`'s key layer for `mode` local to `target`, a buffer or a
    /// pane: parsed as [`bind_keys`](Self::bind_keys); an empty list
    /// removes it. Keyed by (target, mode), so several owners each keep
    /// their own on one target. A pane's layers win over its buffer's,
    /// which win over the global ones. The layer goes when its target
    /// closes or its owner is removed.
    pub fn bind_local(
        &mut self,
        owner: Owner,
        target: super::LocalTarget,
        mode: super::ModeId,
        binds: &[(&str, &str)],
    ) -> Result<(), BindError> {
        let live = match target {
            super::LocalTarget::Doc(d) => self.documents.contains_key(d),
            super::LocalTarget::View(v) => self.views.contains_key(v),
        };
        if !live {
            return Err(BindError::NoTarget);
        }
        let layer = self.parse_layer(owner, binds)?;
        self.keymap.set_local(owner, target, mode, layer);
        Ok(())
    }

    /// `binds` as a layer for `owner`: each `(keys, "command [argument]")`
    /// parsed, the command held by the bottom of its name's stack.
    fn parse_layer(
        &self,
        owner: Owner,
        binds: &[(&str, &str)],
    ) -> Result<Vec<(super::KeySeq, super::Bind)>, BindError> {
        self.owners
            .check(owner)
            .map_err(|_| BindError::Retired(owner))?;
        let layer = binds
            .iter()
            .map(|&(keys, command)| {
                let seq = super::parse_sequence(keys).map_err(|e| BindError::Keys {
                    keys: keys.to_owned(),
                    reason: e.to_string(),
                })?;
                // `"command [argument]"`, as in the config (`"count 3"`).
                let (name, arg) = match command.trim().split_once(char::is_whitespace) {
                    Some((name, arg)) => (name, Some(arg.trim())),
                    None => (command.trim(), None),
                };
                let id = self
                    .commands
                    .base(name)
                    .ok_or_else(|| BindError::UnknownCommand(name.to_owned()))?;
                let arg = arg.filter(|a| !a.is_empty()).map(Arc::from);
                Ok((seq, super::Bind::Command { id, arg }))
            })
            .collect::<Result<Vec<_>, BindError>>()?;
        let mut seen = std::collections::HashSet::new();
        for (seq, _) in &layer {
            let normal: Vec<_> = seq.iter().map(|&k| super::keymap::normalize(k)).collect();
            if !seen.insert(normal) {
                let keys: Vec<String> = seq.iter().map(|&k| super::key_name(k)).collect();
                return Err(BindError::Duplicate(keys.join(" ")));
            }
        }
        Ok(layer)
    }
}
