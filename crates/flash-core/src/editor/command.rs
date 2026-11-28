//! The command registry (PLAN Stage 7).
//!
//! Every user-visible action is a named command, so anything the editor
//! can do can be bound to a key, run from the `:` command line, or called
//! by a plugin. A command takes a [`Context`] (view, count, argument),
//! never a key. Registrations have an owner and can be removed; a removed
//! command's slot is reused under a new generation, so a stale ID fails
//! cleanly and never reaches the new occupant (DECISIONS 123).

use std::collections::HashMap;
use std::fmt;
use std::num::NonZeroUsize;
use std::sync::Arc;

use super::owner::Owner;
use super::slots::{SlotKey, Slots};
use super::{Editor, Effects, ViewId};

#[cfg(test)]
mod tests;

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
    /// The owner was removed (DECISIONS 122).
    Retired(Owner),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::Duplicate(n) => write!(f, "command {n:?} already exists"),
            CommandError::BadName(n) => write!(f, "bad command name {n:?}"),
            CommandError::Unknown(id) => write!(f, "no command #{}", id.0.index),
            CommandError::Retired(o) => write!(f, "owner {} was removed", o.get()),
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
}

/// One command as listed by [`Commands::iter`].
#[derive(Debug, Clone, Copy)]
pub struct CommandInfo<'a> {
    pub id: CommandId,
    pub name: &'a str,
    pub owner: Owner,
    pub doc: &'a str,
}

/// The registry.
#[derive(Clone, Default)]
pub struct Commands {
    entries: Slots<Entry>,
    by_name: HashMap<String, CommandId>,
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
        let id = CommandId(
            self.entries
                .insert(Entry {
                    name: name.to_owned(),
                    owner,
                    doc: doc.to_owned(),
                    run,
                })
                .ok_or_else(|| CommandError::BadName(name.into()))?,
        );
        self.by_name.insert(name.to_owned(), id);
        Ok(id)
    }

    pub(crate) fn remove(&mut self, id: CommandId) -> Result<(), CommandError> {
        let entry = self.entries.remove(id.0).ok_or(CommandError::Unknown(id))?;
        self.by_name.remove(&entry.name);
        Ok(())
    }

    /// Removes every command of `owner`; returns their IDs.
    pub(crate) fn remove_owner(&mut self, owner: Owner) -> Vec<CommandId> {
        let ids: Vec<CommandId> = self
            .iter()
            .filter(|c| c.owner == owner)
            .map(|c| c.id)
            .collect();
        for &id in &ids {
            let _ = self.remove(id);
        }
        ids
    }

    pub fn id(&self, name: &str) -> Option<CommandId> {
        self.by_name.get(name).copied()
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

    /// Every live command, by slot: the built-ins in registration order,
    /// then the rest (a removed command's slot is reused).
    pub fn iter(&self) -> impl Iterator<Item = CommandInfo<'_>> {
        self.entries.iter().map(|(key, e)| CommandInfo {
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

    /// Removes a command. Key bindings to it then do nothing (and say so).
    pub fn remove_command(&mut self, id: CommandId) -> Result<(), CommandError> {
        self.commands.remove(id)
    }

    /// Runs command `id`. An unknown ID changes nothing and sets the
    /// message.
    pub fn run(&mut self, id: CommandId, cx: &Context<'_>) -> Effects {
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
        self.commands.remove_owner(owner);
        self.options.remove_owner(owner);
        self.hooks.remove_owner(owner);
        self.remove_markers_of(owner);
        self.remove_languages_of(owner);
        self.remove_plugin_work(owner);
        self.refresh_options();
    }
}

/// Why [`Editor::bind_keys`] refused a layer (nothing was bound).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindError {
    /// The owner was removed (DECISIONS 122).
    Retired(Owner),
    /// A key sequence did not parse.
    Keys { keys: String, reason: String },
    /// No live command has this name.
    UnknownCommand(String),
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BindError::Retired(o) => write!(f, "owner {} was removed", o.get()),
            BindError::Keys { keys, reason } => write!(f, "keys {keys:?}: {reason}"),
            BindError::UnknownCommand(n) => write!(f, "unknown command {n:?}"),
        }
    }
}

impl std::error::Error for BindError {}

impl Editor {
    /// Sets `owner`'s key layer for `mode`, replacing the one it had: each
    /// `(keys, command)` binds a key sequence (`"g Q"`) to a live command
    /// by name. Layers rank as in the keymap: the user's config above
    /// plugins above the default config. The layer goes when its owner or
    /// its mode is removed; a removed owner binds nothing (Stage 12b, for
    /// plugins).
    pub fn bind_keys(
        &mut self,
        owner: Owner,
        mode: super::ModeId,
        binds: &[(&str, &str)],
    ) -> Result<(), BindError> {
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
                let id = self
                    .commands
                    .id(command)
                    .ok_or_else(|| BindError::UnknownCommand(command.to_owned()))?;
                Ok((seq, super::Bind::Command { id, arg: None }))
            })
            .collect::<Result<Vec<_>, BindError>>()?;
        self.keymap.set_layer(owner, mode, layer);
        Ok(())
    }
}
