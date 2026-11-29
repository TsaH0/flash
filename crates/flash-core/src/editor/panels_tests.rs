//! Stage 13a-1 T3: panels laid out in Rust.

use proptest::prelude::*;

use super::panels::{layout_docks, layout_float};
use super::*;

fn spec(kind: PanelKind, widths: &[Option<Size>], primary: usize) -> PanelSpec {
    PanelSpec {
        kind,
        title: "T".into(),
        header: String::new(),
        footer: String::new(),
        panes: widths
            .iter()
            .enumerate()
            .map(|(i, &width)| PaneSpec {
                doc: DocumentId::default(),
                width,
                primary: i == primary,
            })
            .collect(),
    }
}

fn float(collapse_below: u16) -> PanelKind {
    PanelKind::Float { collapse_below }
}

fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn size() -> impl Strategy<Value = Option<Size>> {
    prop_oneof![
        Just(None),
        (1u16..80).prop_map(|c| Some(Size::Cells(c))),
        (1u8..=100).prop_map(|p| Some(Size::Percent(p))),
    ]
}

proptest! {
    #[test]
    fn float_panes_tile_the_frame(
        width in 1u16..300,
        height in 1u16..100,
        widths in proptest::collection::vec(size(), 1..=4),
        primary in 0usize..4,
    ) {
        let primary = primary % widths.len();
        let area = rect(0, 0, width, height);
        let s = spec(float(0), &widths, primary);
        let Some(l) = layout_float(area, &s) else { return Ok(()); };
        let f = l.frame;
        prop_assert!(f.x + f.width <= width && f.y + f.height <= height);
        prop_assert!(f.width >= 3 && f.height >= 3);
        // Centred, within one cell.
        prop_assert!((f.x as i32 - (width - f.x - f.width) as i32).abs() <= 1);
        let inner = rect(f.x + 1, f.y + 1, f.width - 2, f.height - 2);
        let shown: Vec<Rect> = l.panes.iter().flatten().copied().collect();
        prop_assert!(!shown.is_empty());
        let mut columns: u32 = l.hairlines.len() as u32;
        for p in &shown {
            prop_assert!(p.width >= 1);
            prop_assert_eq!((p.y, p.height), (inner.y, inner.height));
            prop_assert!(p.x >= inner.x && p.x + p.width <= inner.x + inner.width);
            columns += u32::from(p.width);
        }
        prop_assert_eq!(columns, u32::from(inner.width), "panes and hairlines cover the inner width");
        // Disjoint, in order, one hairline between neighbours.
        for (i, w) in shown.windows(2).enumerate() {
            prop_assert_eq!(w[0].x + w[0].width, l.hairlines[i]);
            prop_assert_eq!(l.hairlines[i] + 1, w[1].x);
        }
    }

    #[test]
    fn below_collapse_only_the_primary_shows(
        width in 10u16..84,
        widths in proptest::collection::vec(size(), 2..=4),
        primary in 0usize..4,
    ) {
        let primary = primary % widths.len();
        let s = spec(float(85), &widths, primary);
        let Some(l) = layout_float(rect(0, 0, width, 30), &s) else { return Ok(()); };
        for (i, p) in l.panes.iter().enumerate() {
            prop_assert_eq!(p.is_some(), i == primary);
        }
        prop_assert_eq!(l.panes[primary].unwrap().width, l.frame.width - 2);
        prop_assert!(l.hairlines.is_empty());
    }
}

#[test]
fn the_explorers_columns() {
    let s = spec(
        float(85),
        &[Some(Size::Percent(22)), Some(Size::Percent(33)), None],
        1,
    );
    let l = layout_float(rect(0, 0, 120, 40), &s).unwrap();
    assert_eq!(l.frame, rect(2, 1, 116, 38));
    let panes: Vec<Rect> = l.panes.iter().map(|p| p.unwrap()).collect();
    assert_eq!(
        panes,
        [rect(3, 2, 24, 36), rect(28, 2, 36, 36), rect(65, 2, 52, 36)]
    );
    assert_eq!(l.hairlines, [27, 64]);
}

#[test]
fn a_float_that_cannot_fit_is_none() {
    let s = spec(float(0), &[None], 0);
    assert!(layout_float(rect(0, 0, 6, 4), &s).is_none());
    assert!(layout_float(rect(0, 0, 7, 5), &s).is_some());
}

#[test]
fn docks_take_their_size_from_the_area() {
    let bottom = spec(
        PanelKind::Dock {
            side: DockSide::Bottom,
            size: Size::Percent(28),
        },
        &[None, None],
        0,
    );
    let (rest, docks) = layout_docks(rect(0, 0, 80, 23), &[&bottom]);
    assert_eq!(rest, rect(0, 0, 80, 17));
    assert_eq!(docks[0].area, rect(0, 17, 80, 6));
    // The title row, then two panes side by side with a hairline.
    assert_eq!(docks[0].panes, [rect(0, 18, 40, 5), rect(41, 18, 39, 5)]);
    assert_eq!(docks[0].hairlines, [40]);
    let left = spec(
        PanelKind::Dock {
            side: DockSide::Left,
            size: Size::Cells(20),
        },
        &[None],
        0,
    );
    let (rest, docks) = layout_docks(rect(0, 0, 80, 23), &[&left]);
    // A border column on the side facing the tiles.
    assert_eq!(rest, rect(21, 0, 59, 23));
    assert_eq!(docks[0].panes, [rect(0, 1, 20, 22)]);
}

fn editor() -> (Editor, DocumentId, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("main\n"), None);
    let view = ed.open_view(doc).unwrap();
    (ed, doc, view)
}

fn pane_doc(ed: &mut Editor, owner: Owner, name: &str) -> DocumentId {
    ed.open_scratch(
        owner,
        ScratchSpec {
            name: name.into(),
            text: Text::from("x\n"),
            language: None,
            read_only: true,
            listed: false,
        },
    )
    .unwrap()
}

#[test]
fn a_dock_takes_rows_from_the_tiles() {
    let (mut ed, _, main) = editor();
    let p = ed.new_owner("p").unwrap();
    let doc = pane_doc(&mut ed, p, "out");
    let mut s = spec(
        PanelKind::Dock {
            side: DockSide::Bottom,
            size: Size::Percent(28),
        },
        &[None],
        0,
    );
    s.panes[0].doc = doc;
    let id = ed.open_panel(p, s, None).unwrap();
    assert_eq!(ed.tiles()[0].1.height, 24 - 1 - 6);
    assert_eq!(ed.view(main).unwrap().size().1, 17);
    assert_eq!(ed.focus(), Some(main), "not focused unless asked");
    ed.close_panel(p, id).unwrap();
    assert_eq!(ed.tiles()[0].1.height, 23);
}

#[test]
fn closing_a_focused_panel_returns_focus() {
    let (mut ed, _, main) = editor();
    let p = ed.new_owner("p").unwrap();
    let a = pane_doc(&mut ed, p, "a");
    let b = pane_doc(&mut ed, p, "b");
    let mut s = spec(float(0), &[None, None], 1);
    s.panes[0].doc = a;
    s.panes[1].doc = b;
    let id = ed.open_panel(p, s, Some(1)).unwrap();
    let views = ed.panel_views(id).to_vec();
    assert_eq!(ed.focus(), Some(views[1]));
    assert!(
        !ed.tiles().iter().any(|&(v, _)| views.contains(&v)),
        "floats are not tiles"
    );
    assert_eq!(ed.panels().count(), 1);
    ed.close_panel(p, id).unwrap();
    assert_eq!(ed.focus(), Some(main));
    assert!(
        views.iter().all(|&v| ed.view(v).is_none()),
        "its panes' views are closed"
    );
    // Another owner cannot close it; removing the owner does.
    let mut s = spec(float(0), &[None], 0);
    s.panes[0].doc = a;
    let id = ed.open_panel(p, s, Some(0)).unwrap();
    let q = ed.new_owner("q").unwrap();
    assert!(ed.close_panel(q, id).is_err());
    ed.remove_owner(p);
    assert_eq!(ed.panels().count(), 0);
    assert_eq!(ed.focus(), Some(main));
}

#[test]
fn a_tiny_screen_hides_a_float_without_panicking() {
    let (mut ed, _, _) = editor();
    let p = ed.new_owner("p").unwrap();
    let a = pane_doc(&mut ed, p, "a");
    let mut s = spec(float(85), &[Some(Size::Percent(30)), None], 1);
    s.panes[0].doc = a;
    s.panes[1].doc = a;
    let id = ed.open_panel(p, s, Some(1)).unwrap();
    let focused = ed.focus();
    ed.handle(&Event::Resize {
        width: 10,
        height: 3,
    });
    assert!(ed.panels().all(|p| p.frame.is_none()), "nothing fits");
    assert_eq!(ed.focus(), focused, "focus kept");
    ed.handle(&Event::Resize {
        width: 80,
        height: 24,
    });
    let shown = ed.panels().next().unwrap();
    assert!(shown.frame.is_some());
    // Under 85 columns: only the primary pane.
    assert_eq!(shown.panes.iter().filter(|(_, r)| r.is_some()).count(), 1);
    let _ = id;
}

#[test]
fn panel_titles_change() {
    let (mut ed, _, _) = editor();
    let p = ed.new_owner("p").unwrap();
    let a = pane_doc(&mut ed, p, "a");
    let mut s = spec(float(0), &[None], 0);
    s.panes[0].doc = a;
    let id = ed.open_panel(p, s, None).unwrap();
    ed.set_panel_text(
        p,
        id,
        Some("New".into()),
        Some("~/a".into()),
        Some("[q] Close".into()),
    )
    .unwrap();
    let shown = ed.panels().next().unwrap();
    assert_eq!(
        (shown.title, shown.header, shown.footer),
        ("New", "~/a", "[q] Close")
    );
}

/// Two tiles (`a` above `b`, `b` focused) and a float that took the focus.
fn two_tiles_and_a_float() -> (Editor, ViewId, ViewId, Owner, PanelId) {
    let (mut ed, _, a) = editor();
    ed.run_named("split", &Context::default());
    let b = ed.focus().unwrap();
    assert_ne!(a, b);
    let p = ed.new_owner("p").unwrap();
    let doc = pane_doc(&mut ed, p, "list");
    let mut s = spec(float(0), &[None], 0);
    s.panes[0].doc = doc;
    let id = ed.open_panel(p, s, Some(0)).unwrap();
    (ed, a, b, p, id)
}

#[test]
fn split_and_only_in_a_panel_pane_leave_the_tiles_alone() {
    let (mut ed, a, b, _, id) = two_tiles_and_a_float();
    let pane = ed.panel_views(id)[0];
    for name in ["split", "vsplit", "only"] {
        ed.run_named(name, &Context::default());
        let tiles: Vec<ViewId> = ed.tiles().iter().map(|&(v, _)| v).collect();
        assert_eq!(tiles, [a, b], "{name}");
        assert_eq!(ed.focus(), Some(pane), "{name}");
    }
}

#[test]
fn a_document_opened_from_a_panel_goes_to_the_tile_it_came_from() {
    let (mut ed, a, b, _, _) = two_tiles_and_a_float();
    let doc = ed.open(Text::from("other\n"), None);
    let view = ed.open_view(doc).unwrap();
    let tiles: Vec<ViewId> = ed.tiles().iter().map(|&(v, _)| v).collect();
    assert_eq!(tiles, [a, view], "it replaces b, not the first tile");
    assert!(ed.view(b).is_some(), "b is hidden, not closed");
    // A split opened from the panel goes beside that tile too, and keeps
    // the other tiles.
    let (mut ed, a, b, _, id) = two_tiles_and_a_float();
    let doc = ed.open(Text::from("other\n"), None);
    let target = OpenTarget {
        origin: Some(ed.panel_views(id)[0]),
        place: Place::Split { vertical: true },
        at: None,
        visit: None,
    };
    let view = ed.place_document(doc, target).unwrap();
    let tiles: Vec<ViewId> = ed.tiles().iter().map(|&(v, _)| v).collect();
    assert_eq!(tiles.len(), 3, "no tile lost: {tiles:?}");
    assert!(tiles.contains(&a) && tiles.contains(&b) && tiles.contains(&view));
}

#[test]
fn focus_comes_back_however_the_panel_took_it() {
    // Focused through set_focus, not focus_panel; closed by closing its
    // pane's view, not close_panel.
    let (mut ed, _, b, _, id) = two_tiles_and_a_float();
    let pane = ed.panel_views(id)[0];
    ed.set_focus(b).unwrap();
    ed.set_focus(pane).unwrap();
    ed.close_view(pane).unwrap();
    assert_eq!(ed.panels().count(), 0, "the panel went with its pane");
    assert_eq!(ed.focus(), Some(b), "back to the tile it came from");
}

#[test]
fn a_panel_has_at_most_max_panes() {
    let (mut ed, _, _) = editor();
    let p = ed.new_owner("p").unwrap();
    let a = pane_doc(&mut ed, p, "a");
    let views = ed.views().count();
    let mut s = spec(float(0), &[None; super::panels::MAX_PANES + 1], 0);
    for pane in &mut s.panes {
        pane.doc = a;
    }
    assert!(ed.open_panel(p, s.clone(), None).is_err());
    assert_eq!(ed.views().count(), views, "no view made");
    s.panes.truncate(super::panels::MAX_PANES);
    assert!(ed.open_panel(p, s, None).is_ok());
}
