//! Which views are on screen, and where (PLAN Stage 7c: the grid
//! composites views; splits).
//!
//! A binary tree of tiles over the text area (the screen minus its last
//! row, which holds the focused view's status line or the prompt). A
//! *stacked* split (`:split`) puts one view above the other with a
//! separator row between them naming the upper one; a *side-by-side*
//! split (`:vsplit`) puts a separator column between them. Each split
//! halves its area. Views not in the tree exist but are not shown; the
//! focused view is always shown. With one view the layout is the Stage 6
//! one: the whole text area.

use super::ViewId;

/// A rectangle of cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

/// A line between split views: a row naming the view above (`view`), or
/// a column (`vertical`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Separator {
    pub rect: Rect,
    pub vertical: bool,
    /// The view above (a row) or to the left (a column).
    pub view: ViewId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tile {
    View(ViewId),
    Split {
        /// Side by side (a separator column) rather than stacked.
        vertical: bool,
        first: Box<Tile>,
        second: Box<Tile>,
    },
}

/// The tree of shown views.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Tiling {
    root: Option<Tile>,
}

impl Tiling {
    pub(crate) fn contains(&self, view: ViewId) -> bool {
        self.leaves().contains(&view)
    }

    /// The shown views, left to right and top to bottom.
    pub(crate) fn leaves(&self) -> Vec<ViewId> {
        fn walk(t: &Tile, out: &mut Vec<ViewId>) {
            match t {
                Tile::View(v) => out.push(*v),
                Tile::Split { first, second, .. } => {
                    walk(first, out);
                    walk(second, out);
                }
            }
        }
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            walk(root, &mut out);
        }
        out
    }

    /// Shows `view` alone.
    pub(crate) fn set_only(&mut self, view: ViewId) {
        self.root = Some(Tile::View(view));
    }

    /// Shows `new` where `old` is. `false` if `old` is not shown.
    pub(crate) fn replace(&mut self, old: ViewId, new: ViewId) -> bool {
        fn walk(t: &mut Tile, old: ViewId, new: ViewId) -> bool {
            match t {
                Tile::View(v) if *v == old => {
                    *v = new;
                    true
                }
                Tile::View(_) => false,
                Tile::Split { first, second, .. } => {
                    walk(first, old, new) || walk(second, old, new)
                }
            }
        }
        self.root.as_mut().is_some_and(|r| walk(r, old, new))
    }

    /// Splits `at`'s tile: `at` first, `new` second. `false` if `at` is
    /// not shown.
    pub(crate) fn split(&mut self, at: ViewId, new: ViewId, vertical: bool) -> bool {
        self.split_beside(at, new, vertical, false)
    }

    /// [`split`](Self::split), or with `before` `new` first (above or
    /// left of `at`).
    pub(crate) fn split_beside(
        &mut self,
        at: ViewId,
        new: ViewId,
        vertical: bool,
        before: bool,
    ) -> bool {
        fn walk(t: &mut Tile, at: ViewId, new: ViewId, vertical: bool, before: bool) -> bool {
            match t {
                Tile::View(v) if *v == at => {
                    let (first, second) = if before { (new, at) } else { (at, new) };
                    *t = Tile::Split {
                        vertical,
                        first: Box::new(Tile::View(first)),
                        second: Box::new(Tile::View(second)),
                    };
                    true
                }
                Tile::View(_) => false,
                Tile::Split { first, second, .. } => {
                    walk(first, at, new, vertical, before)
                        || walk(second, at, new, vertical, before)
                }
            }
        }
        self.root
            .as_mut()
            .is_some_and(|r| walk(r, at, new, vertical, before))
    }

    /// The shown view before `view` in [`leaves`](Self::leaves) order,
    /// the last one for the first (Helix's `Tree::prev`): where the focus
    /// goes when `view` closes (DECISIONS 174). `None` if `view` is not
    /// shown or is alone.
    pub(crate) fn before(&self, view: ViewId) -> Option<ViewId> {
        let leaves = self.leaves();
        let i = leaves.iter().position(|&v| v == view)?;
        let j = if i == 0 { leaves.len() - 1 } else { i - 1 };
        (j != i).then(|| leaves[j])
    }

    /// Stops showing `view`: its sibling takes the split's place. `false`
    /// if it was not shown.
    pub(crate) fn remove(&mut self, view: ViewId) -> bool {
        fn walk(t: &mut Tile, view: ViewId) -> bool {
            let Tile::Split { first, second, .. } = t else {
                return false;
            };
            let keep = if **first == Tile::View(view) {
                Some((**second).clone())
            } else if **second == Tile::View(view) {
                Some((**first).clone())
            } else {
                None
            };
            match keep {
                Some(keep) => {
                    *t = keep;
                    true
                }
                None => walk(first, view) || walk(second, view),
            }
        }
        match &mut self.root {
            Some(Tile::View(v)) if *v == view => {
                self.root = None;
                true
            }
            Some(root) => walk(root, view),
            None => false,
        }
    }

    /// Shows `a` where `b` is and `b` where `a` is (Helix's
    /// `Tree::swap_split_in_direction`). `false` unless both are shown and
    /// differ.
    pub(crate) fn swap(&mut self, a: ViewId, b: ViewId) -> bool {
        fn walk(t: &mut Tile, a: ViewId, b: ViewId) {
            match t {
                Tile::View(v) if *v == a => *v = b,
                Tile::View(v) if *v == b => *v = a,
                Tile::View(_) => {}
                Tile::Split { first, second, .. } => {
                    walk(first, a, b);
                    walk(second, a, b);
                }
            }
        }
        if a == b || !self.contains(a) || !self.contains(b) {
            return false;
        }
        if let Some(root) = &mut self.root {
            walk(root, a, b);
        }
        true
    }

    /// Turns the rows around `view` into columns or its columns into rows
    /// (Helix's `Tree::transpose`, which flips the layout of the focused
    /// view's container): the split holding `view` changes orientation,
    /// with every split of its orientation that flattens into the same
    /// container (see [`children`]). `false` if `view` is not shown or is
    /// alone.
    pub(crate) fn transpose(&mut self, view: ViewId) -> bool {
        /// Flips `t` and the splits that flatten into it.
        fn flip(t: &mut Tile, vertical: bool) {
            if let Tile::Split {
                vertical: v,
                first,
                second,
            } = t
                && *v == vertical
            {
                *v = !vertical;
                flip(first, vertical);
                flip(second, vertical);
            }
        }
        // The way down (`true` for `second`) to the topmost split of the
        // container that has `view` as a child.
        let mut way = Vec::new();
        let mut top = Vec::new();
        let mut at = self.root.as_ref();
        let mut container = None;
        while let Some(Tile::Split {
            vertical,
            first,
            second,
        }) = at
        {
            if container != Some(*vertical) {
                container = Some(*vertical);
                top.clone_from(&way);
            }
            let into_second = !contains(first, view);
            way.push(into_second);
            at = Some(if into_second { second } else { first });
        }
        if at != Some(&Tile::View(view)) || container.is_none() {
            return false;
        }
        let mut t = self.root.as_mut().expect("a split");
        for into_second in top {
            let Tile::Split { first, second, .. } = t else {
                unreachable!("a split on the way");
            };
            t = if into_second { second } else { first };
        }
        let Tile::Split { vertical, .. } = t else {
            unreachable!("a split");
        };
        let vertical = *vertical;
        flip(t, vertical);
        true
    }

    /// Where each shown view and separator goes in `area`.
    pub(crate) fn layout(
        &self,
        area: Rect,
        views: &mut Vec<(ViewId, Rect)>,
        separators: &mut Vec<Separator>,
    ) {
        views.clear();
        separators.clear();
        if let Some(root) = &self.root {
            place(root, area, views, separators);
        }
    }
}

/// The view of a tile that touches the separator after it: the lowest of
/// a stacked split, the leftmost of a side-by-side one.
/// A direction to move the focus in (`C-w h j k l`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
    Up,
    Down,
}

impl Side {
    /// Whether moving this way crosses side-by-side splits.
    fn across_columns(self) -> bool {
        matches!(self, Side::Left | Side::Right)
    }

    fn forward(self) -> bool {
        matches!(self, Side::Right | Side::Down)
    }
}

/// `t`'s children with nested splits of the same orientation flattened,
/// as Helix's n-ary containers hold them.
fn children(t: &Tile) -> Vec<&Tile> {
    fn walk<'a>(t: &'a Tile, vertical: bool, out: &mut Vec<&'a Tile>) {
        match t {
            Tile::Split {
                vertical: v,
                first,
                second,
            } if *v == vertical => {
                walk(first, vertical, out);
                walk(second, vertical, out);
            }
            other => out.push(other),
        }
    }
    let mut out = Vec::new();
    if let Tile::Split {
        vertical,
        first,
        second,
    } = t
    {
        walk(first, *vertical, &mut out);
        walk(second, *vertical, &mut out);
    }
    out
}

fn contains(t: &Tile, view: ViewId) -> bool {
    match t {
        Tile::View(v) => *v == view,
        Tile::Split { first, second, .. } => contains(first, view) || contains(second, view),
    }
}

impl Tiling {
    /// The view to focus moving `side` from `from` (Helix's
    /// `Tree::find_split_in_direction`): in the nearest enclosing split of
    /// the right orientation, the sibling on that side; if that is a split,
    /// its child closest to `from`'s top-left (by x across columns, by y
    /// down rows), repeatedly. `None` at an edge. `rects` gives every shown
    /// view's area.
    pub(crate) fn find_split_in_direction(
        &self,
        from: ViewId,
        side: Side,
        rects: &[(ViewId, Rect)],
    ) -> Option<ViewId> {
        let origin = rects.iter().find(|(v, _)| *v == from)?.1;
        let corner = |t: &Tile| -> (u16, u16) {
            fn leaves(t: &Tile, out: &mut Vec<ViewId>) {
                match t {
                    Tile::View(v) => out.push(*v),
                    Tile::Split { first, second, .. } => {
                        leaves(first, out);
                        leaves(second, out);
                    }
                }
            }
            let mut views = Vec::new();
            leaves(t, &mut views);
            let mut x = u16::MAX;
            let mut y = u16::MAX;
            for (v, r) in rects {
                if views.contains(v) {
                    x = x.min(r.x);
                    y = y.min(r.y);
                }
            }
            (x, y)
        };
        // The splits from the root down to `from`.
        let mut path: Vec<&Tile> = Vec::new();
        let mut at = self.root.as_ref()?;
        while let Tile::Split { first, second, .. } = at {
            path.push(at);
            at = if contains(first, from) { first } else { second };
        }
        for split in path.iter().rev() {
            let Tile::Split { vertical, .. } = split else {
                continue;
            };
            if *vertical != side.across_columns() {
                continue;
            }
            let kids = children(split);
            let i = kids.iter().position(|k| contains(k, from))?;
            let next = if side.forward() {
                i + 1
            } else {
                i.checked_sub(1).unwrap_or(usize::MAX)
            };
            let Some(mut target) = kids.get(next).copied() else {
                continue;
            };
            // Into a split: the child closest to `from`'s corner.
            while let Tile::Split { vertical, .. } = target {
                let pick = children(target).into_iter().min_by_key(|k| {
                    let (x, y) = corner(k);
                    if *vertical {
                        (i32::from(origin.x) - i32::from(x)).abs()
                    } else {
                        (i32::from(origin.y) - i32::from(y)).abs()
                    }
                })?;
                target = pick;
            }
            if let Tile::View(v) = target {
                return Some(*v);
            }
        }
        None
    }
}

fn first_view(t: &Tile) -> ViewId {
    match t {
        Tile::View(v) => *v,
        Tile::Split {
            first,
            second,
            vertical,
        } => {
            // A stacked split's lower part is what touches the separator
            // below it; a side-by-side one's first part is its left.
            if *vertical {
                first_view(first)
            } else {
                first_view(second)
            }
        }
    }
}

/// `start + by`, at most `start + len` (the area's end), without
/// overflowing at the largest screen.
fn within(start: u16, by: u16, len: u16) -> u16 {
    start.saturating_add(by.min(len))
}

fn place(t: &Tile, area: Rect, views: &mut Vec<(ViewId, Rect)>, seps: &mut Vec<Separator>) {
    match t {
        Tile::View(v) => views.push((*v, area)),
        Tile::Split {
            vertical: true,
            first,
            second,
        } => {
            // Side by side: | between, the left part the larger.
            let avail = area.width.saturating_sub(1);
            let left = avail - avail / 2;
            let right = avail / 2;
            place(
                first,
                Rect {
                    width: left,
                    ..area
                },
                views,
                seps,
            );
            if area.width > 0 {
                seps.push(Separator {
                    rect: Rect {
                        x: within(area.x, left, area.width),
                        width: 1,
                        ..area
                    },
                    vertical: true,
                    view: first_view(first),
                });
            }
            place(
                second,
                Rect {
                    x: within(area.x, left.saturating_add(1), area.width),
                    width: right,
                    ..area
                },
                views,
                seps,
            );
        }
        Tile::Split {
            vertical: false,
            first,
            second,
        } => {
            // Stacked: a row naming the upper view between.
            let avail = area.height.saturating_sub(1);
            let top = avail - avail / 2;
            let bottom = avail / 2;
            place(
                first,
                Rect {
                    height: top,
                    ..area
                },
                views,
                seps,
            );
            if area.height > 0 {
                seps.push(Separator {
                    rect: Rect {
                        y: within(area.y, top, area.height),
                        height: 1,
                        ..area
                    },
                    vertical: false,
                    view: first_view(first),
                });
            }
            place(
                second,
                Rect {
                    y: within(area.y, top.saturating_add(1), area.height),
                    height: bottom,
                    ..area
                },
                views,
                seps,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use slotmap::SlotMap;

    use super::*;

    fn ids(n: usize) -> Vec<ViewId> {
        let mut m: SlotMap<ViewId, ()> = SlotMap::with_key();
        (0..n).map(|_| m.insert(())).collect()
    }

    fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn splits_halve_their_area_with_separators() {
        let v = ids(3);
        let mut t = Tiling::default();
        t.set_only(v[0]);
        let (mut views, mut seps) = (Vec::new(), Vec::new());
        let area = rect(0, 0, 80, 23);
        t.layout(area, &mut views, &mut seps);
        assert_eq!(views, [(v[0], area)]);
        assert!(seps.is_empty());
        assert!(t.split(v[0], v[1], false));
        t.layout(area, &mut views, &mut seps);
        assert_eq!(
            views,
            [(v[0], rect(0, 0, 80, 11)), (v[1], rect(0, 12, 80, 11))]
        );
        assert_eq!(seps[0].rect, rect(0, 11, 80, 1));
        assert_eq!(seps[0].view, v[0]);
        assert!(t.split(v[1], v[2], true));
        t.layout(area, &mut views, &mut seps);
        assert_eq!(
            views,
            [
                (v[0], rect(0, 0, 80, 11)),
                (v[1], rect(0, 12, 40, 11)),
                (v[2], rect(41, 12, 39, 11))
            ]
        );
        assert_eq!(seps[1].rect, rect(40, 12, 1, 11));
        assert!(seps[1].vertical);
        assert_eq!(t.leaves(), [v[0], v[1], v[2]]);
        // Removing collapses the split; the sibling takes its place.
        assert!(t.remove(v[1]));
        t.layout(area, &mut views, &mut seps);
        assert_eq!(
            views,
            [(v[0], rect(0, 0, 80, 11)), (v[2], rect(0, 12, 80, 11))]
        );
        assert!(!t.remove(v[1]));
        assert!(t.replace(v[2], v[1]));
        assert_eq!(t.leaves(), [v[0], v[1]]);
        assert!(t.remove(v[0]) && t.remove(v[1]));
        assert!(t.leaves().is_empty());
    }

    #[test]
    fn tiny_areas_do_not_underflow() {
        let v = ids(2);
        let mut t = Tiling::default();
        t.set_only(v[0]);
        t.split(v[0], v[1], true);
        let (mut views, mut seps) = (Vec::new(), Vec::new());
        for (w, h) in [(0, 0), (1, 1), (2, 0), (0, 3)] {
            t.layout(rect(0, 0, w, h), &mut views, &mut seps);
            for (_, r) in &views {
                assert!(
                    r.x + r.width <= w && r.y + r.height <= h,
                    "{r:?} in {w}x{h}"
                );
            }
        }
    }

    /// Repeated splits at the largest screen, each splitting the newest
    /// (rightmost or lowest) pane until panes are empty, stay inside the
    /// area without overflowing (review finding, Stage 7: `vsplit` 18
    /// times at width 65,535 overflowed `x + left + 1`).
    #[test]
    fn repeated_splits_at_the_largest_area_stay_inside() {
        for vertical in [true, false] {
            for (x, y, w, h) in [
                (0, 0, u16::MAX, u16::MAX),
                (0, 0, u16::MAX, 3),
                (0, 0, 3, u16::MAX),
                (u16::MAX - 2, 0, 2, 2),
                (0, 0, 1, 1),
            ] {
                let area = rect(x, y, w, h);
                let v = ids(40);
                let mut t = Tiling::default();
                t.set_only(v[0]);
                let (mut views, mut seps) = (Vec::new(), Vec::new());
                for i in 1..v.len() {
                    assert!(t.split(v[i - 1], v[i], vertical));
                    t.layout(area, &mut views, &mut seps);
                    let right = u32::from(x) + u32::from(w);
                    let bottom = u32::from(y) + u32::from(h);
                    for r in views
                        .iter()
                        .map(|(_, r)| r)
                        .chain(seps.iter().map(|s| &s.rect))
                    {
                        assert!(
                            r.x >= x
                                && r.y >= y
                                && u32::from(r.x) + u32::from(r.width) <= right
                                && u32::from(r.y) + u32::from(r.height) <= bottom,
                            "{r:?} outside {area:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn swap_exchanges_two_shown_views() {
        let v = ids(4);
        let mut t = Tiling::default();
        t.set_only(v[0]);
        t.split(v[0], v[1], true);
        t.split(v[1], v[2], false);
        assert!(t.swap(v[0], v[2]));
        assert_eq!(t.leaves(), [v[2], v[1], v[0]]);
        assert!(!t.swap(v[0], v[0]));
        assert!(!t.swap(v[0], v[3]));
        assert_eq!(t.leaves(), [v[2], v[1], v[0]]);
    }

    #[test]
    fn transpose_flips_the_container_holding_the_view() {
        let v = ids(4);
        let area = rect(0, 0, 80, 24);
        let (mut views, mut seps) = (Vec::new(), Vec::new());
        let mut t = Tiling::default();
        t.set_only(v[0]);
        assert!(!t.transpose(v[0]), "alone");
        // Columns v0 | v1 | v2 (nested side-by-side splits flatten).
        t.split(v[0], v[1], true);
        t.split(v[1], v[2], true);
        assert!(t.transpose(v[2]));
        t.layout(area, &mut views, &mut seps);
        assert!(views.iter().all(|(_, r)| r.x == 0 && r.width == 80));
        assert!(seps.iter().all(|s| !s.vertical));
        assert!(t.transpose(v[0]));
        t.layout(area, &mut views, &mut seps);
        assert!(views.iter().all(|(_, r)| r.y == 0 && r.height == 24));
        // v0 | (v1 over v3): transposing v3 flips only the inner rows.
        let mut t = Tiling::default();
        t.set_only(v[0]);
        t.split(v[0], v[1], true);
        t.split(v[1], v[3], false);
        assert!(t.transpose(v[3]));
        t.layout(area, &mut views, &mut seps);
        let at = |id| views.iter().find(|(w, _)| *w == id).unwrap().1;
        assert_eq!(at(v[0]).height, 24);
        assert_eq!((at(v[1]).height, at(v[3]).height), (24, 24));
        assert!(at(v[1]).x < at(v[3]).x);
        // Transposing v0 flips the outer columns into rows.
        assert!(t.transpose(v[0]));
        t.layout(area, &mut views, &mut seps);
        let at = |id| views.iter().find(|(w, _)| *w == id).unwrap().1;
        assert_eq!(at(v[0]).width, 80);
        assert!(at(v[0]).y < at(v[1]).y);
        assert!(!t.transpose(v[2]), "not shown");
    }
}
