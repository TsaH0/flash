//! Generational slots (Stage 12a, DECISIONS 123): the storage behind every
//! registry whose entries can be removed, so a plugin reloaded a thousand
//! times uses the slots of one load, not a thousand.
//!
//! A key is an index and the generation the slot had when the value went
//! in. Removing a value bumps its slot's generation and frees the slot, so
//! the old key reaches nothing, ever, even after the slot holds something
//! new. A slot whose generation would pass `u32::MAX` is retired instead of
//! freed. Built-ins are inserted first into an empty store and never
//! removed, so they sit at their constant indices at generation 0.

#[cfg(test)]
#[path = "slots_tests.rs"]
mod tests;

/// Where a value lives, and which occupant of that slot it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct SlotKey {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

impl SlotKey {
    /// A built-in's key: `index` at generation 0.
    pub(crate) const fn builtin(index: u32) -> SlotKey {
        SlotKey {
            index,
            generation: 0,
        }
    }
}

#[derive(Debug, Clone)]
struct Slot<T> {
    generation: u32,
    value: Option<T>,
}

/// Values under generational keys. Insert, remove and lookup are O(1);
/// iteration is by index over the slots, O(capacity), and capacity never
/// exceeds the most values live at once (plus retired slots).
#[derive(Debug, Clone)]
pub(crate) struct Slots<T> {
    slots: Vec<Slot<T>>,
    /// Free indices, reused last freed first.
    free: Vec<u32>,
    live: usize,
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        Slots {
            slots: Vec::new(),
            free: Vec::new(),
            live: 0,
        }
    }
}

impl<T> Slots<T> {
    /// Stores `value`; `None` only if `u32::MAX` slots are in use.
    pub(crate) fn insert(&mut self, value: T) -> Option<SlotKey> {
        let index = match self.free.pop() {
            Some(i) => i,
            None => {
                let i = u32::try_from(self.slots.len()).ok()?;
                self.slots.push(Slot {
                    generation: 0,
                    value: None,
                });
                i
            }
        };
        let slot = &mut self.slots[index as usize];
        slot.value = Some(value);
        self.live += 1;
        Some(SlotKey {
            index,
            generation: slot.generation,
        })
    }

    /// Takes the value at `key` out, if it is still that occupant.
    pub(crate) fn remove(&mut self, key: SlotKey) -> Option<T> {
        let slot = self.slots.get_mut(key.index as usize)?;
        if slot.generation != key.generation {
            return None;
        }
        let value = slot.value.take()?;
        self.live -= 1;
        if let Some(next) = slot.generation.checked_add(1) {
            slot.generation = next;
            self.free.push(key.index);
        }
        Some(value)
    }

    pub(crate) fn get(&self, key: SlotKey) -> Option<&T> {
        let slot = self.slots.get(key.index as usize)?;
        (slot.generation == key.generation)
            .then_some(slot.value.as_ref())
            .flatten()
    }

    pub(crate) fn get_mut(&mut self, key: SlotKey) -> Option<&mut T> {
        let slot = self.slots.get_mut(key.index as usize)?;
        (slot.generation == key.generation)
            .then_some(slot.value.as_mut())
            .flatten()
    }

    /// Every live value with its key, by index.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (SlotKey, &T)> {
        self.slots.iter().enumerate().filter_map(|(i, s)| {
            let key = SlotKey {
                index: i as u32,
                generation: s.generation,
            };
            Some((key, s.value.as_ref()?))
        })
    }

    /// Every live value with its key, mutably, by index.
    pub(crate) fn iter_mut_keys(&mut self) -> impl Iterator<Item = (SlotKey, &mut T)> {
        self.slots.iter_mut().enumerate().filter_map(|(i, s)| {
            let key = SlotKey {
                index: i as u32,
                generation: s.generation,
            };
            Some((key, s.value.as_mut()?))
        })
    }

    /// Every live value, mutably, by index.
    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.slots.iter_mut().filter_map(|s| s.value.as_mut())
    }

    /// Live values.
    pub(crate) fn len(&self) -> usize {
        self.live
    }

    /// Slots, live, free and retired.
    pub(crate) fn capacity(&self) -> usize {
        self.slots.len()
    }
}
