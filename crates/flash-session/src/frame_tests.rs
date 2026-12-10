//! Surface diffs: any sequence applied to a client's frame rebuilds the
//! server's exactly; a keystroke sends a row or two.

use flash_core::editor::{
    ClientMode, Editor, Event, Owner, PaneSpec, PanelKind, PanelSpec, Rect, parse_sequence,
};
use flash_core::text::Text;
use flash_core::theme::{Attributes, Color, Style};
use flash_term::Renderer;
use flash_term::emit::{CursorState, Shape};
use flash_term::grid::{Cell, Grid};
use proptest::prelude::*;

use crate::frame::{
    FrameBuilder, Placed, SurfaceDiff, SurfaceFrame, SurfaceId, SurfaceRole, ThemeTable, decode,
    encode, place,
};

/// Sends `diff` over the wire and applies it.
fn deliver(client: &mut SurfaceFrame, diff: &SurfaceDiff) -> usize {
    let bytes = encode(diff);
    let back = decode(&bytes).expect("decodes");
    assert_eq!(&back, diff, "the codec round-trips");
    client.apply(&back).expect("applies");
    bytes.len()
}

fn rebuilt(client: &SurfaceFrame) -> Grid {
    let mut g = Grid::default();
    client.compose_into(&mut g);
    g
}

// Random frames.

const SYMBOLS: [(&str, usize); 6] = [("a", 1), ("Z", 1), (" ", 1), ("老", 2), ("é", 1), ("│", 1)];

fn style(i: u8) -> Style {
    match i % 4 {
        0 => Style::default(),
        1 => Style {
            fg: Color::Ansi(2),
            ..Style::default()
        },
        2 => Style {
            fg: Color::Rgb(1, 2, 3),
            bg: Color::Indexed(200),
            attributes: Attributes::BOLD | Attributes::UNDERLINE,
        },
        _ => Style {
            bg: Color::Reset,
            fg: Color::Indexed(7),
            attributes: Attributes::REVERSE,
        },
    }
}

#[derive(Debug, Clone)]
enum Step {
    /// Draws a symbol at a cell.
    Put(u16, u16, usize, u8, bool),
    /// A new layout: rectangles with role kinds and keys.
    Layout(Vec<(u8, u64, u16, u16, u16, u16)>),
    Resize(u16, u16),
    Cursor(Option<(u16, u16)>),
    Theme(u8),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        8 => (0u16..40, 0u16..14, 0usize..SYMBOLS.len(), 0u8..4, any::<bool>())
            .prop_map(|(x, y, s, st, r)| Step::Put(x, y, s, st, r)),
        2 => proptest::collection::vec((0u8..4, 0u64..4, 0u16..40, 0u16..14, 1u16..30, 1u16..10), 0..5)
            .prop_map(Step::Layout),
        1 => (1u16..40, 1u16..14).prop_map(|(w, h)| Step::Resize(w, h)),
        1 => proptest::option::of((0u16..40, 0u16..14)).prop_map(Step::Cursor),
        1 => (0u8..3).prop_map(Step::Theme),
    ]
}

fn role(kind: u8, key: u64) -> SurfaceRole {
    match kind {
        0 => SurfaceRole::EditorPane {
            view_id: key,
            focused: key == 0,
        },
        1 => SurfaceRole::Statusline,
        2 => SurfaceRole::UiSurface { panel_id: key },
        _ => SurfaceRole::Float {
            float_id: key,
            title: format!("f{key}"),
            rect: crate::frame::ProportionalRect::of(Rect::default(), (1, 1)),
        },
    }
}

/// `layout` placed on a `cols` × `rows` screen, as [`place`] would.
fn placed(layout: &[(u8, u64, u16, u16, u16, u16)], (cols, rows): (u16, u16)) -> Vec<Placed> {
    let mut out = vec![Placed {
        key: (0, 0),
        role: SurfaceRole::Chrome,
        rect: Rect {
            x: 0,
            y: 0,
            width: cols,
            height: rows,
        },
    }];
    for &(kind, key, x, y, w, h) in layout {
        if x >= cols || y >= rows || out.iter().any(|p| p.key == (kind + 1, key)) {
            continue;
        }
        out.push(Placed {
            key: (kind + 1, key),
            role: role(kind, key),
            rect: Rect {
                x,
                y,
                width: w.min(cols - x),
                height: h.min(rows - y),
            },
        });
    }
    out
}

fn theme(i: u8) -> ThemeTable {
    ThemeTable {
        name: format!("t{i}"),
        styles: vec![("ui.text".into(), style(i))],
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    /// Zero drift: after every frame, the client's surfaces painted in
    /// their order are the server's grid, cell for cell.
    #[test]
    fn any_sequence_of_diffs_rebuilds_the_frame_exactly(
        steps in proptest::collection::vec(step(), 1..60),
    ) {
        let mut grid = Grid::new(20, 8);
        let mut layout = Vec::new();
        let mut cursor = None;
        let mut th = theme(0);
        let mut server = FrameBuilder::new();
        let mut client = SurfaceFrame::default();
        for s in steps {
            match s {
                Step::Put(x, y, sym, st, resync) => {
                    let (symbol, width) = SYMBOLS[sym];
                    let (x, y) = (x % grid.width(), y % grid.height());
                    grid.put(x, y, grid.width(), symbol, width, style(st), resync && width == 1);
                }
                Step::Layout(l) => layout = l,
                Step::Resize(w, h) => {
                    let old = grid.clone();
                    grid = Grid::new(w, h);
                    for y in 0..h.min(old.height()) {
                        for x in 0..w.min(old.width()) {
                            let c = old.cell(x, y);
                            if !c.is_continuation() {
                                let width = if c.symbol == "老" { 2 } else { 1 };
                                grid.put(x, y, w, &c.symbol, width, c.style, false);
                            }
                        }
                    }
                }
                Step::Cursor(c) => {
                    cursor = c.map(|(x, y)| CursorState { x, y, shape: Shape::Bar });
                }
                Step::Theme(i) => th = theme(i),
            }
            let p = placed(&layout, (grid.width(), grid.height()));
            if let Some(diff) = server.diff(&grid, &p, &th, cursor) {
                deliver(&mut client, &diff);
            }
            prop_assert_eq!(&rebuilt(&client), &grid);
            prop_assert_eq!(client.cursor, cursor);
            prop_assert_eq!(client.theme.as_ref(), Some(&th));
        }
    }

    /// The decoder refuses what is not a diff without panicking.
    #[test]
    fn arbitrary_bytes_never_panic_the_decoder(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
        let _ = decode(&bytes);
    }
}

// Frames of a real editor.

/// An editor composed and diffed as a session does for one client.
struct Screen {
    renderer: Renderer,
    server: FrameBuilder,
    client: SurfaceFrame,
}

impl Screen {
    fn new() -> Screen {
        Screen {
            renderer: Renderer::new(),
            server: FrameBuilder::new(),
            client: SurfaceFrame::default(),
        }
    }

    /// The frame's diff, delivered; its bytes on the wire.
    fn frame(&mut self, ed: &Editor) -> Option<(SurfaceDiff, usize)> {
        let cursor = self.renderer.compose_grid(ed, 0, false)?.1;
        let grid = self.renderer.composed();
        let p = place(ed, (grid.width(), grid.height()), self.renderer.overlays());
        let diff = self.server.diff(grid, &p, &ThemeTable::of(ed), cursor)?;
        let bytes = deliver(&mut self.client, &diff);
        assert_eq!(&rebuilt(&self.client), self.renderer.composed());
        Some((diff, bytes))
    }
}

fn editor(lines: usize) -> Editor {
    let mut ed = Editor::new(80, 24);
    let text: String = (0..lines)
        .map(|i| format!("line {i} of the text\n"))
        .collect();
    let doc = ed.open(Text::from(text.as_str()), None);
    ed.open_view(doc).unwrap();
    ed
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

const KEYS: [&str; 14] = [
    "i x y esc",
    "j",
    "k",
    "C-w v",
    "C-w s",
    "C-w q",
    ":",
    "esc",
    "w",
    "G",
    "g g",
    "o 老 é esc",
    "u",
    "x",
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    /// A real editor's frames, keys typed at random (splits, prompts,
    /// wide graphemes, scrolling): the client stays exact.
    #[test]
    fn an_editors_frames_rebuild_exactly(keys in proptest::collection::vec(0usize..KEYS.len(), 1..25)) {
        let mut ed = editor(60);
        let mut screen = Screen::new();
        screen.frame(&ed);
        for k in keys {
            press(&mut ed, KEYS[k]);
            screen.frame(&ed);
        }
    }
}

#[test]
fn typing_a_character_sends_its_row_and_the_status_line_only() {
    let mut ed = editor(40);
    let mut screen = Screen::new();
    let (first, first_bytes) = screen.frame(&ed).unwrap();
    assert!(
        first.theme_patch.is_some(),
        "the theme goes with the first frame"
    );
    press(&mut ed, "i");
    screen.frame(&ed);
    press(&mut ed, "q");
    let (diff, bytes) = screen.frame(&ed).unwrap();
    assert!(diff.theme_patch.is_none(), "not the theme again");
    assert!(diff.removed_surfaces.is_empty());
    let mut rows = 0;
    for patch in &diff.updated_surfaces {
        let role = &screen.client.surfaces[&patch.id].role;
        assert!(patch.rect.is_none(), "nothing moved");
        match role {
            SurfaceRole::EditorPane { focused: true, .. } => {
                assert!(
                    (1..=2).contains(&patch.rows.len()),
                    "{:?}",
                    patch.rows.len()
                );
                rows += patch.rows.len();
            }
            SurfaceRole::Statusline => assert_eq!(patch.rows.len(), 1),
            other => panic!("{other:?} changed for a keystroke"),
        }
    }
    assert!(rows >= 1);
    assert!(bytes < 400, "{bytes} bytes for one character");
    assert!(
        bytes * 10 < first_bytes,
        "{bytes} against a whole frame's {first_bytes}"
    );
    // Nothing changed: nothing is sent.
    assert!(screen.frame(&ed).is_none());
}

fn float(doc: flash_core::editor::DocumentId) -> PanelSpec {
    PanelSpec {
        kind: PanelKind::Float { collapse_below: 0 },
        title: "Notes".into(),
        header: String::new(),
        footer: String::new(),
        panes: vec![PaneSpec {
            doc,
            width: None,
            primary: true,
        }],
    }
}

#[test]
fn floats_prompts_and_splits_are_surfaces_with_their_roles() {
    let mut ed = editor(10);
    let doc = ed.documents().next().unwrap().0;
    let owner: Owner = ed.new_owner("test").unwrap();
    let mut screen = Screen::new();
    screen.frame(&ed);
    let roles = |s: &Screen| -> Vec<SurfaceRole> {
        s.client
            .z_order
            .iter()
            .map(|id| s.client.surfaces[id].role.clone())
            .collect()
    };
    assert!(matches!(roles(&screen)[0], SurfaceRole::Chrome));
    assert!(roles(&screen).contains(&SurfaceRole::Statusline));
    let panel = ed.open_panel(owner, float(doc), None).unwrap();
    screen.frame(&ed);
    let floats: Vec<_> = roles(&screen)
        .into_iter()
        .filter_map(|r| match r {
            SurfaceRole::Float {
                float_id,
                title,
                rect,
            } => Some((float_id, title, rect)),
            _ => None,
        })
        .collect();
    assert_eq!(floats.len(), 1);
    assert_eq!(floats[0].0, panel.to_u64());
    assert_eq!(floats[0].1, "Notes");
    assert!(floats[0].2.w_ratio > 0.0 && floats[0].2.w_ratio <= 1.0);
    ed.close_panel(owner, panel).unwrap();
    let (diff, _) = screen.frame(&ed).unwrap();
    assert_eq!(diff.removed_surfaces.len(), 1);
    // The prompt replaces the status line on the bottom row.
    press(&mut ed, ":");
    screen.frame(&ed);
    assert!(roles(&screen).contains(&SurfaceRole::Cmdline));
    assert!(!roles(&screen).contains(&SurfaceRole::Statusline));
    press(&mut ed, "esc C-w v");
    screen.frame(&ed);
    let panes = roles(&screen)
        .into_iter()
        .filter(|r| matches!(r, SurfaceRole::EditorPane { .. }))
        .count();
    assert_eq!(panes, 2);
}

#[test]
fn each_client_is_sent_its_own_frames() {
    let mut ed = editor(10);
    let doc = ed.documents().next().unwrap().0;
    let owner = ed.new_owner("test").unwrap();
    let a = ed.attach_client(ClientMode::Following, 80, 24);
    let b = ed.attach_client(ClientMode::Following, 60, 20);
    let (mut sa, mut sb) = (Screen::new(), Screen::new());
    ed.with_client(a, |ed| sa.frame(ed)).unwrap();
    ed.with_client(b, |ed| sb.frame(ed)).unwrap();
    assert_eq!(sb.client.screen, (60, 20));
    ed.with_client(a, |ed| ed.open_panel(owner, float(doc), None).unwrap())
        .unwrap();
    let fa = ed.with_client(a, |ed| sa.frame(ed)).unwrap();
    let fb = ed.with_client(b, |ed| sb.frame(ed)).unwrap();
    let has_float = |s: &Screen| {
        s.client
            .surfaces
            .values()
            .any(|s| matches!(s.role, SurfaceRole::Float { .. }))
    };
    assert!(fa.is_some() && has_float(&sa));
    assert!(fb.is_none(), "b's screen did not change");
    assert!(!has_float(&sb));
}

#[test]
fn a_skipped_frame_is_refused_and_changes_nothing() {
    let mut grid = Grid::new(4, 2);
    let mut server = FrameBuilder::new();
    let mut client = SurfaceFrame::default();
    let p = placed(&[(0, 0, 0, 0, 4, 1)], (4, 2));
    let first = server.diff(&grid, &p, &theme(0), None).unwrap();
    grid.put(0, 0, 4, "a", 1, Style::default(), false);
    let second = server.diff(&grid, &p, &theme(0), None).unwrap();
    let before = client.clone();
    assert!(client.apply(&second).is_err());
    assert_eq!(client, before);
    client.apply(&first).unwrap();
    client.apply(&second).unwrap();
    assert_eq!(rebuilt(&client), grid);
    // A patch of a surface the client never had is refused too.
    let mut bad = server.diff(&grid, &p, &theme(1), None).unwrap();
    bad.updated_surfaces.push(crate::frame::SurfacePatch {
        id: SurfaceId(999),
        role: None,
        rect: None,
        rows: vec![(0, vec![Cell::blank(Style::default())])],
    });
    let before = client.clone();
    assert!(client.apply(&bad).is_err());
    assert_eq!(client, before);
}
