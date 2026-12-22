//! Low-latency `wgpu` 2-draw-call instanced renderer for Flash GUI.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use winit::window::Window;

use crate::atlas::{FontLoader, GlyphAtlas};
use crate::cursor::Corners;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GlobalsUniform {
    viewport: [f32; 2],
    _pad: [f32; 2],
}

/// One instanced rounded rectangle / background cell / floating card / cursor.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct QuadInstance {
    pub rect: [f32; 4],
    pub color: [f32; 4],
    pub border_color: [f32; 4],
    /// `[radius, border_width, shadow_blur, shadow_alpha]`; a negative
    /// radius marks a [`QuadInstance::polygon`].
    pub params: [f32; 4],
}

impl QuadInstance {
    /// A filled, antialiased quadrilateral (the cursor's trail). Its
    /// corners take the places of `rect` and `border_color`.
    #[inline]
    pub fn polygon([a, b, c, d]: Corners, color: [f32; 4]) -> Self {
        Self {
            rect: [a[0], a[1], b[0], b[1]],
            color,
            border_color: [c[0], c[1], d[0], d[1]],
            params: [-1.0, 0.0, 0.0, 0.0],
        }
    }

    #[inline]
    pub fn solid(x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) -> Self {
        Self {
            rect: [x, y, w, h],
            color,
            border_color: [0.0; 4],
            params: [0.0; 4],
        }
    }

    #[inline]
    pub fn rounded(x: f32, y: f32, w: f32, h: f32, color: [f32; 4], radius: f32) -> Self {
        Self {
            rect: [x, y, w, h],
            color,
            border_color: [0.0; 4],
            params: [radius, 0.0, 0.0, 0.0],
        }
    }

    #[inline]
    #[expect(
        clippy::too_many_arguments,
        reason = "a quad is its geometry and colors"
    )]
    pub fn panel(
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: [f32; 4],
        border_color: [f32; 4],
        radius: f32,
        border_w: f32,
        shadow_blur: f32,
        shadow_alpha: f32,
    ) -> Self {
        Self {
            rect: [x, y, w, h],
            color,
            border_color,
            params: [radius, border_w, shadow_blur, shadow_alpha],
        }
    }
}

#[cfg(test)]
#[test]
fn gui_shader_validates() {
    use wgpu::naga::{front::wgsl, valid};
    let module = wgsl::parse_str(include_str!("shader.wgsl")).unwrap();
    valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::empty())
        .validate(&module)
        .unwrap();
}

/// One instanced textured glyph quad sampling the dynamic atlas.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct GlyphInstance {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub color: [f32; 4],
    pub flags: u32,
    pub _pad: [u32; 3],
}

impl GlyphInstance {
    #[inline]
    pub fn new(rect: [f32; 4], uv: [f32; 4], color: [f32; 4], is_color: bool) -> Self {
        Self {
            rect,
            uv,
            color,
            flags: u32::from(is_color),
            _pad: [0; 3],
        }
    }
}

pub struct GpuState {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    globals_buf: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    atlas_bg: wgpu::BindGroup,
    quad_pipeline: wgpu::RenderPipeline,
    glyph_pipeline: wgpu::RenderPipeline,
    quad_buf: wgpu::Buffer,
    quad_cap: usize,
    glyph_buf: wgpu::Buffer,
    glyph_cap: usize,
    layer_ranges: Vec<(Range<u32>, Range<u32>)>,
    last_upload_digest: Option<(u64, usize, usize)>,
    pub atlas: GlyphAtlas,
}

impl GpuState {
    pub fn new(
        window: Arc<Window>,
        fonts: FontLoader,
        font_family: Option<String>,
        font_size_px: f32,
    ) -> Result<Self, String> {
        let size = window.inner_size();
        // Vulkan where there is a driver for it; OpenGL only if not. Left to
        // choose, wgpu took the GL backend here, whose EGL presentation
        // crashed in libwayland-client (SIGSEGV in wl_proxy_marshal).
        // `WGPU_BACKEND` (vulkan, gl, ...) still overrides.
        let (surface, adapter) = match wgpu::Backends::from_env() {
            Some(backends) => adapter_for(backends, &window)?,
            None => adapter_for(wgpu::Backends::PRIMARY, &window)
                .or_else(|_| adapter_for(wgpu::Backends::GL, &window))?,
        };
        if std::env::var_os("FLASH_GUI_DEBUG").is_some() {
            let info = adapter.get_info();
            eprintln!(
                "flash-gui: {} ({:?}, {})",
                info.name, info.backend, info.driver
            );
        }

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("flash-gui-device"),
                required_features: wgpu::Features::empty(),
                required_limits:
                    wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ))
        .map_err(|e| format!("request device: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| "surface reports no supported texture formats".to_owned())?;
        let alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .ok_or_else(|| "surface reports no supported alpha modes".to_owned())?;

        // Mailbox (no tearing, no waiting for vblank) where offered, else
        // Fifo. Not Immediate: it tears.
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 1,
        };
        surface.configure(&device, &config);

        let atlas = GlyphAtlas::new(&device, fonts.finish(), font_family, font_size_px);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("flash-gui-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("shader.wgsl"))),
        });

        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("flash-gui-globals"),
            size: std::mem::size_of::<GlobalsUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let globals_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("flash-gui-globals-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("flash-gui-globals-bg"),
            layout: &globals_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buf.as_entire_binding(),
            }],
        });

        let atlas_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("flash-gui-atlas-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let atlas_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("flash-gui-atlas-bg"),
            layout: &atlas_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(atlas.texture_view()),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(atlas.sampler()),
                },
            ],
        });

        let blend = Some(wgpu::BlendState::ALPHA_BLENDING);

        let quad_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("flash-gui-quad-layout"),
            bind_group_layouts: &[&globals_bgl],
            push_constant_ranges: &[],
        });

        let quad_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("flash-gui-quad-pipeline"),
            layout: Some(&quad_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_quad"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<QuadInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x4,
                        1 => Float32x4,
                        2 => Float32x4,
                        3 => Float32x4,
                    ],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_quad"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let glyph_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("flash-gui-glyph-layout"),
            bind_group_layouts: &[&globals_bgl, &atlas_bgl],
            push_constant_ranges: &[],
        });

        let glyph_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("flash-gui-glyph-pipeline"),
            layout: Some(&glyph_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_glyph"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<GlyphInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x4,
                        1 => Float32x4,
                        2 => Float32x4,
                        3 => Uint32,
                    ],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_glyph"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let quad_cap = 4096;
        let glyph_cap = 8192;
        let quad_buf = create_instance_buf(
            &device,
            "quads",
            quad_cap,
            std::mem::size_of::<QuadInstance>(),
        );
        let glyph_buf = create_instance_buf(
            &device,
            "glyphs",
            glyph_cap,
            std::mem::size_of::<GlyphInstance>(),
        );

        let state = Self {
            surface,
            device,
            queue,
            config,
            globals_buf,
            globals_bg,
            atlas_bg,
            quad_pipeline,
            glyph_pipeline,
            quad_buf,
            quad_cap,
            glyph_buf,
            glyph_cap,
            layer_ranges: Vec::with_capacity(4),
            last_upload_digest: None,
            atlas,
        };
        state.write_globals();
        Ok(state)
    }

    /// The glyph atlas, and the queue it uploads through.
    pub fn atlas_and_queue(&mut self) -> (&mut GlyphAtlas, &wgpu::Queue) {
        (&mut self.atlas, &self.queue)
    }

    /// Draws in `family` (`None`: system monospace) at `px` physical
    /// pixels from now on; whether anything changed.
    pub fn set_font(&mut self, family: Option<&str>, px: f32) -> bool {
        self.atlas.set_font(&self.queue, family, px)
    }

    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.write_globals();
    }

    fn write_globals(&self) {
        let uniform = GlobalsUniform {
            viewport: [self.config.width as f32, self.config.height as f32],
            _pad: [0.0; 2],
        };
        self.queue
            .write_buffer(&self.globals_buf, 0, bytemuck::bytes_of(&uniform));
    }

    /// Renders a multi-layer frame (`layers` of `(quads, glyphs)`) in a single
    /// GPU render pass so floating overlays (picker, command line, toasts)
    /// composite cleanly over the editor canvas with minimal draw calls.
    /// `before_present` runs only if there is a frame to present.
    pub fn render(
        &mut self,
        clear_color: [f32; 4],
        layers: &[(&[QuadInstance], &[GlyphInstance])],
        before_present: impl FnOnce(),
    ) -> Result<(), wgpu::SurfaceError> {
        let total_quads: usize = layers.iter().map(|(q, _)| q.len()).sum();
        let total_glyphs: usize = layers.iter().map(|(_, g)| g.len()).sum();

        if total_quads > self.quad_cap {
            self.quad_cap = total_quads.next_power_of_two();
            self.quad_buf = create_instance_buf(
                &self.device,
                "quads",
                self.quad_cap,
                std::mem::size_of::<QuadInstance>(),
            );
            self.last_upload_digest = None;
        }
        if total_glyphs > self.glyph_cap {
            self.glyph_cap = total_glyphs.next_power_of_two();
            self.glyph_buf = create_instance_buf(
                &self.device,
                "glyphs",
                self.glyph_cap,
                std::mem::size_of::<GlyphInstance>(),
            );
            self.last_upload_digest = None;
        }

        let mut q_off = 0usize;
        let mut g_off = 0usize;
        // Skip GPU instance-buffer uploads when the frame's quads and glyphs
        // are identical to the previous upload (e.g. idle vsync repaints).
        let digest = {
            use std::hash::Hasher;
            let mut h = rustc_hash::FxHasher::default();
            for &(quads, glyphs) in layers {
                h.write_usize(quads.len());
                h.write(bytemuck::cast_slice(quads));
                h.write_usize(glyphs.len());
                h.write(bytemuck::cast_slice(glyphs));
            }
            (h.finish(), total_quads, total_glyphs)
        };
        let needs_upload = self.last_upload_digest != Some(digest);
        self.layer_ranges.clear();
        for &(quads, glyphs) in layers {
            if needs_upload {
                if !quads.is_empty() {
                    let byte_off = (q_off * std::mem::size_of::<QuadInstance>()) as u64;
                    self.queue
                        .write_buffer(&self.quad_buf, byte_off, bytemuck::cast_slice(quads));
                }
                if !glyphs.is_empty() {
                    let byte_off = (g_off * std::mem::size_of::<GlyphInstance>()) as u64;
                    self.queue.write_buffer(
                        &self.glyph_buf,
                        byte_off,
                        bytemuck::cast_slice(glyphs),
                    );
                }
            }
            self.layer_ranges.push((
                q_off as u32..(q_off + quads.len()) as u32,
                g_off as u32..(g_off + glyphs.len()) as u32,
            ));
            q_off += quads.len();
            g_off += glyphs.len();
        }
        self.last_upload_digest = Some(digest);

        let frame = self.surface.get_current_texture()?;
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("flash-gui-encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("flash-gui-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(clear_color[0]),
                            g: f64::from(clear_color[1]),
                            b: f64::from(clear_color[2]),
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            // Group 0 (`globals_bg`) is shared by both pipelines.
            pass.set_bind_group(0, &self.globals_bg, &[]);
            for (q_range, g_range) in &self.layer_ranges {
                if !q_range.is_empty() {
                    pass.set_pipeline(&self.quad_pipeline);
                    pass.set_vertex_buffer(0, self.quad_buf.slice(..));
                    pass.draw(0..6, q_range.clone());
                }
                if !g_range.is_empty() {
                    pass.set_pipeline(&self.glyph_pipeline);
                    pass.set_bind_group(1, &self.atlas_bg, &[]);
                    pass.set_vertex_buffer(0, self.glyph_buf.slice(..));
                    pass.draw(0..6, g_range.clone());
                }
            }
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        before_present();
        frame.present();
        Ok(())
    }
}

/// A surface on `window` for `backends`, and the adapter that can present
/// to it (the surface keeps what it needs of the instance).
fn adapter_for(
    backends: wgpu::Backends,
    window: &Arc<Window>,
) -> Result<(wgpu::Surface<'static>, wgpu::Adapter), String> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends,
        ..Default::default()
    });
    let surface = instance
        .create_surface(Arc::clone(window))
        .map_err(|e| format!("create surface: {e}"))?;
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: Some(&surface),
        force_fallback_adapter: false,
    }))
    .ok_or_else(|| format!("no GPU adapter for {backends:?} can draw to the window"))?;
    Ok((surface, adapter))
}

fn create_instance_buf(
    device: &wgpu::Device,
    label: &str,
    cap: usize,
    stride: usize,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (cap.max(1) * stride) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
