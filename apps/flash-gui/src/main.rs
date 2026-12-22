//! Flash GUI: a low-latency GPU-accelerated frontend for Flash.
//!
//! Renders Flash's `Grid` directly on the GPU (zero PTY / zero ANSI encoding)
//! with a dynamic shelf-packed glyph atlas, a spring-animated cursor,
//! and native floating overlays for the fuzzy picker, command line, and toasts.

#![forbid(unsafe_code)]

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod atlas;
mod backend;
mod clipboard;
mod color;
mod cursor;
mod gpu;
mod input;
mod ui;

use std::env;
use std::ffi::OsString;
use std::num::NonZeroU8;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flash_app::requests::Settings;
use flash_core::{Event, KeyCode, KeyEvent, Modifiers, OptionId, OptionValue};
use flash_term::Renderer;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{Ime, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowId};

use crate::atlas::{CellMetrics, FontLoader};
use crate::backend::{Backend, GuiWake};
use crate::gpu::GpuState;
use crate::input::{InputAction, convert_key};
use crate::ui::SceneBuilder;

const DEFAULT_FONT_SIZE: f32 = 15.0;
const MIN_FONT_SIZE: f32 = 8.0;
const MAX_FONT_SIZE: f32 = 48.0;
/// Between the frames of a cursor animation where the window system does
/// not pace them (see [`paces_redraws`]): `PresentMode::Mailbox` would spin
/// at thousands of FPS.
const ANIM_FRAME_INTERVAL: Duration = Duration::from_millis(8);

/// Whether a requested redraw waits for the display's next frame after
/// `Window::pre_present_notify`: Wayland's frame callbacks. A timer drifts
/// against the display, and the animation stutters.
fn paces_redraws(event_loop: &ActiveEventLoop) -> bool {
    #[cfg(target_os = "linux")]
    {
        use winit::platform::wayland::ActiveEventLoopExtWayland;
        event_loop.is_wayland()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = event_loop;
        false
    }
}

struct Cli {
    path: Option<PathBuf>,
    settings: Settings,
    font_family: Option<String>,
    /// `None`: the `gui-font-size` option's.
    font_size: Option<f32>,
    animate_cursor: bool,
    help: bool,
}

fn parse_cli(args: &[OsString]) -> Result<Cli, String> {
    let mut path = None;
    let mut config = None;
    let mut init = None;
    let mut tab_width = None;
    let mut font_family = None;
    let mut font_size = None;
    let mut animate_cursor = !env::var("FLASH_GUI_ANIMATE").is_ok_and(|v| v == "0");

    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--help" | "-h") => {
                return Ok(Cli {
                    path: None,
                    settings: Settings {
                        config: None,
                        tab_width: None,
                        init: None,
                    },
                    font_family: None,
                    font_size,
                    animate_cursor,
                    help: true,
                });
            }
            Some("--config") => {
                let f = it.next().ok_or("--config needs a file")?;
                config = Some(PathBuf::from(f));
            }
            Some("--init") => {
                let f = it.next().ok_or("--init needs a file")?;
                init = Some(PathBuf::from(f));
            }
            Some("--tab-width") => {
                let n = it.next().and_then(|v| v.to_str()?.parse::<u8>().ok());
                tab_width = Some(
                    n.and_then(NonZeroU8::new)
                        .ok_or("--tab-width needs 1..=255")?,
                );
            }
            Some("--font") => {
                let f = it
                    .next()
                    .and_then(|v| v.to_str())
                    .ok_or("--font needs a family name")?;
                font_family = Some(f.to_owned());
            }
            Some("--font-size") => {
                let s = it
                    .next()
                    .and_then(|v| v.to_str()?.parse::<f32>().ok())
                    .filter(|&v| v.is_finite() && (MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&v))
                    .ok_or("--font-size needs a number from 8 to 48")?;
                font_size = Some(s);
            }
            Some("--no-animate") => animate_cursor = false,
            Some(flag) if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            _ if path.is_none() => path = Some(PathBuf::from(arg)),
            _ => return Err("only one file can be opened from the command line".to_owned()),
        }
    }

    Ok(Cli {
        path,
        // As `apps/flash`: the flag, else the user's file.
        settings: Settings {
            config: Settings::config_path(config),
            tab_width,
            init: flash_app::plugins::init_path(init),
        },
        font_family,
        font_size,
        animate_cursor,
        help: false,
    })
}

struct FlashGuiApp {
    cli: Cli,
    proxy: EventLoopProxy<GuiWake>,
    /// Taken when the window is made.
    fonts: Option<FontLoader>,
    window: Option<Arc<Window>>,
    window_title: String,
    title_key: TitleKey,
    gpu: Option<GpuState>,
    backend: Option<Backend>,
    renderer: Renderer,
    scene: SceneBuilder,
    modifiers: ModifiersState,
    /// Ctrl +/- steps added to the configured size, in logical pixels.
    zoom: f32,
    scale_factor: f32,
    dirty: bool,
    minimized: bool,
    next_anim_frame: Option<Instant>,
    ime_cursor: Option<([i32; 2], [u32; 2])>,
    last_frame_ns: u64,
    scroll_accum: f32,
    error: Option<String>,
}

/// The grid that fits `size` physical pixels with cells of `metrics`,
/// inside the window's chrome (a cell of padding above and at the sides).
fn grid_size((pw, ph): (u32, u32), metrics: CellMetrics) -> (u16, u16) {
    let chrome = ui::Chrome::for_metrics(metrics);
    let fit = |px: f32, cell: f32, min: u16| {
        let n = (px.max(0.0) / cell).floor();
        // `as` saturates a float; the cast is in range after `min`.
        (n.min(f32::from(u16::MAX)) as u16).max(min)
    };
    (
        fit(pw as f32 - 2.0 * chrome.left, metrics.width, 20),
        fit(ph as f32 - chrome.top, metrics.height, 6),
    )
}

/// Base logical font size before zoom (CLI flag, else `gui-font-size`, else default).
fn base_font_size(cli: &Cli, backend: Option<&Backend>) -> f32 {
    let editor = backend.map(|b| &b.editor);
    cli.font_size.unwrap_or_else(|| {
        match editor.and_then(|e| e.option(OptionId::GUI_FONT_SIZE, None)) {
            Some(OptionValue::Int(n)) => n as f32,
            _ => DEFAULT_FONT_SIZE,
        }
    })
}

/// The font family wanted (the command line's, else `gui-font`) and the
/// logical size, zoom included and clamped.
fn wanted_font(cli: &Cli, backend: Option<&Backend>, zoom: f32) -> (Option<String>, f32) {
    let editor = backend.map(|b| &b.editor);
    let family =
        cli.font_family
            .clone()
            .or_else(|| match editor?.option(OptionId::GUI_FONT, None)? {
                OptionValue::Str(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
                _ => None,
            });
    let size = (base_font_size(cli, backend) + zoom).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
    (family, size)
}

/// What the window title was last built from (see `sync_title`).
#[derive(Default)]
struct TitleKey {
    set: bool,
    doc: Option<flash_core::DocumentId>,
    cwd: Option<std::path::PathBuf>,
    modified: bool,
    path: Option<std::path::PathBuf>,
    name: Option<String>,
}

impl FlashGuiApp {
    fn new(cli: Cli, proxy: EventLoopProxy<GuiWake>, fonts: FontLoader) -> Self {
        let animate = cli.animate_cursor;
        Self {
            cli,
            proxy,
            fonts: Some(fonts),
            window: None,
            window_title: String::from("Flash"),
            title_key: TitleKey::default(),
            gpu: None,
            backend: None,
            renderer: Renderer::new(),
            scene: SceneBuilder::new(animate),
            modifiers: ModifiersState::empty(),
            zoom: 0.0,
            scale_factor: 1.0,
            dirty: true,
            minimized: false,
            next_anim_frame: None,
            ime_cursor: None,
            last_frame_ns: 0,
            scroll_accum: 0.0,
            error: None,
        }
    }

    /// Marks the frame dirty and asks for a redraw if `changed`.
    fn changed(&mut self, changed: bool) {
        if changed {
            self.dirty = true;
            if !self.minimized
                && let Some(win) = &self.window
            {
                win.request_redraw();
            }
        }
    }

    /// The editor's screen follows the window's size in cells.
    fn sync_grid_size(&mut self) {
        let (Some(gpu), Some(backend)) = (&self.gpu, &mut self.backend) else {
            return;
        };
        let (width, height) = grid_size(gpu.size(), gpu.atlas.metrics());
        if (width, height) != backend.editor.screen() {
            backend.handle_event(&Event::Resize { width, height });
            self.scene.cursor.reset();
        }
        self.changed(true);
    }

    /// The font follows [`wanted_font`] at the window's scale; the grid is
    /// resized if the cells changed. Cheap when nothing did: it runs every
    /// loop, so `:set gui-font` applies at once.
    fn sync_font(&mut self) {
        let (family, size) = wanted_font(&self.cli, self.backend.as_ref(), self.zoom);
        let px = (size * self.scale_factor).round();
        if self
            .gpu
            .as_mut()
            .is_some_and(|gpu| gpu.set_font(family.as_deref(), px))
        {
            self.sync_grid_size();
        }
    }

    /// The window title follows the focused document's name and whether it
    /// is modified. What it depends on is compared first (no allocation),
    /// so the frames of a cursor animation do not rebuild it.
    fn sync_title(&mut self) {
        let (Some(win), Some(backend)) = (&self.window, &self.backend) else {
            return;
        };
        let editor = &backend.editor;
        let focused = editor.focus().and_then(|v| editor.view_document(v));
        let key = &self.title_key;
        let unchanged = key.doc == focused.map(|(v, _)| v.doc())
            && key.cwd.as_deref() == editor.working_dir()
            && focused.is_none_or(|(_, doc)| {
                key.modified == doc.is_modified()
                    && key.path.as_deref() == doc.path()
                    && key.name.as_deref() == doc.name()
            });
        if unchanged && key.set {
            return;
        }
        let next = match focused {
            Some((_, doc)) => {
                let name = flash_term::render::display_name(editor, doc);
                let mark = if doc.is_modified() { "•" } else { "—" };
                format!("{name} {mark} Flash")
            }
            None => String::from("Flash"),
        };
        self.title_key = TitleKey {
            set: true,
            doc: focused.map(|(v, _)| v.doc()),
            cwd: editor.working_dir().map(ToOwned::to_owned),
            modified: focused.is_some_and(|(_, d)| d.is_modified()),
            path: focused.and_then(|(_, d)| d.path().map(ToOwned::to_owned)),
            name: focused.and_then(|(_, d)| d.name().map(str::to_owned)),
        };
        if next != self.window_title {
            win.set_title(&next);
            self.window_title = next;
        }
    }

    /// Types `text` key by key (control chars dropped).
    fn type_text(&mut self, text: &str) {
        if let Some(backend) = &mut self.backend {
            let mut changed = false;
            for c in text.chars().filter(|c| !c.is_control()) {
                changed |= backend.handle_event(&Event::Key(KeyEvent::new(
                    KeyCode::Char(c),
                    Modifiers::NONE,
                )));
            }
            self.changed(changed);
        }
    }

    fn apply_zoom(&mut self, delta: f32) {
        self.zoom = if delta == 0.0 {
            0.0
        } else {
            let base = base_font_size(&self.cli, self.backend.as_ref());
            (self.zoom + delta).clamp(MIN_FONT_SIZE - base, MAX_FONT_SIZE - base)
        };
        self.sync_font();
    }

    /// Ends the event loop if the editor quit.
    fn exit_if_quit(&self, event_loop: &ActiveEventLoop) {
        if self
            .backend
            .as_ref()
            .is_some_and(|b| b.editor.should_quit())
        {
            event_loop.exit();
        }
    }

    fn render_frame(&mut self, event_loop: &ActiveEventLoop) {
        self.sync_title();
        let (Some(gpu), Some(backend)) = (&mut self.gpu, &mut self.backend) else {
            return;
        };
        let t0 = Instant::now();
        let Some((grid, cursor)) =
            self.renderer
                .compose_grid(&backend.editor, self.last_frame_ns, true)
        else {
            return;
        };
        let viewport = gpu.size();
        let metrics = gpu.atlas.metrics();
        let ime_rect = cursor.map(|c| {
            let chrome = ui::Chrome::for_metrics(metrics);
            (
                [
                    (chrome.left + f32::from(c.x) * metrics.width).round() as i32,
                    (chrome.top + f32::from(c.y) * metrics.height).round() as i32,
                ],
                [
                    metrics.width.round().max(1.0) as u32,
                    metrics.height.round().max(1.0) as u32,
                ],
            )
        });
        let (atlas, queue) = gpu.atlas_and_queue();
        let animating = self
            .scene
            .build(&backend.editor, grid, cursor, viewport, atlas, queue, t0);
        let layers = [
            (
                self.scene.base_quads.as_slice(),
                self.scene.base_glyphs.as_slice(),
            ),
            (
                self.scene.overlay_quads.as_slice(),
                self.scene.overlay_glyphs.as_slice(),
            ),
        ];
        // Only while animating: any other frame is drawn as soon as there is
        // something new to show.
        let paced = animating && paces_redraws(event_loop);
        let window = self.window.as_deref();
        let before_present = || {
            if paced && let Some(win) = window {
                win.pre_present_notify();
            }
        };
        match gpu.render(self.scene.clear_color, &layers, before_present) {
            Ok(()) => {}
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                let (w, h) = gpu.size();
                gpu.resize(w, h);
                self.dirty = true;
            }
            Err(wgpu::SurfaceError::OutOfMemory) => {
                self.error = Some("the GPU is out of memory".to_owned());
                event_loop.exit();
                return;
            }
            // Skipped; the next frame tries again.
            Err(wgpu::SurfaceError::Timeout | wgpu::SurfaceError::Other) => self.dirty = true,
        }
        self.last_frame_ns = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
        backend.post_frame();
        if ime_rect != self.ime_cursor {
            self.ime_cursor = ime_rect;
            if let (Some(([x, y], [w, h])), Some(win)) = (ime_rect, &self.window) {
                win.set_ime_cursor_area(PhysicalPosition::new(x, y), PhysicalSize::new(w, h));
            }
        }
        self.next_anim_frame = (animating && !paced).then(|| Instant::now() + ANIM_FRAME_INTERVAL);
        if (self.dirty || paced)
            && let Some(win) = &self.window
        {
            win.request_redraw();
        }
    }
}

impl ApplicationHandler<GuiWake> for FlashGuiApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Flash")
            .with_inner_size(LogicalSize::new(1280.0, 820.0));
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                self.error = Some(format!("create window: {e}"));
                event_loop.exit();
                return;
            }
        };
        window.set_ime_allowed(true);
        self.scale_factor = window.scale_factor() as f32;
        // The command line's font for now; the config's once it is read.
        let (family, size) = wanted_font(&self.cli, self.backend.as_ref(), self.zoom);
        let font_px = (size * self.scale_factor).round();
        let fonts = self.fonts.take().unwrap_or_else(FontLoader::spawn);
        let gpu = match GpuState::new(Arc::clone(&window), fonts, family, font_px) {
            Ok(g) => g,
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
                return;
            }
        };
        let size = grid_size(gpu.size(), gpu.atlas.metrics());
        let backend = match Backend::start(
            self.cli.path.as_deref(),
            self.cli.settings.clone(),
            size,
            self.proxy.clone(),
        ) {
            Ok(b) => b,
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
                return;
            }
        };
        self.window = Some(window);
        self.gpu = Some(gpu);
        self.backend = Some(backend);
        self.sync_font();
        self.sync_title();
        self.changed(true);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, _event: GuiWake) {
        let changed = self.backend.as_mut().is_some_and(Backend::drain_background);
        self.changed(changed);
        self.exit_if_quit(event_loop);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            // As `:q`: refused (with a message) while anything is unsaved.
            WindowEvent::CloseRequested => {
                let changed = self
                    .backend
                    .as_mut()
                    .is_some_and(|b| b.run_named("quit", 1));
                self.changed(changed);
                if self.backend.is_none() {
                    event_loop.exit();
                }
            }
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::Resized(size) => {
                self.minimized = size.width == 0 || size.height == 0;
                if self.minimized {
                    return;
                }
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                }
                self.sync_grid_size();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale_factor = scale_factor as f32;
                self.sync_font();
            }
            WindowEvent::Focused(gained) => {
                let changed = self
                    .backend
                    .as_mut()
                    .is_some_and(|b| b.handle_event(&Event::Focus { gained }));
                self.changed(changed);
            }
            // Text from an input method is typed, key by key: in normal
            // mode it is commands, as on a keyboard.
            WindowEvent::Ime(Ime::Commit(text)) => self.type_text(&text),
            WindowEvent::KeyboardInput { event, .. } => match convert_key(&event, self.modifiers) {
                InputAction::Editor(ev) => {
                    let changed = self.backend.as_mut().is_some_and(|b| b.handle_event(&ev));
                    self.changed(changed);
                }
                InputAction::Text(text) => self.type_text(&text),
                InputAction::PasteClipboard => {
                    let changed = self.backend.as_mut().is_some_and(Backend::paste_clipboard);
                    self.changed(changed);
                }
                InputAction::Zoom(delta) => self.apply_zoom(delta),
                InputAction::None => {}
            },
            // The view scrolls; the cursor moves only to stay on screen.
            WindowEvent::MouseWheel { delta, .. } => {
                let rows = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 3.0,
                    MouseScrollDelta::PixelDelta(pos) => {
                        let ch = self.gpu.as_ref().map_or(20.0, |g| g.atlas.metrics().height);
                        pos.y as f32 / ch
                    }
                };
                self.scroll_accum += rows;
                let steps = self.scroll_accum.trunc();
                if steps != 0.0
                    && let Some(backend) = &mut self.backend
                {
                    self.scroll_accum -= steps;
                    let name = if steps > 0.0 {
                        "scroll-up"
                    } else {
                        "scroll-down"
                    };
                    // At most a screenful a wheel event.
                    let count = steps.abs().min(f32::from(backend.editor.screen().1)) as usize;
                    let changed = backend.run_named(name, count);
                    self.changed(changed);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(backend) = &mut self.backend {
                    self.dirty |= backend.drain_background();
                }
                if self
                    .backend
                    .as_ref()
                    .is_some_and(|b| b.editor.should_quit())
                {
                    event_loop.exit();
                    return;
                }
                if self.minimized {
                    self.dirty = false;
                    return;
                }
                self.dirty = false;
                self.render_frame(event_loop);
            }
            _ => {}
        }
        self.exit_if_quit(event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.sync_font();
        let changed = self.backend.as_mut().is_some_and(Backend::drain_background);
        self.changed(changed);
        self.exit_if_quit(event_loop);
        let busy = self.backend.as_ref().is_some_and(Backend::has_work);
        if self.minimized {
            // Nothing is drawn, but work that needs no wake (a backlog,
            // ready plugin tasks) still runs: it would stall otherwise.
            if busy {
                event_loop.set_control_flow(ControlFlow::Poll);
            } else if let Some(deadline) = self.backend.as_ref().and_then(Backend::next_deadline) {
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
            } else {
                event_loop.set_control_flow(ControlFlow::Wait);
            }
            return;
        }
        let now = Instant::now();
        let anim_due = self.next_anim_frame.is_some_and(|t| now >= t);
        if self.dirty || anim_due {
            if anim_due {
                self.next_anim_frame = None;
            }
            self.changed(true);
        }
        if busy {
            event_loop.set_control_flow(ControlFlow::Poll);
        } else {
            let backend_deadline = self.backend.as_ref().and_then(Backend::next_deadline);
            let deadline = match (self.next_anim_frame, backend_deadline) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            match deadline {
                Some(d) => event_loop.set_control_flow(ControlFlow::WaitUntil(d)),
                None => event_loop.set_control_flow(ControlFlow::Wait),
            }
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        // Saves still running finish before the process ends.
        if let Some(warning) = self.backend.as_mut().and_then(Backend::shutdown) {
            eprintln!("flash-gui: {warning}");
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    let cli = match parse_cli(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("flash-gui: {e}");
            return ExitCode::FAILURE;
        }
    };
    if cli.help {
        println!(
            "Usage: flash-gui [OPTIONS] [FILE]\n\n\
             Options:\n\
             \x20 --config <file>      Use an alternate config.toml\n\
             \x20 --init <file>        Use an alternate init.luau\n\
             \x20 --tab-width <1-255>  Override tab width\n\
             \x20 --font <family>      Font family (default: the gui-font option, else monospace)\n\
             \x20 --font-size <px>     Logical font size in px (default: the gui-font-size option)\n\
             \x20 --no-animate         Disable smooth cursor glide\n\
             \x20 -h, --help           Show this help"
        );
        return ExitCode::SUCCESS;
    }

    // First, so that it overlaps as much of the start as it can.
    let fonts = FontLoader::spawn();
    let event_loop = match EventLoop::<GuiWake>::with_user_event().build() {
        Ok(el) => el,
        Err(e) => {
            eprintln!("flash-gui: event loop: {e}");
            return ExitCode::FAILURE;
        }
    };
    let proxy = event_loop.create_proxy();
    let mut app = FlashGuiApp::new(cli, proxy, fonts);
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("flash-gui: {e}");
        return ExitCode::FAILURE;
    }
    if let Some(err) = app.error {
        eprintln!("flash-gui: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::parse_cli;

    fn args(a: &[&str]) -> Vec<OsString> {
        a.iter().map(OsString::from).collect()
    }

    #[test]
    fn cli_options_and_one_file() {
        let cli = parse_cli(&args(&["--font-size", "20", "--no-animate", "a.rs"])).unwrap();
        assert_eq!(cli.font_size, Some(20.0));
        assert_eq!(parse_cli(&[]).unwrap().font_size, None, "the option's");
        assert!(!cli.animate_cursor);
        assert_eq!(cli.path.as_deref(), Some(std::path::Path::new("a.rs")));
        assert!(parse_cli(&args(&["a", "b"])).is_err());
        assert!(parse_cli(&args(&["--font-size", "100"])).is_err());
        assert!(parse_cli(&args(&["--font-size", "NaN"])).is_err());
        assert!(parse_cli(&args(&["--tab-width", "0"])).is_err());
        assert!(parse_cli(&args(&["--nope"])).is_err());
        assert!(parse_cli(&args(&["--config"])).is_err());
        assert!(parse_cli(&args(&["-h"])).unwrap().help);
    }

    /// As the terminal binary: without `--config`/`--init`, the user's
    /// files (`~/.config/flash/...`), not none.
    #[test]
    fn config_and_init_default_to_the_users_files() {
        use flash_app::requests::Settings;
        let cli = parse_cli(&[]).unwrap();
        assert_eq!(cli.settings.config, Settings::config_path(None));
        assert_eq!(cli.settings.init, flash_app::plugins::init_path(None));
        assert!(cli.settings.config.is_some(), "HOME is set in tests");
        let cli = parse_cli(&args(&["--config", "/x/c.toml", "--init", "/x/i.luau"])).unwrap();
        assert_eq!(
            cli.settings.config.as_deref(),
            Some(std::path::Path::new("/x/c.toml"))
        );
        assert_eq!(
            cli.settings.init.as_deref(),
            Some(std::path::Path::new("/x/i.luau"))
        );
    }

    #[test]
    fn grid_size_fits_the_window_with_a_floor() {
        let m = crate::atlas::CellMetrics {
            width: 10.0,
            height: 20.0,
            baseline: 15.0,
            font_size: 14.0,
        };
        // A cell of padding on each side and above comes off the window
        // first: 805 - 2*10 = 785 px wide, 410 - 10 = 400 px high.
        assert_eq!(super::grid_size((805, 410), m), (78, 20));
        assert_eq!(super::grid_size((1, 1), m), (20, 6));
        assert_eq!(
            super::grid_size((u32::MAX, u32::MAX), m),
            (u16::MAX, u16::MAX)
        );
    }
}
