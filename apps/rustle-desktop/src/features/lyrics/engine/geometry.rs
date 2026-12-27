use std::sync::Arc;

use iced::wgpu::Queue;

use super::per_line_blur::{GlowBounds, LineRenderInfo, StaticPhase};
use super::sdf_cache::SdfCache;
use super::text_shaper::{ShapedGlyph, ShapedLine};
use super::types::{ComputedLineStyle, emphasis_easing};
use super::vertex::{GlobalUniform, LineUniform, LyricGlyphVertex};
use super::{CachedShapedLine, LyricLineData, LyricsLineTraits};

pub(super) const MAX_GLYPHS: usize = 8192;
pub(super) const MAX_VISIBLE_LINES: usize = 128;

pub(super) struct LyricsFrame<'frame> {
    pub globals: GlobalUniform,
    pub lines: &'frame Arc<Vec<LyricLineData>>,
    pub shaped: &'frame Arc<Vec<CachedShapedLine>>,
    pub styles: &'frame [ComputedLineStyle],
    pub traits: LyricsLineTraits,
    pub scale: f32,
    pub overscan: f32,
}

impl LyricsFrame<'_> {
    fn visible(&self) -> impl Iterator<Item = usize> + '_ {
        visible_lines(
            self.styles,
            self.shaped
                .iter()
                .map(|line| line.total_height)
                .take(self.lines.len()),
            self.scale,
            self.globals.bounds_size[1],
            self.overscan,
        )
    }
}

fn visible_lines<'frame>(
    styles: &'frame [ComputedLineStyle],
    heights: impl Iterator<Item = f32> + 'frame,
    scale: f32,
    viewport_height: f32,
    overscan: f32,
) -> impl Iterator<Item = usize> + 'frame {
    styles
        .iter()
        .zip(heights)
        .enumerate()
        .filter_map(move |(source, (style, height))| {
            (style.opacity >= 0.01
                && LyricLineData::is_in_sight(
                    style.y_position,
                    height * scale,
                    viewport_height,
                    overscan,
                ))
            .then_some(source)
        })
        .take(MAX_VISIBLE_LINES)
}

struct LayoutSnapshot {
    lines: Arc<Vec<LyricLineData>>,
    shaped: Arc<Vec<CachedShapedLine>>,
    width: f32,
    scale: f32,
    traits: LyricsLineTraits,
    atlas_generation: u64,
}

impl LayoutSnapshot {
    fn matches(&self, frame: &LyricsFrame<'_>, atlas_generation: u64) -> bool {
        Arc::ptr_eq(&self.lines, frame.lines)
            && Arc::ptr_eq(&self.shaped, frame.shaped)
            && self.width == frame.globals.bounds_size[0]
            && self.scale == frame.scale
            && self.traits.is_non_dynamic == frame.traits.is_non_dynamic
            && self.traits.has_duet_line == frame.traits.has_duet_line
            && self.atlas_generation == atlas_generation
    }
}

#[derive(Default)]
pub(super) struct GeometryCache {
    layout: Option<LayoutSnapshot>,
    revision: u64,
    rows: Vec<Row>,
    pub instances: Vec<LyricGlyphVertex>,
    pub uniforms: Vec<LineUniform>,
    pub render_info: Vec<LineRenderInfo>,
}

impl GeometryCache {
    pub fn prepare(&mut self, frame: &LyricsFrame<'_>, atlas: &SdfCache, queue: &Queue) -> bool {
        let generation = atlas.generation();
        let layout_changed = !self
            .layout
            .as_ref()
            .is_some_and(|layout| layout.matches(frame, generation));
        let rebuild = layout_changed || !frame.visible().eq(self.rows.iter().map(|row| row.source));
        if rebuild {
            if layout_changed {
                self.revision += 1;
                self.layout = Some(LayoutSnapshot {
                    lines: Arc::clone(frame.lines),
                    shaped: Arc::clone(frame.shaped),
                    width: frame.globals.bounds_size[0],
                    scale: frame.scale,
                    traits: frame.traits,
                    atlas_generation: generation,
                });
            }
            self.rebuild(frame, atlas, queue, Some(generation));
            if atlas.generation() != generation {
                self.revision += 1;
                self.rebuild(frame, atlas, queue, None);
                if let Some(layout) = &mut self.layout {
                    layout.atlas_generation = atlas.generation();
                }
            }
        }
        self.uniforms.clear();
        self.render_info.clear();
        for (slot, row) in self.rows.iter().enumerate() {
            let style = &frame.styles[row.source];
            let height = frame.shaped[row.source].total_height * frame.scale;
            self.uniforms.push(LineUniform {
                y_position: style.y_position,
                scale: style.scale,
                blur: style.blur,
                opacity: style.opacity,
                glow: style.glow,
                is_active: u32::from(style.is_active),
                line_height: height,
                bright_mask_alpha: style.bright_mask_alpha,
                dark_mask_alpha: style.dark_mask_alpha,
                ..Default::default()
            });
            self.render_info
                .push(row.render_info(slot, self.revision, frame, height));
        }
        rebuild
    }

    fn rebuild(
        &mut self,
        frame: &LyricsFrame<'_>,
        atlas: &SdfCache,
        queue: &Queue,
        reset_generation: Option<u64>,
    ) {
        self.instances.clear();
        self.rows.clear();
        for (slot, source) in frame.visible().enumerate() {
            let mut builder = RowBuilder {
                frame,
                atlas,
                reset_generation,
                queue,
                source,
                slot,
                instances: &mut self.instances,
            };
            self.rows.push(builder.build());
        }
    }
}

struct GlowGlyph {
    start: f32,
    end: f32,
    blur: f32,
    emphasis_scale: f32,
    bounds: GlowBounds,
}

struct Row {
    source: usize,
    glyph_range: (u32, u32),
    first_motion: f32,
    last_motion: f32,
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
    max_width: f32,
    max_shift_em: f32,
    glow: Vec<GlowGlyph>,
    radii: Vec<(f32, f32)>,
}

impl Row {
    fn render_info(
        &self,
        slot: usize,
        revision: u64,
        frame: &LyricsFrame<'_>,
        height: f32,
    ) -> LineRenderInfo {
        let style = &frame.styles[self.source];
        let font_size = frame.globals.font_size;
        let time = frame.globals.current_time_ms;
        let radius = |blur: f32, emphasis_scale: f32| {
            (blur * 0.3).min(0.3) * font_size * style.scale * emphasis_scale
        };
        let glow_blur_level = self
            .radii
            .iter()
            .map(|&(blur, scale)| radius(blur, scale))
            .fold(0.0, f32::max);
        let mut left = f32::INFINITY;
        let mut top = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut bottom = f32::NEG_INFINITY;
        for glyph in &self.glow {
            if time <= glyph.start || time >= glyph.end {
                continue;
            }
            let progress = (time - glyph.start) / (glyph.end - glyph.start);
            if emphasis_easing(progress) * glyph.blur <= 0.01 {
                continue;
            }
            let padding = radius(glyph.blur, glyph.emphasis_scale) * 3.0 + 8.0;
            let bounds = glyph.bounds;
            left = left.min(bounds.left - padding);
            top = top.min(bounds.top - padding);
            right = right.max(bounds.left + bounds.width + padding);
            bottom = bottom.max(bounds.top + bounds.height + padding);
        }
        let glow_bounds = left.is_finite().then_some(GlowBounds {
            left,
            top,
            width: (right - left).max(1.0),
            height: (bottom - top).max(1.0),
        });
        let shift = self.max_shift_em * font_size + 2.0;
        let width = self.max_width * style.scale.abs() * 1.12;
        let coverage = [
            self.left - shift - if style.scale < 0.0 { width } else { 0.0 },
            self.right + shift + width,
        ];
        let vertical_coverage = self.glow.is_empty().then(|| {
            let center = height * 0.5;
            let scaled = |position: f32| center + (position - center) * style.scale;
            let first = scaled(self.top);
            let last = scaled(self.bottom);
            let lift = if frame.traits.is_non_dynamic {
                0.0
            } else {
                font_size * 0.1
            };
            [first.min(last) - lift, first.max(last)]
        });
        let phase = if time < self.first_motion {
            Some(StaticPhase::Before)
        } else if time > self.last_motion {
            Some(StaticPhase::After)
        } else {
            None
        };
        LineRenderInfo {
            line_index: slot,
            source: self.source,
            revision,
            phase,
            coverage,
            vertical_coverage,
            blur_level: style.blur,
            glow_blur_level,
            glow_bounds,
            y_position: style.y_position,
            height,
            glyph_range: self.glyph_range,
        }
    }
}

struct RowBuilder<'frame, 'data> {
    frame: &'frame LyricsFrame<'data>,
    atlas: &'frame SdfCache,
    reset_generation: Option<u64>,
    queue: &'frame Queue,
    source: usize,
    slot: usize,
    instances: &'frame mut Vec<LyricGlyphVertex>,
}

#[derive(Clone, Copy)]
enum Run {
    Main,
    Translation,
    Romanized,
}

impl RowBuilder<'_, '_> {
    fn build(&mut self) -> Row {
        let frame = self.frame;
        let layout = &frame.shaped[self.source];
        let first = self.instances.len();
        let mut row = Row {
            source: self.source,
            glyph_range: (first as u32, 0),
            first_motion: f32::INFINITY,
            last_motion: f32::NEG_INFINITY,
            left: f32::INFINITY,
            right: f32::NEG_INFINITY,
            top: f32::INFINITY,
            bottom: f32::NEG_INFINITY,
            max_width: 0.0,
            max_shift_em: 0.0,
            glow: Vec::new(),
            radii: Vec::new(),
        };
        if !frame.traits.is_non_dynamic {
            row.radii.extend(
                frame.lines[self.source]
                    .words
                    .iter()
                    .filter(|word| word.emphasize || word.should_emphasize())
                    .map(|word| (word.emphasis_blur(), 1.0 + 0.1 * word.emphasis_amount())),
            );
        }
        self.emit(
            &mut row,
            Run::Main,
            &layout.main,
            layout.main_font_size,
            0.0,
        );
        let mut offset = layout.main.height * frame.scale;
        if let Some(translation) = &layout.translation {
            self.emit(
                &mut row,
                Run::Translation,
                translation,
                layout.translation_font_size,
                offset,
            );
            offset += translation.height * frame.scale;
        }
        if let Some(romanized) = &layout.romanized {
            self.emit(
                &mut row,
                Run::Romanized,
                romanized,
                layout.romanized_font_size,
                offset,
            );
        }
        row.glyph_range.1 = (self.instances.len() - first) as u32;
        row
    }

    fn emit(&mut self, row: &mut Row, run: Run, shaped: &ShapedLine, size: f32, offset: f32) {
        let frame = self.frame;
        let line = &frame.lines[self.source];
        let scale = frame.scale;
        let width = frame.globals.bounds_size[0];
        let padding = width * 0.05;
        let origin = if line.is_duet {
            width - shaped.width * scale - padding
        } else {
            padding
        };
        let sdf_scale = size * scale / 64.0;
        for glyph in &shaped.glyphs {
            if self.instances.len() >= MAX_GLYPHS {
                break;
            }
            let Some(info) =
                self.atlas
                    .get_glyph(self.queue, glyph.cache_key, self.reset_generation)
            else {
                continue;
            };
            if info.width == 0 || info.height == 0 {
                continue;
            }
            let mut instance = LyricGlyphVertex {
                pos_x: origin
                    + (glyph.x + glyph.x_offset_px) * scale
                    + info.offset_x as f32 * sdf_scale,
                pos_y: offset + (glyph.y - glyph.y_offset_px) * scale
                    - info.offset_y as f32 * sdf_scale,
                width: info.width as f32 * sdf_scale,
                height: info.height as f32 * sdf_scale,
                glyph_width_ratio: 1.0,
                uv_min: info.uv_min,
                uv_max: info.uv_max,
                line_index: self.slot as u32,
                visual_line_info: (glyph.visual_line_index & 0xffff)
                    | ((glyph.visual_line_count & 0xffff) << 16),
                pos_in_visual_line: glyph.pos_in_visual_line,
                ..Default::default()
            };
            instance.set_non_dynamic(frame.traits.is_non_dynamic);
            match run {
                Run::Main => row.set_timing(
                    &mut instance,
                    glyph,
                    shaped,
                    line,
                    frame.traits.is_non_dynamic,
                ),
                Run::Translation => instance.set_translation(true),
                Run::Romanized => instance.set_romanized(true),
            }
            row.left = row.left.min(instance.pos_x);
            row.right = row.right.max(instance.pos_x);
            row.top = row.top.min(instance.pos_y);
            row.bottom = row.bottom.max(instance.pos_y + instance.height);
            row.max_width = row.max_width.max(instance.width);
            self.instances.push(instance);
        }
    }
}

impl Row {
    fn set_timing(
        &mut self,
        instance: &mut LyricGlyphVertex,
        glyph: &ShapedGlyph,
        shaped: &ShapedLine,
        line: &LyricLineData,
        non_dynamic: bool,
    ) {
        let word = line.words.get(glyph.word_index);
        let (start, end) = word
            .map(|word| (word.start_ms as f32, word.end_ms as f32))
            .unwrap_or_default();
        let (width, origin) = shaped
            .word_bounds
            .get(glyph.word_index)
            .map(|&(left, right)| (right - left, left))
            .unwrap_or((glyph.advance, glyph.x));
        if width > 0.0 {
            instance.glyph_start_in_word = ((glyph.x - origin) / width).clamp(0.0, 1.0);
            instance.glyph_width_ratio = (glyph.advance / width).clamp(0.0, 1.0);
        }
        let count = word.map_or(1, |word| word.text.chars().count().max(1)) as f32;
        let index = (glyph.pos_in_word * count).floor();
        let duration = (end - start).max(1000.0);
        let delay = if count > 1.0 {
            (duration / 2.5 / count) * index
        } else {
            0.0
        };
        instance.char_delay_ms = start + delay;
        instance.char_count = count;
        instance.char_index = index;
        instance.word_start_ms = start;
        instance.word_end_ms = end;
        instance.word_duration_ms = end - start;
        instance.set_last_word(word.is_some_and(|word| word.is_last_word));
        instance.set_bg(line.is_bg);
        instance.set_duet(line.is_duet);
        self.first_motion = self.first_motion.min(start - 1.0);
        self.last_motion = self.last_motion.max(start + duration + 1.0);
        if let Some(word) =
            word.filter(|word| !non_dynamic && (word.emphasize || word.should_emphasize()))
        {
            instance.set_emphasize(true);
            self.first_motion = self.first_motion.min(instance.char_delay_ms - 401.0);
            self.last_motion = self
                .last_motion
                .max(instance.char_delay_ms + duration * 1.4 + 1.0);
            self.max_shift_em = self.max_shift_em.max(0.036 * (count * 0.5 - index).abs());
            self.glow.push(GlowGlyph {
                start,
                end,
                blur: word.emphasis_blur(),
                emphasis_scale: 1.0 + 0.1 * word.emphasis_amount(),
                bounds: GlowBounds {
                    left: instance.pos_x,
                    top: instance.pos_y,
                    width: instance.width,
                    height: instance.height,
                },
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn culling_precedes_slot_limit_and_preserves_source_order() {
        let mut styles = vec![ComputedLineStyle::default(); 200];
        let heights = vec![40.0; styles.len()];
        for style in &mut styles {
            style.y_position = -1000.0;
        }
        styles[127].y_position = -170.0;
        styles[128].y_position = 80.0;
        styles[129].y_position = 160.0;
        styles[129].opacity = 0.0;
        styles[199].y_position = 40.0;
        let sources = |styles: &[ComputedLineStyle]| {
            visible_lines(styles, heights.iter().copied(), 2.0, 600.0, 20.0).collect::<Vec<_>>()
        };
        assert_eq!(sources(&styles), [127, 128, 199]);
        styles[0].y_position = 0.0;
        styles[199].y_position = 900.0;
        assert_eq!(sources(&styles), [0, 127, 128]);
        styles.fill(ComputedLineStyle::default());
        assert_eq!(sources(&styles).len(), MAX_VISIBLE_LINES);
    }
}
