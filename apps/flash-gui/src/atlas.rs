//! Dynamic shelf-packed GPU glyph atlas backed by `cosmic-text` + `swash`.
//!
//! Each unique `(grapheme, bold, italic)` is shaped and rasterized once on CPU,
//! uploaded to a single `Rgba8UnormSrgb` GPU texture, and drawn via instanced quads.

use std::io;
use std::thread::{self, JoinHandle};

use rustc_hash::FxHashMap;

/// Printable ASCII, cached in a table: no key to build or hash for the
/// glyphs nearly every cell holds.
const ASCII_FIRST: u8 = b'!';
const ASCII_COUNT: usize = (b'~' - b'!' + 1) as usize;

/// The most cached `None` entries (clusters with no bitmap: zero width,
/// missing from every font) before they are dropped. Glyphs with a
/// bitmap are bounded by the texture (full, it is cleared); these take no
/// texture space, so without a cap the map could grow without bound.
/// Dropping them moves no glyph, so the frame being built stays valid.
const MAX_EMPTY_ENTRIES: usize = 8192;

/// Rows cleared per upload strip when resetting the atlas texture (512 KiB
/// scratch instead of a 16 MiB single allocation).
const CLEAR_STRIP_ROWS: u32 = 64;

use compact_str::CompactString;
use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, SwashCache, SwashContent, Weight,
};

/// Atlas texture dimensions (2048x2048 holds thousands of crisp glyphs at HiDPI).
pub const ATLAS_SIZE: u32 = 2048;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct GlyphKey {
    text: CompactString,
    bold: bool,
    italic: bool,
}

/// Cached glyph placement & atlas UV coordinates.
#[derive(Debug, Clone, Copy)]
pub struct AtlasEntry {
    pub uv: [f32; 4],
    pub offset_x: f32,
    pub offset_y: f32,
    pub width: f32,
    pub height: f32,
    pub is_color: bool,
}

/// Monospace cell metrics in physical pixels.
#[derive(Debug, Clone, Copy)]
pub struct CellMetrics {
    pub width: f32,
    pub height: f32,
    pub baseline: f32,
    pub font_size: f32,
}

/// The system's fonts, being listed on a thread of their own: every
/// installed face's tables are read, which is slow when the files are not
/// in the disk cache, and window and GPU setup can overlap it.
pub struct FontLoader(io::Result<JoinHandle<FontSystem>>);

impl FontLoader {
    pub fn spawn() -> Self {
        Self(
            thread::Builder::new()
                .name("flash-gui-fonts".to_owned())
                .spawn(FontSystem::new),
        )
    }

    /// Waits for the fonts. Without the thread (it did not start, or it
    /// panicked) they are listed here instead.
    pub fn finish(self) -> FontSystem {
        self.0
            .ok()
            .and_then(|thread| thread.join().ok())
            .unwrap_or_else(FontSystem::new)
    }
}

/// Dynamic GPU glyph atlas with shelf packing.
pub struct GlyphAtlas {
    font_system: FontSystem,
    swash_cache: SwashCache,
    /// Reused shaping buffer so glyph misses do not allocate a new `Buffer` each time.
    scratch_buffer: Buffer,
    /// Reused RGBA upload buffer so glyph misses do not allocate a `Vec` each time.
    scratch_rgba: Vec<u8>,
    family_name: Option<String>,
    metrics: CellMetrics,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    entries: FxHashMap<GlyphKey, Option<AtlasEntry>>,
    /// `[bold * 2 + italic][byte - '!']`: `None` not rasterized yet,
    /// `Some(None)` nothing to draw.
    ascii: Box<[[Option<Option<AtlasEntry>>; ASCII_COUNT]; 4]>,
    /// Bumped whenever the texture is cleared: entries taken before are
    /// stale (a frame that saw it change is built again).
    generation: u64,
    /// `None` entries in `entries` (see [`MAX_EMPTY_ENTRIES`]).
    empty_entries: usize,
    cursor_x: u32,
    cursor_y: u32,
    shelf_h: u32,
}

impl GlyphAtlas {
    pub fn new(
        device: &wgpu::Device,
        mut font_system: FontSystem,
        family_name: Option<String>,
        font_size_px: f32,
    ) -> Self {
        let swash_cache = SwashCache::new();
        let metrics = measure_cell(&mut font_system, family_name.as_deref(), font_size_px);
        let mut scratch_buffer = Buffer::new(
            &mut font_system,
            Metrics::new(metrics.font_size, metrics.height),
        );
        scratch_buffer.set_size(
            &mut font_system,
            Some(metrics.width * 8.0),
            Some(metrics.height * 2.0),
        );

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("flash-gui-glyph-atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // sRGB, as the surface: color glyphs' bytes are sRGB-encoded.
            // Coverage masks are in alpha, which is linear either way.
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("flash-gui-atlas-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        Self {
            font_system,
            swash_cache,
            scratch_buffer,
            scratch_rgba: Vec::with_capacity(64 * 64 * 4),
            family_name,
            metrics,
            texture,
            view,
            sampler,
            entries: FxHashMap::with_capacity_and_hasher(512, Default::default()),
            ascii: Box::new([[None; ASCII_COUNT]; 4]),
            generation: 0,
            empty_entries: 0,
            cursor_x: 1,
            cursor_y: 1,
            shelf_h: 0,
        }
    }

    pub fn metrics(&self) -> CellMetrics {
        self.metrics
    }

    /// Changes whenever cached entries become invalid.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn texture_view(&self) -> &wgpu::TextureView {
        &self.view
    }

    pub fn sampler(&self) -> &wgpu::Sampler {
        &self.sampler
    }

    /// The family (`None`: the system's monospace) and physical size
    /// glyphs are drawn in from now on; the cache is cleared if either
    /// changed. Whether anything changed.
    pub fn set_font(
        &mut self,
        queue: &wgpu::Queue,
        family: Option<&str>,
        font_size_px: f32,
    ) -> bool {
        let clamped = font_size_px.clamp(8.0, 72.0);
        if family == self.family_name.as_deref() && (clamped - self.metrics.font_size).abs() < 0.25
        {
            return false;
        }
        self.family_name = family.map(str::to_owned);
        self.metrics = measure_cell(&mut self.font_system, family, clamped);
        self.scratch_buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.metrics.font_size, self.metrics.height),
        );
        self.scratch_buffer.set_size(
            &mut self.font_system,
            Some(self.metrics.width * 8.0),
            Some(self.metrics.height * 2.0),
        );
        self.clear(queue);
        true
    }

    /// Resets the shelf packer, releases stale CPU swash bitmaps, and clears
    /// the atlas texture in bounded strips.
    pub fn clear(&mut self, queue: &wgpu::Queue) {
        self.entries.clear();
        self.empty_entries = 0;
        // Reset CPU-side swash bitmap cache so font zooms / evictions never leak RAM.
        self.swash_cache = SwashCache::new();
        *self.ascii = [[None; ASCII_COUNT]; 4];
        self.generation += 1;
        self.cursor_x = 1;
        self.cursor_y = 1;
        self.shelf_h = 0;

        let strip = vec![0u8; (ATLAS_SIZE * CLEAR_STRIP_ROWS * 4) as usize];
        let mut y = 0;
        while y < ATLAS_SIZE {
            let rows = CLEAR_STRIP_ROWS.min(ATLAS_SIZE - y);
            let byte_len = (ATLAS_SIZE * rows * 4) as usize;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &strip[..byte_len],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ATLAS_SIZE * 4),
                    rows_per_image: Some(rows),
                },
                wgpu::Extent3d {
                    width: ATLAS_SIZE,
                    height: rows,
                    depth_or_array_layers: 1,
                },
            );
            y += rows;
        }
    }

    /// Returns the cached GPU atlas entry for `(text, bold, italic)`, rasterizing
    /// and uploading it on first use.
    pub fn get_or_rasterize(
        &mut self,
        queue: &wgpu::Queue,
        text: &str,
        bold: bool,
        italic: bool,
    ) -> Option<AtlasEntry> {
        if text.is_empty() || text == " " {
            return None;
        }
        if let &[b] = text.as_bytes()
            && let Some(i) = b.checked_sub(ASCII_FIRST).map(usize::from)
            && i < ASCII_COUNT
        {
            let style = usize::from(bold) * 2 + usize::from(italic);
            if let Some(cached) = self.ascii[style][i] {
                return cached;
            }
            let entry = self.rasterize(queue, text, bold, italic);
            // A clear while rasterizing emptied the table: still record it.
            self.ascii[style][i] = Some(entry);
            return entry;
        }
        let key = GlyphKey {
            text: CompactString::new(text),
            bold,
            italic,
        };
        if let Some(&cached) = self.entries.get(&key) {
            return cached;
        }
        let entry = self.rasterize(queue, text, bold, italic);
        if entry.is_none() {
            self.empty_entries += 1;
            if self.empty_entries > MAX_EMPTY_ENTRIES {
                self.entries.retain(|_, e| e.is_some());
                self.empty_entries = 0;
            }
        }
        self.entries.insert(key, entry);
        entry
    }

    fn rasterize(
        &mut self,
        queue: &wgpu::Queue,
        text: &str,
        bold: bool,
        italic: bool,
    ) -> Option<AtlasEntry> {
        let family = match self.family_name.as_deref() {
            Some(name) => Family::Name(name),
            None => Family::Monospace,
        };
        let attrs = Attrs::new()
            .family(family)
            .weight(if bold { Weight::BOLD } else { Weight::NORMAL })
            .style(if italic { Style::Italic } else { Style::Normal });
        self.scratch_buffer
            .set_text(&mut self.font_system, text, attrs, Shaping::Advanced);
        self.scratch_buffer
            .shape_until_scroll(&mut self.font_system, false);

        let physical = {
            let run = self.scratch_buffer.layout_runs().next()?;
            let glyph = run.glyphs.first()?;
            glyph.physical((0.0, 0.0), 1.0)
        };
        let image = self
            .swash_cache
            .get_image(&mut self.font_system, physical.cache_key)
            .as_ref()?;
        let placement = image.placement;
        let content = image.content;

        let w = placement.width;
        let h = placement.height;
        if w == 0 || h == 0 || w >= ATLAS_SIZE - 2 || h >= ATLAS_SIZE - 2 {
            return None;
        }

        let expected_bytes = (w * h * 4) as usize;
        self.scratch_rgba.clear();
        self.scratch_rgba.reserve(expected_bytes);
        let is_color = match content {
            SwashContent::Mask => {
                for &a in &image.data {
                    self.scratch_rgba.extend_from_slice(&[255, 255, 255, a]);
                }
                false
            }
            SwashContent::Color => {
                self.scratch_rgba.extend_from_slice(&image.data);
                true
            }
            SwashContent::SubpixelMask => {
                // RGBA, one coverage per subpixel: their mean is the alpha.
                for chunk in image.data.as_chunks::<4>().0 {
                    let a = ((u16::from(chunk[0]) + u16::from(chunk[1]) + u16::from(chunk[2])) / 3)
                        as u8;
                    self.scratch_rgba.extend_from_slice(&[255, 255, 255, a]);
                }
                false
            }
        };

        // A bitmap of another size than its placement says is skipped, not
        // handed to wgpu (which panics on it).
        if self.scratch_rgba.len() != expected_bytes {
            return None;
        }

        // Shelf-pack with 1px padding to prevent bilinear bleed.
        if self.cursor_x + w + 1 >= ATLAS_SIZE {
            self.cursor_x = 1;
            self.cursor_y += self.shelf_h + 1;
            self.shelf_h = 0;
        }
        if self.cursor_y + h + 1 >= ATLAS_SIZE {
            self.clear(queue);
        }
        let ax = self.cursor_x;
        let ay = self.cursor_y;
        self.cursor_x += w + 1;
        self.shelf_h = self.shelf_h.max(h);

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: ax, y: ay, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &self.scratch_rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );

        let inv = 1.0 / ATLAS_SIZE as f32;
        Some(AtlasEntry {
            uv: [
                ax as f32 * inv,
                ay as f32 * inv,
                (ax + w) as f32 * inv,
                (ay + h) as f32 * inv,
            ],
            offset_x: (physical.x + placement.left) as f32,
            offset_y: (self.metrics.baseline - placement.top as f32).round(),
            width: w as f32,
            height: h as f32,
            is_color,
        })
    }
}

fn measure_cell(
    font_system: &mut FontSystem,
    family_name: Option<&str>,
    font_size: f32,
) -> CellMetrics {
    // Airy rows, as a GUI editor's: glyphs stay centered in the taller box.
    let line_height = (font_size * 1.6).round().max(font_size + 2.0);
    let mut buffer = Buffer::new(font_system, Metrics::new(font_size, line_height));
    let family = match family_name {
        Some(name) => Family::Name(name),
        None => Family::Monospace,
    };
    buffer.set_size(font_system, Some(font_size * 10.0), Some(line_height * 2.0));
    buffer.set_text(
        font_system,
        "M",
        Attrs::new().family(family),
        Shaping::Advanced,
    );
    buffer.shape_until_scroll(font_system, false);

    let (width, baseline) = buffer
        .layout_runs()
        .next()
        .map(|run| {
            let w = run.glyphs.first().map_or(font_size * 0.6, |g| g.w);
            (w.ceil().max(4.0), run.line_y)
        })
        .unwrap_or((
            (font_size * 0.6).ceil().max(4.0),
            (font_size * 1.05).round(),
        ));

    CellMetrics {
        width,
        height: line_height,
        baseline,
        font_size,
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::thread;

    use super::FontLoader;

    #[test]
    fn fonts_load_with_or_without_the_thread() {
        let faces = FontLoader::spawn().finish().db().len();
        let not_started = FontLoader(Err(io::Error::other("no thread")));
        assert_eq!(not_started.finish().db().len(), faces);
        let panicked = FontLoader(Ok(thread::spawn(|| panic!("listing fonts"))));
        assert_eq!(panicked.finish().db().len(), faces);
    }
}
