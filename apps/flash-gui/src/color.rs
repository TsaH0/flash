//! Theme color conversion (sRGB -> linear RGBA for wgpu) and premium GUI palette.

use std::sync::LazyLock;

use flash_core::theme::{Attributes, Color, Style};

/// Refined deep-midnight editor defaults used when a theme leaves `Color::Reset`.
pub const DEFAULT_BG_SRGB: [u8; 3] = [0x11, 0x13, 0x1c];
pub const DEFAULT_FG_SRGB: [u8; 3] = [0xdc, 0xe2, 0xf2];

/// Elevated layered surfaces for floating picker, command palette, and toasts.
pub const SURFACE_BG_SRGB: [u8; 3] = [0x16, 0x19, 0x25];
pub const SURFACE_ELEVATED_SRGB: [u8; 3] = [0x1d, 0x22, 0x33];
pub const SURFACE_HOVER_SRGB: [u8; 3] = [0x24, 0x2a, 0x3f];
pub const SURFACE_BORDER_SRGB: [u8; 3] = [0x31, 0x38, 0x54];
pub const SPECULAR_HIGHLIGHT_SRGB: [u8; 3] = [0x9c, 0xb4, 0xf8];

pub const ACCENT_SRGB: [u8; 3] = [0x7a, 0xa2, 0xf7];
pub const ACCENT_ALT_SRGB: [u8; 3] = [0xbb, 0x9a, 0xf7];
pub const ACCENT_CYAN_SRGB: [u8; 3] = [0x7d, 0xcf, 0xff];
pub const ACCENT_GREEN_SRGB: [u8; 3] = [0x9e, 0xce, 0x6a];
pub const ACCENT_YELLOW_SRGB: [u8; 3] = [0xe0, 0xaf, 0x68];
pub const ACCENT_RED_SRGB: [u8; 3] = [0xf7, 0x76, 0x8e];
pub const MUTED_FG_SRGB: [u8; 3] = [0x72, 0x7b, 0x9e];

/// 16 ANSI colors (standard + bright) tuned for crisp contrast on dark surfaces.
const ANSI_16: [[u8; 3]; 16] = [
    [0x1d, 0x20, 0x2f], // 0: black
    [0xf7, 0x76, 0x8e], // 1: red
    [0x9e, 0xce, 0x6a], // 2: green
    [0xe0, 0xaf, 0x68], // 3: yellow
    [0x7a, 0xa2, 0xf7], // 4: blue
    [0xbb, 0x9a, 0xf7], // 5: magenta
    [0x7d, 0xcf, 0xff], // 6: cyan
    [0xc0, 0xca, 0xf5], // 7: white
    [0x56, 0x5f, 0x89], // 8: bright black (gray)
    [0xff, 0x89, 0x9d], // 9: bright red
    [0xb9, 0xf2, 0x7c], // 10: bright green
    [0xff, 0xc7, 0x77], // 11: bright yellow
    [0x8d, 0xb0, 0xff], // 12: bright blue
    [0xcb, 0xa6, 0xf7], // 13: bright magenta
    [0x89, 0xdd, 0xff], // 14: bright cyan
    [0xeb, 0xf0, 0xff], // 15: bright white
];

/// The sRGB transfer function's inverse for one channel.
fn decode(c: u8) -> f32 {
    let x = f32::from(c) / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// [`decode`] for every byte, computed once: styles are resolved for every
/// cell of every frame, and `powf` there cost more than the rest of the
/// scene.
static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| std::array::from_fn(|i| decode(i as u8)));

/// Converts an 8-bit sRGB channel to linear f32.
#[inline]
pub fn srgb_to_linear(c: u8) -> f32 {
    LINEAR[usize::from(c)]
}

#[inline]
pub fn rgba_from_srgb(rgb: [u8; 3], alpha: f32) -> [f32; 4] {
    [
        srgb_to_linear(rgb[0]),
        srgb_to_linear(rgb[1]),
        srgb_to_linear(rgb[2]),
        alpha,
    ]
}

/// Converts a 256-color xterm palette index to sRGB bytes.
pub fn indexed_to_srgb(idx: u8) -> [u8; 3] {
    if idx < 16 {
        return ANSI_16[usize::from(idx)];
    }
    if idx >= 232 {
        let v = 8 + (idx - 232) * 10;
        return [v, v, v];
    }
    let n = idx - 16;
    let r = n / 36;
    let g = (n % 36) / 6;
    let b = n % 6;
    let map = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
    [map(r), map(g), map(b)]
}

/// Resolves a `flash_core::theme::Color` into sRGB bytes, falling back to `default`.
#[inline]
pub fn color_to_srgb(color: Color, default: [u8; 3]) -> [u8; 3] {
    match color {
        Color::Reset => default,
        Color::Ansi(i) => ANSI_16[usize::from(i) % 16],
        Color::Indexed(i) => indexed_to_srgb(i),
        Color::Rgb(r, g, b) => [r, g, b],
    }
}

/// Resolves `(fg, bg)` linear RGBA colors for a `Style`, applying `REVERSE` and `DIM`.
#[inline]
pub fn resolve_style(
    style: Style,
    default_fg: [u8; 3],
    default_bg: [u8; 3],
) -> ([f32; 4], [f32; 4]) {
    let mut fg = color_to_srgb(style.fg, default_fg);
    let mut bg = color_to_srgb(style.bg, default_bg);
    if style.attributes.contains(Attributes::REVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    let fg_alpha = if style.attributes.contains(Attributes::DIM) {
        0.58
    } else {
        1.0
    };
    (rgba_from_srgb(fg, fg_alpha), rgba_from_srgb(bg, 1.0))
}

#[inline]
pub fn with_alpha(mut c: [f32; 4], alpha: f32) -> [f32; 4] {
    c[3] = alpha;
    c
}

#[inline]
pub fn mix_rgba(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let inv = 1.0 - t;
    [
        a[0] * inv + b[0] * t,
        a[1] * inv + b[1] * t,
        a[2] * inv + b[2] * t,
        a[3] * inv + b[3] * t,
    ]
}

#[cfg(test)]
mod tests {
    use super::{decode, indexed_to_srgb, srgb_to_linear};

    #[test]
    fn the_table_is_the_transfer_function() {
        for c in 0..=255u8 {
            assert_eq!(srgb_to_linear(c).to_bits(), decode(c).to_bits(), "{c}");
        }
        assert_eq!(srgb_to_linear(0), 0.0);
        assert_eq!(srgb_to_linear(255), 1.0);
    }

    #[test]
    fn xterm_256_colors() {
        assert_eq!(indexed_to_srgb(16), [0, 0, 0]);
        assert_eq!(indexed_to_srgb(21), [0, 0, 255]);
        assert_eq!(indexed_to_srgb(231), [255, 255, 255]);
        assert_eq!(indexed_to_srgb(232), [8, 8, 8]);
        assert_eq!(indexed_to_srgb(255), [238, 238, 238]);
    }
}
