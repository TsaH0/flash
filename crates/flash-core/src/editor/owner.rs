//! Who registered something: every command, hook, mode, option, key
//! layer, namespace and language has an owner, and removing an owner
//! removes all of them (PLAN Stage 7: owned, removable registrations).
//!
//! Owners other than the three constants are allocated by
//! [`Editor::new_owner`] and never reused (Stage 12a, DECISIONS 122): once
//! [`Editor::remove_owner`] retires one, anything registered under it is
//! refused, so a plugin's closure still running after its own removal
//! cannot leave a registration behind.

use std::fmt;

use super::Editor;

/// An owner of registrations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Owner(pub(crate) u32);

impl Owner {
    /// The editor's built-in commands, modes, and options.
    pub const BUILTIN: Owner = Owner(0);
    /// The default config (the default keymap and option defaults).
    pub const DEFAULTS: Owner = Owner(1);
    /// The user's config file.
    pub const CONFIG: Owner = Owner(2);

    pub fn get(self) -> u32 {
        self.0
    }
}

/// The first number [`Editor::new_owner`] hands out.
const FIRST: u32 = 3;

/// Why an owner cannot register, or no owner could be allocated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerError {
    /// The owner was removed; it registers nothing again.
    Retired(Owner),
    /// Every owner number has been handed out.
    Exhausted,
}

impl fmt::Display for OwnerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OwnerError::Retired(o) => write!(f, "owner {} was removed", o.0),
            OwnerError::Exhausted => f.write_str("no owners left"),
        }
    }
}

impl std::error::Error for OwnerError {}

/// The allocated owners: names while live, `None` once retired. One entry
/// per owner ever allocated, O(1) to check.
#[derive(Debug, Clone, Default)]
pub(crate) struct Owners {
    names: Vec<Option<Box<str>>>,
}

impl Owners {
    fn slot(&self, owner: Owner) -> Option<&Option<Box<str>>> {
        self.names.get(owner.0.checked_sub(FIRST)? as usize)
    }

    /// `Err(Retired)` for an allocated owner that was removed. The three
    /// constants are never retired; numbers not allocated (made inside the
    /// crate, by tests) are not tracked.
    pub(crate) fn check(&self, owner: Owner) -> Result<(), OwnerError> {
        match self.slot(owner) {
            Some(None) => Err(OwnerError::Retired(owner)),
            _ => Ok(()),
        }
    }

    /// The allocated owners still live, oldest first.
    pub(crate) fn live(&self) -> impl Iterator<Item = Owner> + '_ {
        self.names
            .iter()
            .enumerate()
            .filter(|(_, n)| n.is_some())
            .map(|(i, _)| Owner(i as u32 + FIRST))
    }

    pub(crate) fn retire(&mut self, owner: Owner) {
        if let Some(i) = owner.0.checked_sub(FIRST)
            && let Some(name) = self.names.get_mut(i as usize)
        {
            *name = None;
        }
    }
}

impl Editor {
    /// Allocates an owner for a plugin (or anything else that registers
    /// and is later removed as a whole). Numbers are never reused.
    pub fn new_owner(&mut self, name: &str) -> Result<Owner, OwnerError> {
        let n = u32::try_from(self.owners.names.len())
            .ok()
            .and_then(|n| n.checked_add(FIRST))
            .ok_or(OwnerError::Exhausted)?;
        self.owners.names.push(Some(name.into()));
        Ok(Owner(n))
    }

    /// [`new_owner`](Self::new_owner) for the next version of
    /// `predecessor` (a plugin's reload): its key layers rank where the
    /// predecessor's did, not as the newest (owner review of 12c).
    pub fn new_owner_succeeding(
        &mut self,
        name: &str,
        predecessor: Owner,
    ) -> Result<Owner, OwnerError> {
        let owner = self.new_owner(name)?;
        self.keymap.succeed(owner, predecessor);
        Ok(owner)
    }

    /// Whether `owner` may still register (it was not removed).
    pub(crate) fn owner_live(&self, owner: Owner) -> bool {
        self.owners.check(owner).is_ok()
    }

    /// The name `owner` was allocated with (the constants' are `builtin`,
    /// `defaults` and `config`); `None` once it is removed.
    pub fn owner_name(&self, owner: Owner) -> Option<&str> {
        match owner {
            Owner::BUILTIN => Some("builtin"),
            Owner::DEFAULTS => Some("defaults"),
            Owner::CONFIG => Some("config"),
            _ => self.owners.slot(owner)?.as_deref(),
        }
    }
}

/// How many slots each registry holds, live or free (DECISIONS 123): a
/// plugin host checks that reloads reuse them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegistrySlots {
    pub commands: usize,
    pub hooks: usize,
    pub modes: usize,
    pub options: usize,
    pub namespaces: usize,
    pub languages: usize,
}

impl Editor {
    /// The registries' slot counts: at most the most entries each held at
    /// once, however many came and went.
    pub fn registry_slots(&self) -> RegistrySlots {
        RegistrySlots {
            commands: self.commands.capacity(),
            hooks: self.hooks.capacity(),
            modes: self.modes.capacity(),
            options: self.options.capacity(),
            namespaces: self.namespaces.capacity(),
            languages: self.languages.capacity(),
        }
    }
}

/// Whether `owner` is a plugin's: allocated by [`Editor::new_owner`], not
/// one of the built-in, default-config or user-config owners.
pub(crate) fn is_plugin(owner: Owner) -> bool {
    ![Owner::BUILTIN, Owner::DEFAULTS, Owner::CONFIG].contains(&owner)
}
