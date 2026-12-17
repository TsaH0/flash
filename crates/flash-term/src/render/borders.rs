//! The glyphs boxes are drawn with.

use flash_core::CmdlineBorder;

#[derive(Clone, Copy)]
pub(super) struct BorderGlyphs {
    pub(super) tl: &'static str,
    pub(super) tr: &'static str,
    pub(super) bl: &'static str,
    pub(super) br: &'static str,
    pub(super) h: &'static str,
    pub(super) v: &'static str,
}

pub(super) fn border_chars(border: CmdlineBorder) -> Option<BorderGlyphs> {
    match border {
        CmdlineBorder::Rounded => Some(BorderGlyphs {
            tl: "╭",
            tr: "╮",
            bl: "╰",
            br: "╯",
            h: "─",
            v: "│",
        }),
        CmdlineBorder::Single => Some(BorderGlyphs {
            tl: "┌",
            tr: "┐",
            bl: "└",
            br: "┘",
            h: "─",
            v: "│",
        }),
        CmdlineBorder::Double => Some(BorderGlyphs {
            tl: "╔",
            tr: "╗",
            bl: "╚",
            br: "╝",
            h: "═",
            v: "║",
        }),
        CmdlineBorder::Heavy => Some(BorderGlyphs {
            tl: "┏",
            tr: "┓",
            bl: "┗",
            br: "┛",
            h: "━",
            v: "┃",
        }),
        CmdlineBorder::None => None,
    }
}
