//! wgpu renderer: one pipeline, one instance buffer, one draw call per frame.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use winit::window::Window;

use crate::text::{ATLAS_SIZE, Upload};

/// One UI primitive as consumed by `shader.wgsl`. See the shader header for
/// the meaning of each field.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Instance {
    /// Position and size in logical pixels.
    pub rect: [f32; 4],
    /// Clip rectangle `[x0, y0, x1, y1]` in logical pixels.
    pub clip: [f32; 4],
    /// Fill (or glyph) colour, straight-alpha sRGB.
    pub color: [f32; 4],
    /// Border colour.
    pub color2: [f32; 4],
    /// Glyph or image atlas rectangle in texels.
    pub uv: [f32; 4],
    /// Corner radius, border width, blur radius, primitive kind.
    pub params: [f32; 4],
}

// SAFETY: `#[repr(C)]`, only `f32` fields, no padding, and all-zero is valid.
unsafe impl bytemuck::Zeroable for Instance {}
// SAFETY: see above; every bit pattern is a valid `f32`.
unsafe impl bytemuck::Pod for Instance {}

/// Shader uniforms, laid out to match `Globals` in `shader.wgsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Globals {
    viewport: [f32; 2],
    scale: f32,
    linear_output: f32,
    atlas_size: [f32; 2],
    pad: [f32; 2],
}

// SAFETY: `#[repr(C)]`, only `f32` fields, no padding, and all-zero is valid.
unsafe impl bytemuck::Zeroable for Globals {}
// SAFETY: see above.
unsafe impl bytemuck::Pod for Globals {}

/// Failure to bring up the GPU.
#[derive(Debug)]
pub enum GpuError {
    /// The window could not be turned into a surface.
    Surface(wgpu::CreateSurfaceError),
    /// No adapter can present to the window.
    Adapter(wgpu::RequestAdapterError),
    /// The adapter refused to create a device.
    Device(wgpu::RequestDeviceError),
    /// The surface reports no usable texture format.
    NoSurfaceFormat,
    /// The driver refused to set the surface up for the window.
    Configure(String),
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Surface(e) => write!(f, "cannot create a rendering surface: {e}"),
            Self::Adapter(e) => write!(f, "no compatible GPU adapter: {e}"),
            Self::Device(e) => write!(f, "cannot open the GPU device: {e}"),
            Self::NoSurfaceFormat => f.write_str("the window surface supports no texture formats"),
            Self::Configure(e) => write!(f, "cannot set up the window surface: {e}"),
        }
    }
}

impl std::error::Error for GpuError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Surface(e) => Some(e),
            Self::Adapter(e) => Some(e),
            Self::Device(e) => Some(e),
            Self::NoSurfaceFormat | Self::Configure(_) => None,
        }
    }
}

/// What became of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    /// It was drawn and presented.
    Drawn,
    /// It would have looked as the last one, which the screen still shows: nothing was done, and the
    /// screen did not hold the caller back either.
    Same,
    /// The surface had to be set up again: draw again right away.
    Retry,
    /// Nothing can be shown now (hidden window, timeout); wait for the
    /// next reason to draw.
    Skipped,
}

/// Uncaptured GPU errors logged; later ones are dropped, as a broken
/// frame would repeat the same error every frame.
const MAX_LOGGED_ERRORS: u32 = 8;

/// How long a presented frame is taken for what the screen shows. A frame like it is then presented again
/// all the same, so that one the system lost does not stay lost.
const STANDS: Duration = Duration::from_secs(1);

/// Owns every GPU object needed to draw the UI into the window.
pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    draw: Draw,
    /// Raised when the device is lost (driver reset or update, GPU
    /// switched): the renderer must be created again.
    lost: Arc<AtomicBool>,
    /// What was last drawn beside the window ([`Renderer::draw_aside`]), kept for the next of its size.
    aside: Option<Aside>,
    /// The window changed size since the surface was set up: it is set up
    /// again once, before the next frame, however many sizes passed by.
    resized: bool,
    /// The window is minimised (zero-sized): nothing is drawn.
    hidden: bool,
    /// The last frame asked to be drawn again at once: the next one does
    /// not, so a surface that keeps refusing cannot spin the loop.
    retried: bool,
    /// The frame the window shows, when that is known: one like it need not be drawn.
    shown: Option<Shown>,
    /// Whether the system keeps what was presented until something newer is. X11 without a compositor does
    /// not, and asks for it again like any other frame.
    keeps: bool,
}

/// A presented frame: all that made it look as it does, but for the atlases.
struct Shown {
    instances: Vec<Instance>,
    scale: f32,
    clear: [f32; 4],
    at: Instant,
}

impl Shown {
    /// Whether these would draw it again. As bytes: what is not a number is not equal to itself.
    fn is(&self, instances: &[Instance], scale: f32, clear: [f32; 4]) -> bool {
        self.at.elapsed() < STANDS
            && (self.scale, self.clear) == (scale, clear)
            && bytemuck::cast_slice::<_, u8>(&self.instances) == bytemuck::cast_slice::<_, u8>(instances)
    }
}

/// The format of what holds pictures.
const PICTURES: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// The pipeline, its atlases and buffers: what draws a frame, whatever
/// texture it lands in.
struct Draw {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    globals: wgpu::Buffer,
    atlas: wgpu::Texture,
    /// RGBA thumbnails, the same size as the glyph atlas.
    images: wgpu::Texture,
    /// What a texture that comes later is bound with: the layout, and what else is bound.
    binds: Binds,
    instances: wgpu::Buffer,
    linear_output: bool,
}

/// What the pipeline draws with, but for the opened picture, whose texture comes and goes.
struct Binds {
    layout: wgpu::BindGroupLayout,
    globals: wgpu::Buffer,
    atlas: wgpu::TextureView,
    images: wgpu::TextureView,
    sampler: wgpu::Sampler,
}

impl Binds {
    /// Binds all of it, with `opened` as the opened picture.
    fn with(&self, device: &wgpu::Device, opened: &wgpu::Texture) -> wgpu::BindGroup {
        let opened = opened.create_view(&wgpu::TextureViewDescriptor::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ui"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.globals.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.atlas) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.images) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&opened) },
            ],
        })
    }
}

/// A texture of `size` with `levels` sizes, each half the one before, to be copied to and drawn from.
fn texture(
    device: &wgpu::Device,
    label: &str,
    size: (u32, u32),
    levels: u32,
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

impl Renderer {
    /// The longest side of a texture the GPU takes.
    pub fn most_side(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    /// Initialises wgpu for `window`, preferring the low-power GPU: a UI does
    /// not need the discrete card and waking it costs battery and startup time.
    ///
    /// # Errors
    /// See [`GpuError`].
    pub async fn new(window: Arc<Window>, display: winit::event_loop::OwnedDisplayHandle) -> Result<Self, GpuError> {
        let size = window.inner_size();
        let keeps = !matches!(
            display.display_handle().map(|display| display.as_raw()),
            Ok(RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_))
        );
        let (surface, adapter) = find(&window, &display).await?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("atroxabot"),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                ..Default::default()
            })
            .await
            .map_err(GpuError::Device)?;
        // wgpu's default handler panics, which aborts the app: log instead.
        let logged = AtomicU32::new(0);
        device.on_uncaptured_error(Arc::new(move |error| {
            if logged.fetch_add(1, Ordering::Relaxed) < MAX_LOGGED_ERRORS {
                crate::log::error(format!("GPU error: {error}"));
            }
        }));
        let lost = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&lost);
        device.set_device_lost_callback(move |reason, message| {
            crate::log::error(format!("GPU device lost ({reason:?}): {message}"));
            flag.store(true, Ordering::Relaxed);
        });

        // Blend in sRGB space (like browsers do) by picking a non-sRGB
        // format; fall back to converting in the shader if there is none.
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.has_srgb_suffix())
            .or_else(|| caps.formats.first().copied())
            .ok_or(GpuError::NoSurfaceFormat)?;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes.first().copied().unwrap_or(wgpu::CompositeAlphaMode::Auto),
            view_formats: Vec::new(),
        };
        // Drawing on a surface that was never set up is fatal in wgpu: a refusal fails here instead, and
        // the caller tries again later (after a driver reset the window may not take a new swapchain yet).
        if let Some(error) = configure(&surface, &device, &config) {
            return Err(GpuError::Configure(error.to_string()));
        }
        let draw = Draw::new(&device, format);
        Ok(Self {
            surface,
            device,
            queue,
            config,
            draw,
            lost,
            aside: None,
            resized: false,
            hidden: false,
            retried: false,
            shown: None,
            keeps,
        })
    }

    /// What it draws through, to say beside a measurement.
    #[cfg(all(test, windows))]
    pub fn through(&self) -> String {
        let info = self.device.adapter_info();
        format!("{:?} on {}", info.backend, info.name)
    }

    /// Waits until the GPU has done all it was given: the last frame then has its place on the screen.
    #[cfg(all(test, windows))]
    pub fn finish(&self) {
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
    }

    /// The device was lost: drawing does nothing until the renderer is
    /// created again (with fresh atlases, which lived on the old device).
    #[must_use]
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    /// The window is minimised (zero-sized): there is nothing to draw on.
    #[must_use]
    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// The window has a new size. The swapchain follows before the next
    /// frame: setting it up waits for the GPU, so it is not done for every
    /// step of a resize. A zero-sized (minimised) window draws nothing.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.hidden = width == 0 || height == 0;
        self.forget();
        if !self.hidden && (width, height) != (self.config.width, self.config.height) {
            (self.config.width, self.config.height) = (width, height);
            self.resized = true;
        }
    }

    /// The window was hidden, covered or another size: the next frame is drawn whatever it looks like.
    pub fn forget(&mut self) {
        self.shown = None;
    }

    /// Uploads pending glyphs and thumbnails and draws `instances` over `clear`, unless that is what the
    /// window shows. What `instances` holds afterwards is only room for the next frame's.
    pub fn render(
        &mut self,
        instances: &mut Vec<Instance>,
        glyphs: &mut Vec<Upload>,
        images: &mut Vec<Upload>,
        scale: f32,
        clear: [f32; 4],
    ) -> Frame {
        if self.is_lost() || self.hidden {
            return Frame::Skipped;
        }
        if std::mem::take(&mut self.resized)
            && let Some(error) = configure(&self.surface, &self.device, &self.config)
        {
            // Refused for this size: the next frame tries again.
            crate::log::error(format!("cannot set up the window surface: {error}"));
            self.resized = true;
            return Frame::Skipped;
        }
        if glyphs.is_empty()
            && images.is_empty()
            && self.shown.as_ref().is_some_and(|it| it.is(instances, scale, clear))
        {
            return Frame::Same;
        }
        self.draw.upload(&self.device, &self.queue, glyphs, images);
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                // Draw this one, and set the surface up again for the next: not while it is out.
                self.resized = true;
                frame
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                // Once at once; a second time in a row it waits like a skipped frame.
                return if std::mem::replace(&mut self.retried, true) { Frame::Skipped } else { Frame::Retry };
            }
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => {
                return Frame::Skipped;
            }
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let size = (self.config.width, self.config.height);
        let commands = self.draw.encode(&self.device, &self.queue, (&view, size), instances, scale, clear);
        self.queue.submit([commands]);
        self.queue.present(frame);
        self.retried = false;
        if self.keeps && !self.resized {
            let room = self.shown.take().map_or_else(Vec::new, |last| last.instances);
            let instances = std::mem::replace(instances, room);
            self.shown = Some(Shown { instances, scale, clear, at: Instant::now() });
        }
        Frame::Drawn
    }

    /// Draws `instances` over nothing into a picture of `size` pixels that is not the window's, and gives
    /// its pixels back: blue, green, red and alpha, each colour multiplied by its alpha, row by row from the
    /// top. For what the app shows outside its window. `None` when there is no GPU to draw with, or it draws
    /// in a format this cannot read.
    pub fn draw_aside(
        &mut self,
        size: (u32, u32),
        instances: &[Instance],
        glyphs: &mut Vec<Upload>,
        images: &mut Vec<Upload>,
        scale: f32,
    ) -> Option<Vec<u8>> {
        if self.is_lost() || size.0 == 0 || size.1 == 0 {
            return None;
        }
        let format = self.config.format;
        let swap = match format {
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => false,
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => true,
            _ => return None,
        };
        self.draw.upload(&self.device, &self.queue, glyphs, images);
        let aside = match self.aside.take() {
            Some(aside) if aside.size == size => aside,
            _ => Aside::new(&self.device, format, size),
        };
        let mut pixels = aside.drawn(&mut self.draw, &self.device, &self.queue, instances, scale, [0.0; 4]);
        self.aside = Some(aside);
        if swap && let Some(pixels) = &mut pixels {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        pixels
    }
}

/// A picture beside the window's: what is drawn into, and what its pixels are read back through.
struct Aside {
    size: (u32, u32),
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    buffer: wgpu::Buffer,
    /// Bytes from one row to the next in the buffer: rows are copied out padded to what copies need.
    row: u32,
}

impl Aside {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, size: (u32, u32)) -> Self {
        let (width, height) = size;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("aside"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("aside"),
            size: u64::from(row * height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self { size, texture, view, buffer, row }
    }

    /// Draws `instances` over `clear` and waits for the pixels, in the texture's own order of colours.
    fn drawn(
        &self,
        draw: &mut Draw,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instances: &[Instance],
        scale: f32,
        clear: [f32; 4],
    ) -> Option<Vec<u8>> {
        let (width, height) = self.size;
        let drawn = draw.encode(device, queue, (&self.view, self.size), instances, scale, clear);
        let mut copy = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("aside") });
        copy.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(self.row), rows_per_image: None },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        queue.submit([drawn, copy.finish()]);
        self.buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let pixels = {
            let mapped = self.buffer.slice(..).get_mapped_range().ok()?;
            mapped.chunks(self.row as usize).flat_map(|line| &line[..(width * 4) as usize]).copied().collect()
        };
        self.buffer.unmap();
        Some(pixels)
    }
}

/// The surface of `window` and the GPU to draw on it with. Every backend that is asked loads a driver of its
/// own, which is most of what starting the app takes: Vulkan, which is drawn through wherever it is there, is
/// asked alone, and the others only where it has no GPU for the window. `WGPU_BACKEND` names others.
async fn find(
    window: &Arc<Window>,
    display: &winit::event_loop::OwnedDisplayHandle,
) -> Result<(wgpu::Surface<'static>, wgpu::Adapter), GpuError> {
    let ask = async |backends| {
        let mut wanted = wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(display.clone()));
        wanted.backends = backends;
        let instance = wgpu::Instance::new(wanted);
        let surface = instance.create_surface(Arc::clone(window)).map_err(GpuError::Surface)?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(GpuError::Adapter)?;
        Ok((surface, adapter))
    };
    let wanted = wgpu::Backends::from_env().unwrap_or_default();
    let first = wanted & wgpu::Backends::VULKAN & wgpu::Instance::enabled_backend_features();
    if !first.is_empty()
        && let Ok(found) = ask(first).await
        // Drawn by the processor is the last resort: another backend may know the GPU.
        && found.1.get_info().device_type != wgpu::DeviceType::Cpu
    {
        return Ok(found);
    }
    ask(wanted).await
}

/// Sets `surface` up for `device` with `config`, and gives the driver's
/// refusal, if any, rather than leaving it to the uncaptured-error handler.
fn configure(
    surface: &wgpu::Surface,
    device: &wgpu::Device,
    config: &wgpu::SurfaceConfiguration,
) -> Option<wgpu::Error> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    surface.configure(device, config);
    crate::app::block_on(scope.pop())
}

impl Draw {
    /// Builds the pipeline for targets of `format`.
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ui"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let square = (ATLAS_SIZE, ATLAS_SIZE);
        let atlas = texture(device, "glyph atlas", square, 1, wgpu::TextureFormat::R8Unorm);
        // Unorm, not sRGB: texels are sRGB values like every other colour here.
        let images = texture(device, "image atlas", square, 1, PICTURES);
        // Glyph quads land exactly on texels, so filtering never blends
        // neighbours; linear only smooths float rounding error.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("atlas"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ui"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ui"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ui"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attributes,
                })],
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let instances = Self::instance_buffer(device, 1024);
        let binds = Binds {
            layout,
            globals: globals.clone(),
            atlas: atlas.create_view(&wgpu::TextureViewDescriptor::default()),
            images: images.create_view(&wgpu::TextureViewDescriptor::default()),
            sampler,
        };
        // No picture is open: the least there can be.
        let bind_group = binds.with(device, &texture(device, "opened picture", (1, 1), 1, PICTURES));
        let linear_output = format.has_srgb_suffix();
        Self { pipeline, bind_group, globals, atlas, images, binds, instances, linear_output }
    }

    fn instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instances"),
            size: (capacity * size_of::<Instance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Gives the opened picture a texture of its own, of the size it has, in the place of the last one's.
    fn open(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, picture: &Upload) {
        let levels = crate::image::levels(picture.w, picture.h);
        let opened = texture(device, "opened picture", (picture.w, picture.h), levels, PICTURES);
        let mut rest = picture.data.as_slice();
        for level in 0..levels {
            let (width, height) = ((picture.w >> level).max(1), (picture.h >> level).max(1));
            let Some((pixels, smaller)) = rest.split_at_checked(width as usize * height as usize * 4) else { break };
            rest = smaller;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &opened,
                    mip_level: level,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                pixels,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: None },
                wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            );
        }
        self.bind_group = self.binds.with(device, &opened);
    }

    /// Copies pending glyphs and thumbnails into the atlases, and an opened picture into its own texture.
    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        glyphs: &mut Vec<Upload>,
        images: &mut Vec<Upload>,
    ) {
        for picture in images.extract_if(.., |upload| upload.alone) {
            self.open(device, queue, &picture);
        }
        for (texture, bytes_per_texel, uploads) in [(&self.atlas, 1, glyphs), (&self.images, 4, images)] {
            for upload in uploads.drain(..) {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: upload.x, y: upload.y, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &upload.data,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(upload.w * bytes_per_texel),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d { width: upload.w, height: upload.h, depth_or_array_layers: 1 },
                );
            }
        }
    }

    /// Records drawing `instances` over `clear` into `target` (a view and
    /// its size in pixels), for the caller to submit.
    fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        (view, (width, height)): (&wgpu::TextureView, (u32, u32)),
        instances: &[Instance],
        scale: f32,
        clear: [f32; 4],
    ) -> wgpu::CommandBuffer {
        let globals = Globals {
            viewport: [width as f32, height as f32],
            scale,
            linear_output: if self.linear_output { 1.0 } else { 0.0 },
            atlas_size: [ATLAS_SIZE as f32; 2],
            pad: [0.0; 2],
        };
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));

        let bytes = bytemuck::cast_slice::<Instance, u8>(instances);
        if bytes.len() as u64 > self.instances.size() {
            self.instances = Self::instance_buffer(device, instances.len().next_power_of_two());
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.instances, 0, bytes);
        }

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("ui") });
        {
            let [r, g, b, a] = clear.map(f64::from);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(if self.linear_output {
                            wgpu::Color { r: srgb_to_linear(r), g: srgb_to_linear(g), b: srgb_to_linear(b), a }
                        } else {
                            wgpu::Color { r, g, b, a }
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if !instances.is_empty() {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, self.instances.slice(..bytes.len() as u64));
                pass.draw(0..4, 0..instances.len() as u32);
            }
        }
        encoder.finish()
    }
}

/// Draws frames into a texture and reads them back: snapshots of the UI
/// for tests, without a window.
#[cfg(test)]
pub struct Offscreen {
    device: wgpu::Device,
    queue: wgpu::Queue,
    draw: Draw,
}

#[cfg(test)]
impl Offscreen {
    /// The format frames are drawn in: sRGB values blended as they are,
    /// like the window's.
    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// A device to draw with; `None` on a machine without a GPU adapter.
    pub fn new() -> Option<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = crate::app::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
        let (device, queue) = crate::app::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
        let draw = Draw::new(&device, Self::FORMAT);
        Some(Self { device, queue, draw })
    }

    /// Draws `instances` (with the atlas uploads they need) over `clear`
    /// into a `width` × `height` frame; returns its RGBA pixels, row by row.
    pub fn render(
        &mut self,
        (width, height): (u32, u32),
        instances: &[Instance],
        (glyphs, images): (&mut Vec<Upload>, &mut Vec<Upload>),
        scale: f32,
        clear: [f32; 4],
    ) -> Vec<u8> {
        self.draw.upload(&self.device, &self.queue, glyphs, images);
        let aside = Aside::new(&self.device, Self::FORMAT, (width, height));
        aside
            .drawn(&mut self.draw, &self.device, &self.queue, instances, scale, clear)
            .expect("the snapshot buffer was mapped")
    }

    /// Draws `instances` `frames` times into a texture of `size`, to measure: the time it took to hand
    /// the frames over, and the time until the GPU had finished them all.
    pub fn bench(
        &mut self,
        (width, height): (u32, u32),
        instances: &[Instance],
        (glyphs, images): (&mut Vec<Upload>, &mut Vec<Upload>),
        scale: f32,
        clear: [f32; 4],
        frames: u32,
    ) -> (std::time::Duration, std::time::Duration) {
        self.draw.upload(&self.device, &self.queue, glyphs, images);
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bench"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Self::FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        for _ in 0..20 {
            let warm = self.draw.encode(&self.device, &self.queue, (&view, (width, height)), instances, scale, clear);
            self.queue.submit([warm]);
        }
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        let start = std::time::Instant::now();
        for _ in 0..frames {
            let commands =
                self.draw.encode(&self.device, &self.queue, (&view, (width, height)), instances, scale, clear);
            self.queue.submit([commands]);
        }
        let handed = start.elapsed();
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        (handed, start.elapsed())
    }
}

fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use wgpu::naga;

    use super::{Instance, STANDS, Shown};

    /// The renderer on a real window, as the app starts it: the surface is made and set up, a frame is
    /// drawn and presented, one like it is not until it is asked for, the window takes another size and is
    /// drawn again, and the GPU objected to none of it. The snapshots draw offscreen and never touch a surface, so this is what says the app
    /// still opens after wgpu or winit changed. The window is never shown. (Windows only: a test runs
    /// off the main thread, where macOS makes no window.)
    #[cfg(windows)]
    #[test]
    #[ignore = "needs a display and a GPU: makes a window that is never shown"]
    fn a_window_that_is_never_shown_is_drawn_to() {
        use std::sync::Arc;
        use std::time::Duration;

        use winit::application::ApplicationHandler;
        use winit::dpi::PhysicalSize;
        use winit::event::WindowEvent;
        use winit::event_loop::{ActiveEventLoop, EventLoop};
        use winit::platform::pump_events::EventLoopExtPumpEvents as _;
        use winit::platform::windows::EventLoopBuilderExtWindows as _;
        use winit::window::{Window, WindowId};

        use super::{Frame, Renderer};
        use crate::app::block_on;

        /// What became of the frames drawn, once the window was there.
        struct Probe(Option<Vec<Frame>>);
        impl ApplicationHandler for Probe {
            fn resumed(&mut self, event_loop: &ActiveEventLoop) {
                if self.0.is_some() {
                    return;
                }
                let attributes =
                    Window::default_attributes().with_visible(false).with_inner_size(PhysicalSize::new(640, 400));
                let window = Arc::new(event_loop.create_window(attributes).expect("a window"));
                let display = event_loop.owned_display_handle();
                let mut renderer = block_on(Renderer::new(Arc::clone(&window), display)).expect("a renderer");
                let scope = renderer.device.push_error_scope(wgpu::ErrorFilter::Validation);
                let mut frames = Vec::new();
                let mut draw = |renderer: &mut Renderer| loop {
                    let frame =
                        renderer.render(&mut Vec::new(), &mut Vec::new(), &mut Vec::new(), 1.0, [0.1, 0.1, 0.1, 1.0]);
                    frames.push(frame);
                    if frame != Frame::Retry {
                        break;
                    }
                };
                draw(&mut renderer);
                draw(&mut renderer);
                renderer.forget();
                draw(&mut renderer);
                let size =
                    window.request_inner_size(PhysicalSize::new(900, 560)).unwrap_or_else(|| window.inner_size());
                renderer.resize(size.width, size.height);
                draw(&mut renderer);
                let objected = block_on(scope.pop());
                assert!(objected.is_none(), "the GPU objected: {objected:?}");
                assert!(!renderer.is_lost(), "the device was lost");
                self.0 = Some(frames);
            }

            fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
        }

        let mut event_loop = EventLoop::builder().with_any_thread(true).build().expect("an event loop");
        let mut probe = Probe(None);
        for _ in 0..50 {
            let _ = event_loop.pump_app_events(Some(Duration::from_millis(20)), &mut probe);
            if probe.0.is_some() {
                break;
            }
        }
        let frames = probe.0.expect("the window was made");
        assert_eq!(
            frames,
            [Frame::Drawn, Frame::Same, Frame::Drawn, Frame::Drawn],
            "the first, one like it, one asked for all the same, and one of another size"
        );
    }

    #[test]
    fn only_a_frame_that_would_look_the_same_is_left_out() {
        let quad = |x: f32| Instance { rect: [x, 0.0, 9.0, 9.0], ..Instance::default() };
        let mut shown = Shown { instances: vec![quad(1.0)], scale: 1.0, clear: [0.0; 4], at: Instant::now() };
        assert!(shown.is(&[quad(1.0)], 1.0, [0.0; 4]));
        assert!(!shown.is(&[quad(1.5)], 1.0, [0.0; 4]), "half a pixel on");
        assert!(!shown.is(&[quad(1.0), quad(1.0)], 1.0, [0.0; 4]), "one more");
        assert!(!shown.is(&[quad(1.0)], 1.25, [0.0; 4]), "zoomed");
        assert!(!shown.is(&[quad(1.0)], 1.0, [0.1, 0.0, 0.0, 0.0]), "another theme's ground");
        shown.at = Instant::now().checked_sub(STANDS).expect("a second since the computer started");
        assert!(!shown.is(&[quad(1.0)], 1.0, [0.0; 4]), "not for good");
    }

    #[test]
    fn shader_compiles() {
        let module = naga::front::wgsl::parse_str(include_str!("shader.wgsl"))
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(include_str!("shader.wgsl"))));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{e:?}"));
    }
}
