//! 逐行离屏模糊渲染器
//!
//! 真实的歌词模糊不应该直接在 SDF 边缘上做 softening，
//! 而应该把每一行歌词先渲染到独立纹理，再对该纹理做 blur，最后再合成回主目标。

use bytemuck::{Pod, Zeroable};
use iced::wgpu;
use iced::wgpu::util::DeviceExt;
use iced::wgpu::{Device, TextureFormat};

use super::geometry::MAX_VISIBLE_LINES;
use super::vertex::{GlobalUniform, LineUniform};

pub const GLOW_TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const GLOW_DOWNSAMPLE_FACTOR: f32 = 1.0;

struct BlurPassInput<'a> {
    device: &'a Device,
    layout: &'a wgpu::BindGroupLayout,
    sampler: &'a wgpu::Sampler,
    source_view: &'a wgpu::TextureView,
    texture_size: [u32; 2],
    direction: [f32; 2],
    radius: f32,
    label: &'a str,
}

struct BlurPassResourcesInput<'a> {
    device: &'a Device,
    layout: &'a wgpu::BindGroupLayout,
    sampler: &'a wgpu::Sampler,
    source_view: &'a wgpu::TextureView,
    scratch_view: Option<&'a wgpu::TextureView>,
    texture_size: [u32; 2],
    radius: f32,
    label_prefix: &'a str,
}

pub(super) struct PreparedRenderInput<'a> {
    pub encoder: &'a mut wgpu::CommandEncoder,
    pub target: &'a wgpu::TextureView,
    pub clip_bounds: &'a iced::Rectangle<u32>,
    pub text_pipeline: &'a wgpu::RenderPipeline,
    pub glow_pipeline: &'a wgpu::RenderPipeline,
    pub vertex_buffer: &'a wgpu::Buffer,
    pub index_buffer: &'a wgpu::Buffer,
}

pub(super) struct LinePreparationInput<'a> {
    pub device: &'a Device,
    pub queue: &'a wgpu::Queue,
    pub lyrics_bind_group_layout: &'a wgpu::BindGroupLayout,
    pub atlas_view: &'a wgpu::TextureView,
    pub lines: &'a [LineRenderInfo],
    pub globals: &'a GlobalUniform,
    pub line_uniforms: &'a [LineUniform],
}

fn lyrics_plus_lighter_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

/// 单行渲染纹理
struct LineTexture {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
    in_use: bool,
}

impl LineTexture {
    fn new(device: &Device, width: u32, height: u32, format: TextureFormat, label: &str) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            _texture: texture,
            view,
            width,
            height,
            in_use: false,
        }
    }

    fn matches_size(&self, width: u32, height: u32) -> bool {
        self.width == width && self.height == height
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StaticPhase {
    Before,
    After,
}

#[derive(Debug, Clone)]
pub(super) struct LineRenderInfo {
    pub line_index: usize,
    pub blur_level: f32,
    pub glow_blur_level: f32,
    pub glow_bounds: Option<GlowBounds>,
    pub y_position: f32,
    pub height: f32,
    pub source: usize,
    pub revision: u64,
    pub phase: Option<StaticPhase>,
    pub coverage: [f32; 2],
    pub vertical_coverage: Option<[f32; 2]>,
    pub glyph_range: (u32, u32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlowBounds {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct BlurPassUniform {
    texture_size_and_direction: [f32; 4],
    radius_and_padding: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
struct LineCompositeUniform {
    target_size: [f32; 2],
    dest_origin: [f32; 2],
    dest_size: [f32; 2],
}

#[derive(Clone, Copy, PartialEq)]
enum RasterPhase {
    Static(StaticPhase),
    Timed(f32),
}

#[derive(Clone, Copy, PartialEq)]
struct RasterKey {
    revision: u64,
    source: usize,
    glyph_count: u32,
    phase: RasterPhase,
    glow: Option<(GlowBounds, f32)>,
    width: f32,
    font_size: f32,
    word_fade_width: f32,
    blur: f32,
    uniform: LineUniform,
}

impl LineRenderInfo {
    fn text_size(&self, width: u32) -> (u32, u32) {
        (
            width,
            (self.height + self.margin() * 2.0).max(1.0).ceil() as u32,
        )
    }

    fn margin(&self) -> f32 {
        (self.blur_level.max(0.0) * 3.0 + 6.0).ceil()
    }

    fn raster_key(&self, globals: &GlobalUniform, uniform: LineUniform) -> RasterKey {
        let phase = match self.phase {
            Some(phase) if self.glow_bounds.is_none() && uniform.is_active == 0 => {
                RasterPhase::Static(phase)
            }
            _ => RasterPhase::Timed(globals.current_time_ms),
        };
        RasterKey {
            revision: self.revision,
            source: self.source,
            glyph_count: self.glyph_range.1,
            phase,
            glow: self
                .glow_bounds
                .map(|bounds| (bounds, self.glow_blur_level)),
            width: globals.bounds_size[0],
            font_size: globals.font_size,
            word_fade_width: globals.word_fade_width,
            blur: self.blur_level,
            uniform,
        }
    }

    fn blur_region(&self, size: (u32, u32), vertical: bool) -> (u32, u32, u32, u32) {
        let margin = self.margin();
        let left = (self.coverage[0] - margin).floor().max(0.0) as u32;
        let right = ((self.coverage[1] + margin).ceil() as u32).min(size.0);
        if left >= right {
            return (0, 0, size.0, size.1);
        }
        if let Some([first, last]) = self.vertical_coverage {
            let padding = if vertical { margin } else { 2.0 };
            let top = (first + margin - padding).floor().max(0.0) as u32;
            let bottom = ((last + margin + padding).ceil() as u32).min(size.1);
            if top < bottom {
                return (left, top, right - left, bottom - top);
            }
        }
        (left, 0, right - left, size.1)
    }
}

struct PreparedLine {
    key: RasterKey,
    rendered: bool,
    composite: LineCompositeUniform,
    info: LineRenderInfo,
    texture_size: (u32, u32),
    source_texture: usize,
    scratch_texture: Option<usize>,
    text_global_buffer: wgpu::Buffer,
    text_line_buffer: wgpu::Buffer,
    text_bind_group: wgpu::BindGroup,
    blur_horizontal_uniform: Option<wgpu::Buffer>,
    blur_horizontal_bind_group: Option<wgpu::BindGroup>,
    blur_vertical_uniform: Option<wgpu::Buffer>,
    blur_vertical_bind_group: Option<wgpu::BindGroup>,
    composite_bind_group: wgpu::BindGroup,
    glow: Option<PreparedGlow>,
}

impl PreparedLine {
    fn intersects(&self, clip: &iced::Rectangle<u32>) -> bool {
        let visible = |layer: &LineCompositeUniform| {
            let top = layer.dest_origin[1];
            top < clip.y.saturating_add(clip.height) as f32
                && top + layer.dest_size[1] > clip.y as f32
        };
        visible(&self.composite)
            || self
                .glow
                .as_ref()
                .is_some_and(|glow| visible(&glow.composite))
    }
}

struct GlowLayout {
    bounds: GlowBounds,
    padding: f32,
    full_size: (u32, u32),
    blur_size: (u32, u32),
}

impl GlowLayout {
    fn for_line(line: &LineRenderInfo) -> Option<Self> {
        let bounds = line.glow_bounds.filter(|_| line.glow_blur_level >= 0.5)?;
        let padding = (line.glow_blur_level * 3.0 + 6.0).ceil();
        let padded = |size: f32| (size + padding * 2.0).max(1.0).ceil() as u32;
        let full_size = (padded(bounds.width), padded(bounds.height));
        let downsample = |size: u32| (size as f32 * GLOW_DOWNSAMPLE_FACTOR).ceil().max(1.0) as u32;
        Some(Self {
            bounds,
            padding,
            full_size,
            blur_size: (downsample(full_size.0), downsample(full_size.1)),
        })
    }

    fn uniforms(
        &self,
        globals: &GlobalUniform,
        mut uniform: LineUniform,
    ) -> (GlobalUniform, LineUniform, LineCompositeUniform) {
        let size = [self.full_size.0 as f32, self.full_size.1 as f32];
        let local = GlobalUniform {
            viewport_size: size,
            bounds_offset: [self.padding - self.bounds.left, 0.0],
            bounds_size: size,
            ..*globals
        };
        let composite = LineCompositeUniform {
            target_size: globals.viewport_size,
            dest_origin: [
                globals.bounds_offset[0] + self.bounds.left - self.padding,
                globals.bounds_offset[1] + uniform.y_position + self.bounds.top - self.padding,
            ],
            dest_size: size,
        };
        uniform.y_position = self.padding - self.bounds.top;
        uniform.blur = 0.0;
        (local, uniform, composite)
    }
}

impl PreparedGlow {
    fn update(
        &mut self,
        queue: &wgpu::Queue,
        layout: &GlowLayout,
        globals: &GlobalUniform,
        uniform: LineUniform,
        radius: f32,
        reuse_raster: bool,
    ) {
        let (local, uniform, composite) = layout.uniforms(globals, uniform);
        self.composite = composite;
        if reuse_raster {
            return;
        }
        queue.write_buffer(&self.global_buffer, 0, bytemuck::bytes_of(&local));
        if self.uniform != uniform {
            queue.write_buffer(&self.line_buffer, 0, bytemuck::bytes_of(&uniform));
            self.uniform = uniform;
        }
        if self.radius == radius {
            return;
        }
        self.radius = radius;
        for (buffer, size, direction, radius) in [
            (&self.first_blur_uniform, self.full_size, [1.0, 0.0], radius),
            (
                &self.second_blur_uniform,
                self.blur_size,
                [0.0, 1.0],
                radius * GLOW_DOWNSAMPLE_FACTOR,
            ),
        ] {
            let blur = BlurPassUniform {
                texture_size_and_direction: [
                    size.0 as f32,
                    size.1 as f32,
                    direction[0],
                    direction[1],
                ],
                radius_and_padding: [radius, 0.0, 0.0, 0.0],
            };
            queue.write_buffer(buffer, 0, bytemuck::bytes_of(&blur));
        }
    }
}

struct PreparedGlow {
    uniform: LineUniform,
    composite: LineCompositeUniform,
    radius: f32,
    mask_texture: usize,
    blur_texture_a: usize,
    blur_texture_b: usize,
    full_size: (u32, u32),
    blur_size: (u32, u32),
    global_buffer: wgpu::Buffer,
    line_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    first_blur_uniform: wgpu::Buffer,
    first_blur_bind_group: wgpu::BindGroup,
    second_blur_uniform: wgpu::Buffer,
    second_blur_bind_group: wgpu::BindGroup,
    composite_bind_group: wgpu::BindGroup,
}

/// 逐行模糊渲染器
pub struct PerLineBlurRenderer {
    texture_pool: Vec<LineTexture>,
    scratch_pool: Vec<LineTexture>,
    #[cfg(test)]
    pub(super) dedicated_scratch: bool,
    glow_texture_pool: Vec<LineTexture>,
    blur_pipeline: wgpu::RenderPipeline,
    glow_blur_pipeline: wgpu::RenderPipeline,
    blur_bind_group_layout: wgpu::BindGroupLayout,
    composite_pipeline: wgpu::RenderPipeline,
    composite_bind_group_layout: wgpu::BindGroupLayout,
    composite_buffer: wgpu::Buffer,
    transforms: Vec<[LineCompositeUniform; 2]>,
    sampler: wgpu::Sampler,
    format: TextureFormat,
    prepared_lines: Vec<PreparedLine>,
    spare_lines: Vec<PreparedLine>,
}

impl PerLineBlurRenderer {
    #[cfg(test)]
    pub(super) fn reusable_count(&self) -> usize {
        self.prepared_lines
            .iter()
            .filter(|line| line.rendered)
            .count()
    }

    pub fn new(device: &Device, format: TextureFormat) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Per-Line Blur Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let blur_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Per-Line Blur Bind Group Layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            multisampled: false,
                            view_dimension: wgpu::TextureViewDimension::D2,
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });

        let blur_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Per-Line Blur Pipeline Layout"),
            bind_group_layouts: &[Some(&blur_bind_group_layout)],
            immediate_size: 0,
        });

        let blur_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Per-Line Blur Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/line_blur.wgsl").into()),
        });

        let blur_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Per-Line Blur Pipeline"),
            layout: Some(&blur_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &blur_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &blur_shader,
                entry_point: Some("fs_text"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let glow_blur_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Per-Line Glow Blur Pipeline"),
            layout: Some(&blur_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &blur_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &blur_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: GLOW_TEXTURE_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let composite_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Per-Line Composite Bind Group Layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            multisampled: false,
                            view_dimension: wgpu::TextureViewDimension::D2,
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::VERTEX,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });

        let transforms = vec![[LineCompositeUniform::zeroed(); 2]; MAX_VISIBLE_LINES];
        let composite_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lyrics composite transforms"),
            size: std::mem::size_of_val(transforms.as_slice()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let composite_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Per-Line Composite Pipeline Layout"),
                bind_group_layouts: &[Some(&composite_bind_group_layout)],
                immediate_size: 0,
            });

        let composite_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Per-Line Composite Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/layer_composite.wgsl").into()),
        });

        let composite_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Per-Line Composite Pipeline"),
            layout: Some(&composite_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &composite_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &composite_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    // Line textures stay in premultiplied space, but the final composite back
                    // to the lyrics layer uses additive color to approximate plus-lighter.
                    blend: Some(lyrics_plus_lighter_blend()),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        Self {
            texture_pool: Vec::new(),
            scratch_pool: Vec::new(),
            #[cfg(test)]
            dedicated_scratch: false,
            glow_texture_pool: Vec::new(),
            blur_pipeline,
            glow_blur_pipeline,
            blur_bind_group_layout,
            composite_pipeline,
            composite_bind_group_layout,
            composite_buffer,
            transforms,
            sampler,
            format,
            prepared_lines: Vec::new(),
            spare_lines: Vec::new(),
        }
    }

    fn acquire_scratch(&mut self, device: &Device, width: u32, height: u32) -> usize {
        let shared = self
            .scratch_pool
            .iter()
            .position(|texture| texture.in_use && texture.matches_size(width, height));
        #[cfg(test)]
        let shared = shared.filter(|_| !self.dedicated_scratch);
        shared.unwrap_or_else(|| {
            Self::acquire_texture(
                &mut self.scratch_pool,
                device,
                width,
                height,
                self.format,
                "Shared Line Blur Scratch",
            )
        })
    }

    fn acquire_texture(
        pool: &mut Vec<LineTexture>,
        device: &Device,
        width: u32,
        height: u32,
        format: TextureFormat,
        label_prefix: &str,
    ) -> usize {
        for (i, tex) in pool.iter_mut().enumerate() {
            if !tex.in_use && tex.matches_size(width, height) {
                tex.in_use = true;
                return i;
            }
        }

        for (i, tex) in pool.iter_mut().enumerate() {
            if !tex.in_use {
                *tex = LineTexture::new(
                    device,
                    width,
                    height,
                    format,
                    &format!("{} {}", label_prefix, i),
                );
                tex.in_use = true;
                return i;
            }
        }

        let idx = pool.len();
        let mut tex = LineTexture::new(
            device,
            width,
            height,
            format,
            &format!("{} {}", label_prefix, idx),
        );
        tex.in_use = true;
        pool.push(tex);
        idx
    }

    fn texture_view_from_pool(pool: &[LineTexture], index: usize) -> Option<&wgpu::TextureView> {
        pool.get(index).map(|texture| &texture.view)
    }

    fn texture_view(&self, index: usize) -> Option<&wgpu::TextureView> {
        Self::texture_view_from_pool(&self.texture_pool, index)
    }

    fn glow_texture_view(&self, index: usize) -> Option<&wgpu::TextureView> {
        Self::texture_view_from_pool(&self.glow_texture_pool, index)
    }

    fn release_pool_textures(pool: &mut Vec<LineTexture>) {
        for tex in pool {
            tex.in_use = false;
        }
    }

    fn release_all_textures(&mut self) {
        Self::release_pool_textures(&mut self.texture_pool);
        Self::release_pool_textures(&mut self.scratch_pool);
        Self::release_pool_textures(&mut self.glow_texture_pool);
    }

    pub fn clear_prepared(&mut self) {
        self.prepared_lines.clear();
        self.release_all_textures();
    }

    fn create_blur_pass_bind_group(input: BlurPassInput<'_>) -> (wgpu::Buffer, wgpu::BindGroup) {
        let BlurPassInput {
            device,
            layout,
            sampler,
            source_view,
            texture_size: [texture_width, texture_height],
            direction,
            radius,
            label,
        } = input;
        let uniform = BlurPassUniform {
            texture_size_and_direction: [
                texture_width as f32,
                texture_height as f32,
                direction[0],
                direction[1],
            ],
            radius_and_padding: [radius, 0.0, 0.0, 0.0],
        };
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: buffer.as_entire_binding(),
                },
            ],
        });
        (buffer, bind_group)
    }

    fn create_blur_pass_resources(
        input: BlurPassResourcesInput<'_>,
    ) -> (
        Option<wgpu::Buffer>,
        Option<wgpu::BindGroup>,
        Option<wgpu::Buffer>,
        Option<wgpu::BindGroup>,
    ) {
        let BlurPassResourcesInput {
            device,
            layout,
            sampler,
            source_view,
            scratch_view,
            texture_size,
            radius,
            label_prefix,
        } = input;
        let Some(scratch_view) = scratch_view else {
            return (None, None, None, None);
        };

        let (horizontal_buffer, horizontal_bind_group) =
            Self::create_blur_pass_bind_group(BlurPassInput {
                device,
                layout,
                sampler,
                source_view,
                texture_size,
                direction: [1.0, 0.0],
                radius,
                label: &format!("{label_prefix} Blur Horizontal Bind Group"),
            });

        let (vertical_buffer, vertical_bind_group) =
            Self::create_blur_pass_bind_group(BlurPassInput {
                device,
                layout,
                sampler,
                source_view: scratch_view,
                texture_size,
                direction: [0.0, 1.0],
                radius,
                label: &format!("{label_prefix} Blur Vertical Bind Group"),
            });

        (
            Some(horizontal_buffer),
            Some(horizontal_bind_group),
            Some(vertical_buffer),
            Some(vertical_bind_group),
        )
    }

    fn glyph_bindings(
        &self,
        device: &Device,
        layout: &wgpu::BindGroupLayout,
        atlas: &wgpu::TextureView,
        globals: &GlobalUniform,
        uniform: &LineUniform,
    ) -> (wgpu::Buffer, wgpu::Buffer, wgpu::BindGroup) {
        let global_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Lyrics layer globals"),
            contents: bytemuck::bytes_of(globals),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let line_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Lyrics layer style"),
            contents: bytemuck::bytes_of(uniform),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Lyrics layer glyphs"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: global_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: line_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(atlas),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        (global_buffer, line_buffer, group)
    }

    fn composite_bindings(&self, device: &Device, view: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Lyrics composite layer"),
            layout: &self.composite_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.composite_buffer.as_entire_binding(),
                },
            ],
        })
    }

    fn upload_transforms(&mut self, queue: &wgpu::Queue) {
        let mut end = 0;
        for line in &self.prepared_lines {
            let slot = line.info.line_index;
            let glow = line
                .glow
                .as_ref()
                .map_or_else(LineCompositeUniform::zeroed, |layer| layer.composite);
            let pair = [line.composite, glow];
            if self.transforms[slot] != pair {
                self.transforms[slot] = pair;
                end = end.max(slot + 1);
            }
        }
        if end > 0 {
            queue.write_buffer(
                &self.composite_buffer,
                0,
                bytemuck::cast_slice(&self.transforms[..end]),
            );
        }
    }

    pub(super) fn prepare_lines(&mut self, input: LinePreparationInput<'_>) {
        let LinePreparationInput {
            device,
            queue,
            lyrics_bind_group_layout,
            atlas_view,
            lines,
            globals,
            line_uniforms,
        } = input;
        let mut reusable = std::mem::replace(
            &mut self.prepared_lines,
            std::mem::take(&mut self.spare_lines),
        );
        self.release_all_textures();
        let line_texture_width = globals.bounds_size[0].max(1.0).ceil() as u32;
        // Reserve all reusable textures before any acquisition can replace a
        // pool slot. Each retained binding must still point at its owned view.
        reusable.retain(|prepared| {
            let Ok(slot) = lines.binary_search_by_key(&prepared.info.source, |line| line.source)
            else {
                return false;
            };
            let line = &lines[slot];
            let compatible = line.glyph_range.1 > 0
                && line.line_index < line_uniforms.len()
                && prepared.texture_size == line.text_size(line_texture_width)
                && prepared.blur_horizontal_uniform.is_some() == (line.blur_level >= 0.5)
                && prepared.glow.as_ref().map(|glow| glow.full_size)
                    == GlowLayout::for_line(line).map(|layout| layout.full_size);
            if compatible {
                if let Some(glow) = &prepared.glow {
                    for slot in [glow.mask_texture, glow.blur_texture_a, glow.blur_texture_b] {
                        self.glow_texture_pool[slot].in_use = true;
                    }
                }
                self.texture_pool[prepared.source_texture].in_use = true;
                if let Some(slot) = prepared.scratch_texture {
                    self.scratch_pool[slot].in_use = true;
                }
            }
            compatible
        });
        for line in lines {
            if line.glyph_range.1 == 0 || line.line_index >= line_uniforms.len() {
                continue;
            }

            let text_blur_margin = line.margin();
            let (_, line_texture_height) = line.text_size(line_texture_width);
            let glow_layout = GlowLayout::for_line(line);
            let mut uniform = line_uniforms[line.line_index];
            uniform.y_position = text_blur_margin;
            uniform.blur = 0.0;
            let key = line.raster_key(globals, uniform);
            let local_globals = GlobalUniform {
                viewport_size: [globals.bounds_size[0], line_texture_height as f32],
                bounds_offset: [0.0, 0.0],
                bounds_size: [globals.bounds_size[0], line_texture_height as f32],
                ..*globals
            };
            let composite_uniform = LineCompositeUniform {
                target_size: globals.viewport_size,
                dest_origin: [
                    globals.bounds_offset[0],
                    globals.bounds_offset[1] + line.y_position - text_blur_margin,
                ],
                dest_size: local_globals.viewport_size,
            };
            if let Some(index) = reusable
                .iter()
                .position(|prepared| prepared.info.source == line.source)
            {
                let mut prepared = reusable.swap_remove(index);
                prepared.composite = composite_uniform;
                prepared.info = line.clone();
                let reuse_raster = prepared.rendered && prepared.key == key;
                if let (Some(glow), Some(layout)) = (&mut prepared.glow, &glow_layout) {
                    glow.update(
                        queue,
                        layout,
                        globals,
                        line_uniforms[line.line_index],
                        line.glow_blur_level,
                        reuse_raster,
                    );
                }
                if reuse_raster {
                    self.prepared_lines.push(prepared);
                    continue;
                }
                let previous = prepared.key;
                prepared.key = key;
                prepared.rendered = false;
                queue.write_buffer(
                    &prepared.text_global_buffer,
                    0,
                    bytemuck::bytes_of(&local_globals),
                );
                if previous.uniform != uniform {
                    queue.write_buffer(&prepared.text_line_buffer, 0, bytemuck::bytes_of(&uniform));
                }
                if previous.blur == key.blur {
                    self.prepared_lines.push(prepared);
                    continue;
                }
                for (buffer, direction) in [
                    (&prepared.blur_horizontal_uniform, [1.0, 0.0]),
                    (&prepared.blur_vertical_uniform, [0.0, 1.0]),
                ] {
                    if let Some(buffer) = buffer {
                        let uniform = BlurPassUniform {
                            texture_size_and_direction: [
                                line_texture_width as f32,
                                line_texture_height as f32,
                                direction[0],
                                direction[1],
                            ],
                            radius_and_padding: [line.blur_level, 0.0, 0.0, 0.0],
                        };
                        queue.write_buffer(buffer, 0, bytemuck::bytes_of(&uniform));
                    }
                }
                self.prepared_lines.push(prepared);
                continue;
            }
            let source_texture = Self::acquire_texture(
                &mut self.texture_pool,
                device,
                line_texture_width,
                line_texture_height,
                self.format,
                "Per-Line Source Texture",
            );
            let scratch_texture = (line.blur_level >= 0.5)
                .then(|| self.acquire_scratch(device, line_texture_width, line_texture_height));

            let glow_setup = glow_layout.map(|layout| {
                let (full_width, full_height) = layout.full_size;
                let (blur_width, blur_height) = layout.blur_size;
                let mask_texture = Self::acquire_texture(
                    &mut self.glow_texture_pool,
                    device,
                    full_width,
                    full_height,
                    GLOW_TEXTURE_FORMAT,
                    "Per-Line Glow Mask Texture",
                );
                let blur_texture_a = Self::acquire_texture(
                    &mut self.glow_texture_pool,
                    device,
                    blur_width,
                    blur_height,
                    GLOW_TEXTURE_FORMAT,
                    "Per-Line Glow Blur Texture A",
                );
                let blur_texture_b = Self::acquire_texture(
                    &mut self.glow_texture_pool,
                    device,
                    blur_width,
                    blur_height,
                    GLOW_TEXTURE_FORMAT,
                    "Per-Line Glow Blur Texture B",
                );

                (layout, mask_texture, blur_texture_a, blur_texture_b)
            });

            let (text_global_buffer, text_line_buffer, text_bind_group) = self.glyph_bindings(
                device,
                lyrics_bind_group_layout,
                atlas_view,
                &local_globals,
                &uniform,
            );
            let source_view = match self.texture_view(source_texture) {
                Some(view) => view,
                None => continue,
            };
            let scratch_view = scratch_texture.map(|slot| &self.scratch_pool[slot].view);

            let (
                blur_horizontal_uniform,
                blur_horizontal_bind_group,
                blur_vertical_uniform,
                blur_vertical_bind_group,
            ) = Self::create_blur_pass_resources(BlurPassResourcesInput {
                device,
                layout: &self.blur_bind_group_layout,
                sampler: &self.sampler,
                source_view,
                scratch_view,
                texture_size: [line_texture_width, line_texture_height],
                radius: line.blur_level,
                label_prefix: "Per-Line Text",
            });

            let composite_bind_group = self.composite_bindings(device, source_view);
            let glow =
                glow_setup.and_then(|(layout, mask_texture, blur_texture_a, blur_texture_b)| {
                    let (full_width, full_height) = layout.full_size;
                    let (blur_width, blur_height) = layout.blur_size;
                    let mask_view = self.glow_texture_view(mask_texture)?;
                    let blur_view_a = self.glow_texture_view(blur_texture_a)?;
                    let blur_view_b = self.glow_texture_view(blur_texture_b)?;

                    let (glow_globals, glow_uniform, composite_uniform) =
                        layout.uniforms(globals, line_uniforms[line.line_index]);
                    let (global_buffer, line_buffer, bind_group) = self.glyph_bindings(
                        device,
                        lyrics_bind_group_layout,
                        atlas_view,
                        &glow_globals,
                        &glow_uniform,
                    );
                    let (first_blur_uniform, first_blur_bind_group) =
                        Self::create_blur_pass_bind_group(BlurPassInput {
                            device,
                            layout: &self.blur_bind_group_layout,
                            sampler: &self.sampler,
                            source_view: mask_view,
                            texture_size: [full_width, full_height],
                            direction: [1.0, 0.0],
                            radius: line.glow_blur_level,
                            label: "Per-Line Glow Blur Horizontal Bind Group",
                        });
                    let (second_blur_uniform, second_blur_bind_group) =
                        Self::create_blur_pass_bind_group(BlurPassInput {
                            device,
                            layout: &self.blur_bind_group_layout,
                            sampler: &self.sampler,
                            source_view: blur_view_a,
                            texture_size: [blur_width, blur_height],
                            direction: [0.0, 1.0],
                            radius: line.glow_blur_level * GLOW_DOWNSAMPLE_FACTOR,
                            label: "Per-Line Glow Blur Vertical Bind Group",
                        });

                    let composite_bind_group = self.composite_bindings(device, blur_view_b);
                    Some(PreparedGlow {
                        uniform: glow_uniform,
                        composite: composite_uniform,
                        radius: line.glow_blur_level,
                        mask_texture,
                        blur_texture_a,
                        blur_texture_b,
                        full_size: (full_width, full_height),
                        blur_size: (blur_width, blur_height),
                        global_buffer,
                        line_buffer,
                        bind_group,
                        first_blur_uniform,
                        first_blur_bind_group,
                        second_blur_uniform,
                        second_blur_bind_group,
                        composite_bind_group,
                    })
                });

            self.prepared_lines.push(PreparedLine {
                key,
                rendered: false,
                composite: composite_uniform,
                info: line.clone(),
                texture_size: (line_texture_width, line_texture_height),
                source_texture,
                scratch_texture,
                text_global_buffer,
                text_line_buffer,
                text_bind_group,
                blur_horizontal_uniform,
                blur_horizontal_bind_group,
                blur_vertical_uniform,
                blur_vertical_bind_group,
                composite_bind_group,
                glow,
            });
        }
        reusable.clear();
        self.spare_lines = reusable;
        self.upload_transforms(queue);
    }

    pub(super) fn render_prepared(&mut self, input: PreparedRenderInput<'_>) {
        let PreparedRenderInput {
            encoder,
            target,
            clip_bounds,
            text_pipeline,
            glow_pipeline,
            vertex_buffer,
            index_buffer,
        } = input;
        if self.prepared_lines.is_empty() {
            return;
        }
        self.prepared_lines.sort_by(|left, right| {
            let radius = |line: &PreparedLine| line.info.blur_level.max(line.info.glow_blur_level);
            radius(right).total_cmp(&radius(left))
        });
        for line in &mut self.prepared_lines {
            if line.rendered || !line.intersects(clip_bounds) {
                continue;
            }
            let (first, count) = line.info.glyph_range;
            let draw = |encoder: &mut wgpu::CommandEncoder,
                        view: &wgpu::TextureView,
                        pipeline: &wgpu::RenderPipeline,
                        group: &wgpu::BindGroup| {
                let mut pass = layer_pass(
                    encoder,
                    view,
                    "Lyrics glyphs",
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                );
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, group, &[]);
                pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                pass.set_index_buffer(index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..6, 0, first..first + count);
            };
            if let Some(glow) = &line.glow {
                let pool = &self.glow_texture_pool;
                draw(
                    encoder,
                    &pool[glow.mask_texture].view,
                    glow_pipeline,
                    &glow.bind_group,
                );
                let area = (0, 0, glow.blur_size.0, glow.blur_size.1);
                blur_pass(
                    encoder,
                    &pool[glow.blur_texture_a].view,
                    &self.glow_blur_pipeline,
                    &glow.first_blur_bind_group,
                    area,
                );
                blur_pass(
                    encoder,
                    &pool[glow.blur_texture_b].view,
                    &self.glow_blur_pipeline,
                    &glow.second_blur_bind_group,
                    area,
                );
            }
            let source = &self.texture_pool[line.source_texture].view;
            draw(encoder, source, text_pipeline, &line.text_bind_group);
            if let (Some(horizontal), Some(vertical), Some(scratch)) = (
                &line.blur_horizontal_bind_group,
                &line.blur_vertical_bind_group,
                line.scratch_texture,
            ) {
                let region = |vertical| {
                    #[cfg(test)]
                    if self.dedicated_scratch {
                        return (0, 0, line.texture_size.0, line.texture_size.1);
                    }
                    line.info.blur_region(line.texture_size, vertical)
                };
                blur_pass(
                    encoder,
                    &self.scratch_pool[scratch].view,
                    &self.blur_pipeline,
                    horizontal,
                    region(false),
                );
                blur_pass(encoder, source, &self.blur_pipeline, vertical, region(true));
            }
            line.rendered = true;
        }
        let mut pass = layer_pass(encoder, target, "Lyrics composite", wgpu::LoadOp::Load);
        pass.set_scissor_rect(
            clip_bounds.x,
            clip_bounds.y,
            clip_bounds.width,
            clip_bounds.height,
        );
        pass.set_pipeline(&self.composite_pipeline);
        for line in &self.prepared_lines {
            if !line.rendered || !line.intersects(clip_bounds) {
                continue;
            }
            let instance = line.info.line_index as u32 * 2;
            if let Some(glow) = &line.glow {
                pass.set_bind_group(0, &glow.composite_bind_group, &[]);
                pass.draw(0..6, instance + 1..instance + 2);
            }
            pass.set_bind_group(0, &line.composite_bind_group, &[]);
            pass.draw(0..6, instance..instance + 1);
        }
    }
}

fn layer_pass<'encoder>(
    encoder: &'encoder mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    label: &str,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'encoder> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        ..Default::default()
    })
}

fn blur_pass(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
    (left, top, width, height): (u32, u32, u32, u32),
) {
    let mut pass = layer_pass(
        encoder,
        view,
        "Lyrics blur",
        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
    );
    pass.set_scissor_rect(left, top, width, height);
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod resource_tests {
    use super::*;

    #[test]
    fn blur_region_preserves_kernel_support_and_clamps_to_texture() {
        let mut line = LineRenderInfo {
            source: 8,
            line_index: 1,
            revision: 1,
            phase: Some(StaticPhase::Before),
            coverage: [130.5, 211.5],
            vertical_coverage: None,
            blur_level: 4.0,
            glow_blur_level: 0.0,
            glow_bounds: None,
            y_position: 30.0,
            height: 80.0,
            glyph_range: (0, 5),
        };
        assert_eq!(line.blur_region((600, 116), true), (112, 0, 118, 116));
        line.coverage = [-8.0, 580.5];
        assert_eq!(line.blur_region((600, 116), true), (0, 0, 599, 116));
        line.coverage = [555.0, 610.0];
        assert_eq!(line.blur_region((600, 116), true), (537, 0, 63, 116));
        line.vertical_coverage = Some([10.5, 60.5]);
        assert_eq!(line.blur_region((600, 116), false), (537, 26, 63, 55));
        assert_eq!(line.blur_region((600, 116), true), (537, 10, 63, 87));
    }

    /// Run explicitly on a machine with a graphics adapter. Exercises real wgpu
    /// resources, shader validation, pool ownership and size invalidation.
    #[tokio::test]
    #[ignore = "requires a local graphics adapter"]
    async fn stable_frames_reuse_resources_and_resize_rebuilds() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .unwrap();
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .unwrap();
        let errors = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let _pipeline = super::super::gpu_pipeline::LyricsGpuPipeline::new(
            &device,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lyrics resource regression"),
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
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let atlas = LineTexture::new(
            &device,
            64,
            64,
            wgpu::TextureFormat::Rgba8Unorm,
            "test atlas",
        );
        let mut renderer = PerLineBlurRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
        let mut lines: Vec<_> = (0..8)
            .map(|line_index| LineRenderInfo {
                line_index,
                blur_level: 2.0,
                glow_blur_level: 0.0,
                glow_bounds: None,
                y_position: line_index as f32 * 70.0,
                height: 60.0,
                source: line_index,
                revision: 1,
                phase: Some(StaticPhase::Before),
                coverage: [10.0, 200.0],
                vertical_coverage: Some([0.0, 60.0]),
                glyph_range: (0, 1),
            })
            .collect();
        let mut globals = GlobalUniform {
            viewport_size: [800.0, 800.0],
            bounds_size: [600.0, 800.0],
            ..Default::default()
        };
        let uniforms = vec![LineUniform::default(); lines.len()];
        let prepare = |renderer: &mut PerLineBlurRenderer,
                       lines: &[LineRenderInfo],
                       globals: &GlobalUniform| {
            renderer.prepare_lines(LinePreparationInput {
                device: &device,
                queue: &queue,
                lyrics_bind_group_layout: &layout,
                atlas_view: &atlas.view,
                lines,
                globals,
                line_uniforms: &uniforms,
            });
        };
        prepare(&mut renderer, &lines, &globals);
        assert_eq!(renderer.scratch_pool.len(), 1);
        assert_eq!(renderer.texture_pool.len(), lines.len());
        assert!(
            renderer
                .prepared_lines
                .iter()
                .all(|line| line.scratch_texture == Some(0))
        );
        let first_buffer = renderer.prepared_lines[0].text_global_buffer.clone();
        let first_bind = renderer.prepared_lines[0].text_bind_group.clone();
        assert_eq!(
            renderer.prepared_lines[1].text_line_buffer.size(),
            std::mem::size_of::<LineUniform>() as u64
        );
        let started = std::time::Instant::now();
        for frame in 0..120 {
            globals.current_time_ms = frame as f32 * 16.0;
            lines[0].y_position = frame as f32;
            prepare(&mut renderer, &lines, &globals);
            assert_eq!(renderer.prepared_lines[0].text_global_buffer, first_buffer);
            assert_eq!(renderer.prepared_lines[0].text_bind_group, first_bind);
            queue.submit([]);
        }
        let reused_ms = started.elapsed().as_secs_f64() * 1000.0;
        // An earlier changed row must not steal a later row's retained texture.
        let later_buffer = renderer.prepared_lines[1].text_global_buffer.clone();
        let later_source = renderer.prepared_lines[1].source_texture;
        let later_texture = renderer.texture_pool[later_source]._texture.clone();
        lines[0].height += 50.0;
        prepare(&mut renderer, &lines, &globals);
        assert_ne!(renderer.prepared_lines[0].text_global_buffer, first_buffer);
        assert_eq!(renderer.prepared_lines[1].text_global_buffer, later_buffer);
        assert_eq!(renderer.texture_pool[later_source]._texture, later_texture);
        let started = std::time::Instant::now();
        for _ in 0..120 {
            renderer.clear_prepared();
            prepare(&mut renderer, &lines, &globals);
            queue.submit([]);
        }
        let rebuilt_ms = started.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "adapter={} frames=120 lines=8 reuse_ms={reused_ms:.2} recreate_ms={rebuilt_ms:.2}",
            adapter.get_info().name
        );
        lines[1].glow_blur_level = 4.0;
        lines[1].glow_bounds = Some(GlowBounds {
            left: 30.0,
            top: -2.0,
            width: 110.0,
            height: 64.0,
        });
        prepare(&mut renderer, &lines, &globals);
        let glow = renderer.prepared_lines[1].glow.as_ref().unwrap();
        let binding = glow.bind_group.clone();
        let mask = renderer.glow_texture_pool[glow.mask_texture]
            ._texture
            .clone();
        assert_eq!(
            glow.line_buffer.size(),
            std::mem::size_of::<LineUniform>() as u64
        );
        lines[0].glow_blur_level = 4.0;
        lines[0].glow_bounds = lines[1].glow_bounds;
        lines[1].glow_bounds.as_mut().unwrap().left += 12.0;
        lines[1].glow_blur_level = 3.95;
        prepare(&mut renderer, &lines, &globals);
        let glow = renderer.prepared_lines[1].glow.as_ref().unwrap();
        assert_eq!(glow.bind_group, binding);
        assert_eq!(renderer.glow_texture_pool[glow.mask_texture]._texture, mask);
        assert_ne!(
            renderer.prepared_lines[0]
                .glow
                .as_ref()
                .unwrap()
                .mask_texture,
            glow.mask_texture
        );
        lines[1].glow_bounds.as_mut().unwrap().width += 1.0;
        prepare(&mut renderer, &lines, &globals);
        assert_ne!(
            renderer.prepared_lines[1].glow.as_ref().unwrap().bind_group,
            binding
        );
        lines[1].glow_bounds = None;
        lines[1].blur_level = 0.0;
        prepare(&mut renderer, &lines, &globals);
        assert!(renderer.prepared_lines[1].scratch_texture.is_none());
        assert!(renderer.prepared_lines[1].glow.is_none());
        assert_eq!(renderer.transforms[1][1], LineCompositeUniform::zeroed());
        let retained = renderer.prepared_lines[2].composite_bind_group.clone();
        lines.remove(0);
        for (slot, line) in lines.iter_mut().enumerate() {
            line.line_index = slot;
            line.y_position -= 70.0;
        }
        lines[0].glyph_range.1 = 0;
        lines[3].glow_blur_level = 4.0;
        lines[3].glow_bounds = Some(GlowBounds {
            left: 25.0,
            top: 5.0,
            width: 80.0,
            height: 40.0,
        });
        prepare(&mut renderer, &lines, &globals);
        assert_eq!(renderer.prepared_lines[0].composite_bind_group, retained);
        assert_eq!(
            renderer.transforms[1][0],
            renderer.prepared_lines[0].composite
        );
        assert_eq!(
            renderer.transforms[3][1],
            renderer.prepared_lines[2].glow.as_ref().unwrap().composite
        );
        queue.submit([]);
        assert!(errors.pop().await.is_none());
    }
}
