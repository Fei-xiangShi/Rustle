use super::geometry::{GeometryCache, LyricsFrame, MAX_GLYPHS, MAX_VISIBLE_LINES};
use super::interlude_dots::{InterludeDots, dot_padding_x, dot_padding_y, dot_size, dot_spacing};
use super::per_line_blur::{
    GLOW_TEXTURE_FORMAT, LinePreparationInput, PerLineBlurRenderer, PreparedRenderInput,
};
use super::sdf_cache::SdfCache;
use super::types::FontConfig;
use super::vertex::{GlobalUniform, LineUniform, LyricGlyphVertex};
use bytemuck::{Pod, Zeroable};
use iced::wgpu;
use iced::wgpu::util::DeviceExt;
use iced::wgpu::{Device, Queue, TextureFormat};
use parking_lot::Mutex;

pub struct InterludeDotsPreparation<'a> {
    pub device: &'a Device,
    pub queue: &'a Queue,
    pub dots: &'a InterludeDots,
    pub viewport_size: [f32; 2],
    pub bounds_origin: [f32; 2],
    pub scale_factor: f32,
    pub logical_font_size: f32,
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

fn premultiplied_alpha_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

/// Uniform data for interlude dots rendering
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct DotsUniform {
    /// Position in physical pixels (relative to widget)
    pub position: [f32; 2],
    /// Overall scale (0.0 - 1.0, includes breathing animation)
    pub scale: f32,
    /// Dot size in pixels
    pub dot_size: f32,
    /// Dot spacing in pixels
    pub dot_spacing: f32,
    /// Individual dot opacities (0.0 - 1.0)
    pub dot0_opacity: f32,
    pub dot1_opacity: f32,
    pub dot2_opacity: f32,
    /// Whether dots are enabled
    pub enabled: f32,
    /// Padding to align viewport_size to 8 bytes (WGSL vec2 alignment)
    pub _pad1: f32,
    /// Viewport info
    pub viewport_size: [f32; 2],
    pub bounds_offset: [f32; 2],
    /// Padding to align _padding to 16 bytes (WGSL vec4 alignment)
    pub _pad2: [f32; 2],
    /// Final padding (vec4<f32>)
    pub _padding: [f32; 4],
}

impl Default for DotsUniform {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0],
            scale: 0.0,
            dot_size: 12.0,
            dot_spacing: 20.0,
            dot0_opacity: 0.0,
            dot1_opacity: 0.0,
            dot2_opacity: 0.0,
            enabled: 0.0,
            _pad1: 0.0,
            viewport_size: [800.0, 600.0],
            bounds_offset: [0.0, 0.0],
            _pad2: [0.0, 0.0],
            _padding: [0.0, 0.0, 0.0, 0.0],
        }
    }
}

impl DotsUniform {
    /// Create from InterludeDots state
    pub fn from_interlude_dots(
        dots: &InterludeDots,
        viewport_size: [f32; 2],
        bounds_offset: [f32; 2],
        scale_factor: f32,
        logical_font_size: f32,
    ) -> Self {
        let logical_viewport_height = viewport_size[1] / scale_factor.max(0.001);
        let dot_size = dot_size(logical_font_size, logical_viewport_height) * scale_factor;
        let dot_spacing = dot_spacing(logical_font_size) * scale_factor;
        let padding_x = dot_padding_x(logical_font_size);
        let padding_y = dot_padding_y(logical_font_size);

        Self {
            position: [
                (dots.left + padding_x) * scale_factor,
                (dots.top + padding_y) * scale_factor,
            ],
            scale: dots.scale,
            dot_size,
            dot_spacing,
            dot0_opacity: dots.dot_opacities[0],
            dot1_opacity: dots.dot_opacities[1],
            dot2_opacity: dots.dot_opacities[2],
            enabled: if dots.enabled { 1.0 } else { 0.0 },
            _pad1: 0.0,
            viewport_size,
            bounds_offset,
            _pad2: [0.0, 0.0],
            _padding: [0.0, 0.0, 0.0, 0.0],
        }
    }
}

/// GPU resources for lyrics rendering
pub struct LyricsGpuPipeline {
    // === Direct rendering pipeline (single output) ===
    pipeline: wgpu::RenderPipeline,
    offscreen_pipeline: wgpu::RenderPipeline,
    glow_mask_pipeline: wgpu::RenderPipeline,

    // Buffers for lyrics
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    global_uniform_buffer: wgpu::Buffer,
    line_uniform_buffer: wgpu::Buffer,

    // Bind groups for lyrics
    bind_group_layout: wgpu::BindGroupLayout,
    bind_group: Option<wgpu::BindGroup>,

    // Interlude dots rendering
    dots_pipeline: wgpu::RenderPipeline,
    dots_uniform_buffer: wgpu::Buffer,
    dots_bind_group_layout: wgpu::BindGroupLayout,
    dots_bind_group: Option<wgpu::BindGroup>,
    dots_enabled: bool,

    // Glyph management (SDF)
    sdf_cache: SdfCache,

    atlas_view: wgpu::TextureView,
    per_line_blur: Mutex<PerLineBlurRenderer>,
    geometry: GeometryCache,
}

impl LyricsGpuPipeline {
    /// Create a new GPU pipeline with default font configuration
    pub fn new(device: &Device, format: TextureFormat) -> Self {
        Self::with_config(device, format, FontConfig::default())
    }

    /// Create a new GPU pipeline with custom font configuration
    pub fn with_config(device: &Device, format: TextureFormat, font_config: FontConfig) -> Self {
        // SdfCache uses the global shared FontSystem so cache keys stay aligned with shaping.
        let sdf_cache = SdfCache::with_debug(device, font_config.debug_logging);

        // Create bind group layout for lyrics rendering
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Lyrics Bind Group Layout"),
            entries: &[
                // Global uniforms
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                // Line uniforms (storage buffer)
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                // Glyph atlas texture
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                // Sampler
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        // Create pipeline layout
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Lyrics Pipeline Layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        // Load SDF shader
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Lyrics SDF Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/lyrics_sdf.wgsl").into()),
        });

        // Create direct render pipeline (single output)
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Lyrics Render Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[LyricGlyphVertex::layout()],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(lyrics_plus_lighter_blend()),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let offscreen_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Lyrics Offscreen Render Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[LyricGlyphVertex::layout()],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(premultiplied_alpha_blend()),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let glow_mask_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Lyrics Glow Mask Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[LyricGlyphVertex::layout()],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_glow_mask"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: GLOW_TEXTURE_FORMAT,
                    blend: Some(premultiplied_alpha_blend()),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // Create buffers
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lyrics Vertex Buffer"),
            size: (std::mem::size_of::<LyricGlyphVertex>() * MAX_GLYPHS) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Lyrics Index Buffer"),
            contents: bytemuck::cast_slice(&[0u32, 1, 2, 0, 2, 3]),
            usage: wgpu::BufferUsages::INDEX,
        });

        let global_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lyrics Global Uniform Buffer"),
            size: std::mem::size_of::<GlobalUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let line_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lyrics Line Uniform Buffer"),
            size: (std::mem::size_of::<LineUniform>() * MAX_VISIBLE_LINES) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // === Interlude Dots Pipeline ===
        let (dots_pipeline, dots_bind_group_layout, dots_uniform_buffer) =
            Self::create_dots_pipeline(device, format);

        Self {
            pipeline,
            offscreen_pipeline,
            glow_mask_pipeline,
            vertex_buffer,
            index_buffer,
            global_uniform_buffer,
            line_uniform_buffer,
            bind_group_layout,
            bind_group: None,
            dots_pipeline,
            dots_uniform_buffer,
            dots_bind_group_layout,
            dots_bind_group: None,
            dots_enabled: false,
            atlas_view: sdf_cache.atlas_view(),
            sdf_cache,
            per_line_blur: Mutex::new(PerLineBlurRenderer::new(device, format)),
            geometry: GeometryCache::default(),
        }
    }

    /// Create interlude dots pipeline
    fn create_dots_pipeline(
        device: &Device,
        format: TextureFormat,
    ) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout, wgpu::Buffer) {
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Interlude Dots Bind Group Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Interlude Dots Pipeline Layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Interlude Dots Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/interlude_dots.wgsl").into()),
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Interlude Dots Render Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(lyrics_plus_lighter_blend()),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Interlude Dots Uniform Buffer"),
            size: std::mem::size_of::<DotsUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        (pipeline, bind_group_layout, uniform_buffer)
    }

    pub(super) fn prepare_frame(
        &mut self,
        device: &Device,
        queue: &Queue,
        frame: LyricsFrame<'_>,
        enable_blur: bool,
    ) -> bool {
        let changed = self.geometry.prepare(&frame, &self.sdf_cache, queue);
        let geometry = &self.geometry;
        if changed && !geometry.instances.is_empty() {
            queue.write_buffer(
                &self.vertex_buffer,
                0,
                bytemuck::cast_slice(&geometry.instances),
            );
        }
        let offscreen = enable_blur
            && geometry.render_info.iter().any(|line| {
                line.glyph_range.1 > 0
                    && (line.blur_level >= 0.5
                        || (line.glow_blur_level >= 0.5 && line.glow_bounds.is_some()))
            });
        if offscreen {
            self.per_line_blur
                .get_mut()
                .prepare_lines(LinePreparationInput {
                    device,
                    queue,
                    lyrics_bind_group_layout: &self.bind_group_layout,
                    atlas_view: &self.atlas_view,
                    lines: &geometry.render_info,
                    globals: &frame.globals,
                    line_uniforms: &geometry.uniforms,
                });
        } else {
            self.per_line_blur.get_mut().clear_prepared();
            if !geometry.instances.is_empty() {
                queue.write_buffer(
                    &self.global_uniform_buffer,
                    0,
                    bytemuck::bytes_of(&frame.globals),
                );
                queue.write_buffer(
                    &self.line_uniform_buffer,
                    0,
                    bytemuck::cast_slice(&geometry.uniforms),
                );
                self.update_bind_group(device);
            }
        }
        offscreen
    }

    /// Update bind group with current atlas
    fn update_bind_group(&mut self, device: &Device) {
        // Atlas contents change in-place; the texture and bound buffers do not.
        if self.bind_group.is_some() {
            return;
        }

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("SDF Glyph Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        self.bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Lyrics Bind Group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.global_uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.line_uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        }));
    }

    /// Direct render to target (no blur)
    pub fn render<'a>(&'a self, render_pass: &mut wgpu::RenderPass<'a>) {
        if self.geometry.instances.is_empty() {
            return;
        }

        let Some(bind_group) = &self.bind_group else {
            return;
        };

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(0, bind_group, &[]);
        render_pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        render_pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        render_pass.draw_indexed(0..6, 0, 0..self.geometry.instances.len() as u32);
    }

    /// Prepare interlude dots for rendering
    pub fn prepare_interlude_dots(&mut self, preparation: InterludeDotsPreparation<'_>) {
        let InterludeDotsPreparation {
            device,
            queue,
            dots,
            viewport_size,
            bounds_origin,
            scale_factor,
            logical_font_size,
        } = preparation;
        self.dots_enabled = dots.enabled && dots.scale > 0.01;

        if !self.dots_enabled {
            return;
        }

        let dots_uniform = DotsUniform::from_interlude_dots(
            dots,
            viewport_size,
            bounds_origin,
            scale_factor,
            logical_font_size,
        );
        queue.write_buffer(
            &self.dots_uniform_buffer,
            0,
            bytemuck::bytes_of(&dots_uniform),
        );

        if self.dots_bind_group.is_some() {
            return;
        }
        self.dots_bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Interlude Dots Bind Group"),
            layout: &self.dots_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: self.dots_uniform_buffer.as_entire_binding(),
            }],
        }));
    }

    pub fn clear_interlude_dots(&mut self) {
        self.dots_enabled = false;
    }

    /// Render interlude dots
    pub fn render_interlude_dots<'a>(&'a self, render_pass: &mut wgpu::RenderPass<'a>) {
        if !self.dots_enabled {
            return;
        }

        let Some(bind_group) = &self.dots_bind_group else {
            return;
        };

        render_pass.set_pipeline(&self.dots_pipeline);
        render_pass.set_bind_group(0, bind_group, &[]);
        render_pass.draw(0..4, 0..3);
    }

    /// Render with per-line blur effect
    ///
    /// 逐行歌词渲染：
    /// 1. 每行歌词先离屏绘制成锐利文本
    /// 2. 对该行位图做横向 + 纵向 separable blur
    /// 3. 按从远到近的顺序合成回最终目标
    ///
    /// 这样 blur 只作用在歌词层本身，不会像整屏后处理那样把相邻行或背景混在一起。
    pub fn render_with_per_line_blur(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        clip_bounds: &iced::Rectangle<u32>,
    ) {
        if self.geometry.instances.is_empty() {
            return;
        }
        // 渲染间奏点（无模糊，保持在歌词后方）
        if self.dots_enabled {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Interlude Dots Render Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            render_pass.set_scissor_rect(
                clip_bounds.x,
                clip_bounds.y,
                clip_bounds.width,
                clip_bounds.height,
            );

            self.render_interlude_dots(&mut render_pass);
        }

        // 使用逐行模糊渲染器
        self.per_line_blur
            .lock()
            .render_prepared(PreparedRenderInput {
                encoder,
                target,
                clip_bounds,
                text_pipeline: &self.offscreen_pipeline,
                glow_pipeline: &self.glow_mask_pipeline,
                vertex_buffer: &self.vertex_buffer,
                index_buffer: &self.index_buffer,
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::lyrics::engine::{
        CachedShapedLine, LyricLineData, LyricsLineTraits, TextShaper, WordData, sdf_cache,
        types::ComputedLineStyle,
    };
    use std::sync::Arc;

    #[tokio::test]
    #[ignore = "requires a local graphics adapter"]
    async fn cached_layers_match_fresh_render_across_motion_seek_and_layout_changes() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
        let format = TextureFormat::Rgba8Unorm;
        let mut pipeline = LyricsGpuPipeline::new(&device, format);
        let fonts = Arc::new(Mutex::new(cosmic_text::FontSystem::new()));
        sdf_cache::set_global_font_system(fonts.clone());
        let shaper = TextShaper::new(fonts);
        let words = vec![WordData {
            text: "Music".into(),
            start_ms: 5000,
            end_ms: 8200,
            emphasize: true,
            ..Default::default()
        }];
        let main = shaper.shape_line("Music", &words, 40.0, 384.0);
        let lines = Arc::new(vec![
            LyricLineData {
                text: "Music".into(),
                words,
                ..Default::default()
            };
            2
        ]);
        let mut shaped = Arc::new(vec![
            CachedShapedLine {
                main,
                main_font_size: 40.0,
                translation: Some(shaper.shape_simple("Translation", 20.0, 384.0)),
                translation_font_size: 20.0,
                romanized: None,
                romanized_font_size: 20.0,
                total_height: 90.0,
            };
            2
        ]);
        let size = wgpu::Extent3d {
            width: 512,
            height: 256,
            depth_or_array_layers: 1,
        };
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 512 * 256 * 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let render = |pipeline: &LyricsGpuPipeline, clip_height| {
            let mut encoder = device.create_command_encoder(&Default::default());
            drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            }));
            pipeline.render_with_per_line_blur(
                &mut encoder,
                &view,
                &iced::Rectangle {
                    x: 0,
                    y: 0,
                    width: 512,
                    height: clip_height,
                },
            );
            encoder.copy_texture_to_buffer(
                target.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(512 * 4),
                        rows_per_image: None,
                    },
                },
                size,
            );
            queue.submit([encoder.finish()]);
            readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, |result| result.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let pixels = readback.slice(..).get_mapped_range().to_vec();
            readback.unmap();
            pixels
        };
        let mut styles = vec![
            ComputedLineStyle {
                blur: 3.0,
                ..Default::default()
            };
            2
        ];
        styles[1].y_position = 120.0;
        for (step, (time, hits)) in [
            (0.0, 0),
            (50.0, 2),
            (70.0, 1),
            (90.0, 0),
            (5200.0, 0),
            (5200.0, 2),
            (5300.0, 0),
            (5300.0, 1),
            (13000.0, 0),
            (13100.0, 2),
            (0.0, 0),
            (200.0, 0),
            (300.0, 2),
        ]
        .into_iter()
        .enumerate()
        {
            styles[0].y_position += 0.75;
            if step == 2 {
                styles[0].scale = 0.91;
            }
            if step == 3 {
                shaped = Arc::new((*shaped).clone());
            }
            styles[0].is_active = (4..=7).contains(&step);
            if step == 7 {
                styles[0].opacity = 0.65;
            }
            let frame = || LyricsFrame {
                globals: GlobalUniform {
                    viewport_size: [512.0, 256.0],
                    bounds_size: [512.0, 256.0],
                    current_time_ms: time,
                    font_size: 40.0,
                    ..Default::default()
                },
                lines: &lines,
                shaped: &shaped,
                styles: &styles,
                scale: 1.0,
                overscan: 32.0,
                traits: LyricsLineTraits {
                    is_non_dynamic: step >= 11,
                    has_duet_line: false,
                },
            };
            assert!(pipeline.prepare_frame(&device, &queue, frame(), true));
            assert_eq!(
                pipeline.per_line_blur.get_mut().reusable_count(),
                hits,
                "step {step}"
            );
            let clipped = (step == 0).then(|| render(&pipeline, 80));
            if clipped.is_some() {
                assert_eq!(pipeline.per_line_blur.get_mut().reusable_count(), 1);
            }
            let cached = render(&pipeline, 256);
            if let Some(clipped) = clipped {
                let end = 512 * 80 * 4;
                assert!(clipped[..end] == cached[..end]);
                assert!(clipped[end..].iter().all(|byte| *byte == 0));
            }
            assert!(cached.iter().any(|byte| *byte != 0));
            pipeline.per_line_blur.get_mut().dedicated_scratch = true;
            pipeline.per_line_blur.get_mut().clear_prepared();
            pipeline.geometry = GeometryCache::default();
            assert!(pipeline.prepare_frame(&device, &queue, frame(), true));
            assert!(
                cached == render(&pipeline, 256),
                "render mismatch at step {step}"
            );
            pipeline.per_line_blur.get_mut().dedicated_scratch = false;
        }
    }
}
