//! `Slots`: freed slots are reused under a new generation (DECISIONS 123).

use super::*;

#[test]
fn slots_reuse_freed_slots_with_a_new_generation() {
    let mut s: Slots<&str> = Slots::default();
    let a = s.insert("a").unwrap();
    assert_eq!((a.index, a.generation), (0, 0));
    assert_eq!(s.remove(a), Some("a"));
    assert_eq!(s.remove(a), None, "removed once");
    let b = s.insert("b").unwrap();
    assert_eq!((b.index, b.generation), (0, 1));
    assert_eq!(s.get(a), None, "the old key reaches nothing");
    assert_eq!(s.get(b), Some(&"b"));
    assert_eq!((s.len(), s.capacity()), (1, 1));
}

#[test]
fn the_free_list_is_last_in_first_out_and_iteration_is_by_index() {
    let mut s: Slots<u8> = Slots::default();
    let keys: Vec<SlotKey> = (0..4).map(|i| s.insert(i).unwrap()).collect();
    s.remove(keys[1]);
    s.remove(keys[3]);
    let c = s.insert(30).unwrap();
    assert_eq!(c.index, 3, "the last freed slot first");
    let d = s.insert(10).unwrap();
    assert_eq!(d.index, 1);
    let seen: Vec<(u32, u8)> = s.iter().map(|(k, &v)| (k.index, v)).collect();
    assert_eq!(seen, [(0, 0), (1, 10), (2, 2), (3, 30)]);
    *s.get_mut(d).unwrap() = 11;
    assert_eq!(s.get(d), Some(&11));
    assert_eq!(s.get_mut(keys[1]), None);
}

#[test]
fn a_slot_at_the_last_generation_is_retired() {
    let mut s: Slots<u8> = Slots::default();
    let a = s.insert(1).unwrap();
    s.slots[0].generation = u32::MAX;
    let a = SlotKey {
        generation: u32::MAX,
        ..a
    };
    assert_eq!(s.remove(a), Some(1));
    let b = s.insert(2).unwrap();
    assert_eq!(b.index, 1, "slot 0 is retired, not reused");
    assert_eq!(s.get(a), None);
    assert_eq!((s.len(), s.capacity()), (1, 2));
}
