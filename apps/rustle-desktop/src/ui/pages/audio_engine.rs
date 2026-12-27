use std::cell::{Cell, RefCell};
use std::time::Instant;

use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path, Stroke, Text};
use iced::widget::{
    Space, button, column, container, pick_list, responsive, row, scrollable, slider, text, toggler,
};
use iced::{Alignment, Background, Color, Element, Fill, Length, Padding, Point, Theme};

use crate::app::Message;
use crate::audio::{
    AudioAnalysisData,
    analyzer::{FFT_SIZE, SPECTRUM_BARS},
};
use crate::features::{EqualizerPreset, Settings};
use crate::i18n::{Key, Locale};
use crate::ui::animation::SmoothScrollTarget;
use crate::ui::responsive::{ResponsiveContext, TextRole, UiTokens, top_bar_height};
use crate::ui::theme;
use crate::ui::widgets::vertical_slider;

/// Frequency labels for 10-band EQ
const FREQ_LABELS: [&str; 10] = [
    "32", "64", "125", "250", "500", "1K", "2K", "4K", "8K", "16K",
];

fn spectrum_level(db: f32) -> f32 {
    ((db + 60.0) / 72.0).clamp(0.0, 1.0)
}

/// Audio Engine page view
pub fn view<'a>(
    settings: &'a Settings,
    locale: Locale,
    analysis_data: Option<AudioAnalysisData>,
    context: ResponsiveContext,
) -> Element<'a, Message> {
    let tokens = context.tokens;
    // Header with just title
    let header = text(locale.get(Key::AudioEngineTitle).to_string())
        .size(tokens.text(TextRole::TitleLarge))
        .style(|theme| text::Style {
            color: Some(theme::settings_title(theme)),
        });

    let header_container = container(header)
        .width(Fill)
        .padding(
            Padding::new(tokens.space(40.0))
                .top(top_bar_height(&context))
                .right(tokens.space(32.0))
                .bottom(tokens.space(20.0))
                .left(tokens.space(32.0)),
        )
        .style(|theme| container::Style {
            background: Some(Background::Color(theme::background(theme))),
            ..Default::default()
        });

    // Get real-time audio levels and spectrum
    let (channel_levels, spectrum_db) = analysis_data
        .as_ref()
        .map(AudioAnalysisData::visualization_snapshot)
        .unwrap_or(([0.0; 2], [-60.0; SPECTRUM_BARS]));
    let sample_rate = analysis_data
        .as_ref()
        .map_or(48000, AudioAnalysisData::sample_rate);

    let decay = settings.playback.spectrum_decay;
    let bars_mode = settings.playback.spectrum_bars_mode;

    // Main content with equalizer and audio visualization
    let content = column![
        audio_visualization_section(AudioVisualization {
            channel_levels,
            spectrum_db,
            sample_rate,
            decay,
            bars_mode,
            locale,
            context,
        }),
        container(Space::new().height(tokens.size(1.0)))
            .width(Fill)
            .style(|theme| container::Style {
                background: Some(theme::divider(theme).into()),
                ..Default::default()
            }),
        equalizer_section(settings, locale, context),
    ]
    .spacing(tokens.space(24.0))
    .width(Fill);
    let scrollable_content = crate::ui::widgets::smooth_scroll(
        scrollable(
            container(content).width(Fill).padding(
                Padding::new(tokens.space(20.0))
                    .right(tokens.space(32.0))
                    .bottom(tokens.space(60.0))
                    .left(tokens.space(32.0)),
            ),
        )
        .width(Fill)
        .height(Fill)
        .direction(crate::ui::widgets::vertical_scrollbar(tokens))
        .id(iced::widget::Id::new("audio_engine_scroll")),
        SmoothScrollTarget::Native("audio_engine_scroll"),
        tokens,
        Message::SmoothScroll,
    );

    container(
        column![header_container, scrollable_content,]
            .width(Fill)
            .height(Fill),
    )
    .width(Fill)
    .height(Fill)
    .style(theme::main_content)
    .into()
}

/// Equalizer section with title
fn equalizer_section(
    settings: &Settings,
    locale: Locale,
    context: ResponsiveContext,
) -> Element<'static, Message> {
    let tokens = context.tokens;
    let eq_enabled = settings.playback.equalizer_enabled;
    let eq_preset = settings.playback.equalizer_preset;
    let eq_values = settings.playback.equalizer_values;
    let preamp = settings.playback.equalizer_preamp;

    // Section title row with toggle and preset
    let title_row = row![
        text(locale.get(Key::AudioEngineEqualizer).to_string())
            .size(tokens.text(TextRole::Subtitle))
            .style(|theme| text::Style {
                color: Some(theme::settings_title(theme))
            }),
        Space::new().width(tokens.space(24.0)),
        toggler(eq_enabled)
            .on_toggle(Message::UpdateEqualizerEnabled)
            .size(tokens.text(TextRole::Subtitle)),
        Space::new().width(Fill),
        preset_picker(locale, eq_preset, context),
    ]
    .align_y(Alignment::Center)
    .width(Fill);

    let mut content = column![title_row].spacing(tokens.space(16.0)).width(Fill);
    if eq_enabled {
        content = content.push(
            responsive(move |size| -> Element<'static, Message> {
                let bands = column![
                    eq_curve_canvas(eq_values, true, context),
                    vertical_eq_controls(locale, eq_values, preamp, context),
                ]
                .spacing(tokens.space(8.0));
                let minimum = tokens.size(60.0) * (FREQ_LABELS.len() + 1) as f32;
                if size.width >= minimum {
                    return bands.width(Fill).into();
                }
                crate::ui::widgets::scaled_scroll(
                    scrollable(bands.width(minimum))
                        .direction(crate::ui::widgets::hidden_horizontal_scrollbar())
                        .id(iced::widget::Id::new("audio_eq_horizontal_scroll"))
                        .width(Fill),
                    tokens,
                )
                .into()
            })
            .width(Fill)
            .height(Length::Shrink),
        );
    } else {
        content = content.push(eq_curve_canvas(eq_values, false, context));
        content = content.push(
            text(locale.get(Key::AudioEngineEqualizerDisabled))
                .size(tokens.text(TextRole::Caption))
                .style(|theme| text::Style {
                    color: Some(theme::text_muted(theme)),
                }),
        );
    }
    content.into()
}

/// Audio visualization section with spectrum analyzer
struct AudioVisualization {
    channel_levels: [f32; 2],
    spectrum_db: [f32; SPECTRUM_BARS],
    sample_rate: u32,
    decay: f32,
    bars_mode: bool,
    locale: Locale,
    context: ResponsiveContext,
}

fn audio_visualization_section(view: AudioVisualization) -> Element<'static, Message> {
    let AudioVisualization {
        channel_levels: [left_level, right_level],
        spectrum_db,
        sample_rate,
        decay,
        bars_mode,
        locale,
        context,
    } = view;
    let tokens = context.tokens;

    // Section title
    let title = text(locale.get(Key::AudioEngineSpectrum).to_string())
        .size(tokens.text(TextRole::Subtitle))
        .style(|theme| text::Style {
            color: Some(theme::settings_title(theme)),
        });

    let mode_picker = spectrum_mode_picker(locale, bars_mode, context);

    // Spectrum analyzer canvas (main visualization)
    let spectrum_height = tokens.size(216.0);
    let spectrum: Element<'static, Message> = Canvas::new(SpectrumAnalyzer {
        spectrum_db,
        bars_mode,
        tokens,
    })
    .width(Fill)
    .height(Length::Fixed(spectrum_height))
    .into();

    let meter_height = spectrum_height - tokens.size(26.0);
    let meters = row![
        volume_meter_view("L", left_level, meter_height, context),
        volume_meter_view("R", right_level, meter_height, context),
    ]
    .spacing(tokens.space(8.0));

    // Decay slider
    let decay_label = text(locale.get(Key::Decay))
        .size(tokens.text(TextRole::Caption))
        .style(|theme| text::Style {
            color: Some(theme::settings_desc(theme)),
        });
    let decay_slider = slider(0.0..=0.95, decay, Message::UpdateSpectrumDecay)
        .step(0.01_f32)
        .width(Length::Fixed(tokens.size(120.0)))
        .style(move |theme, status| rem_slider_style(theme, status, tokens));

    column![
        row![title, Space::new().width(Fill), mode_picker,]
            .align_y(Alignment::Center)
            .width(Fill),
        Space::new().height(tokens.space(16.0)),
        row![meters, spectrum]
            .spacing(tokens.space(20.0))
            .width(Fill),
        Space::new().height(tokens.space(12.0)),
        row![
            decay_label,
            Space::new().width(tokens.space(8.0)),
            decay_slider,
            Space::new().width(Fill),
            text(format!(
                "{FFT_SIZE} FFT · {:.1} kHz",
                sample_rate as f32 / 1000.0
            ))
            .size(tokens.text(TextRole::Micro))
            .style(|theme| text::Style {
                color: Some(theme::text_muted(theme))
            }),
        ]
        .align_y(Alignment::Center)
        .width(Fill),
    ]
    .spacing(0)
    .width(Fill)
    .into()
}

fn volume_meter_view(
    label: &'static str,
    level: f32,
    height: f32,
    context: ResponsiveContext,
) -> Element<'static, Message> {
    let tokens = context.tokens;
    column![
        Canvas::new(VolumeMeter { level })
            .width(tokens.size(14.0))
            .height(height),
        text(label)
            .size(tokens.text(TextRole::Micro))
            .style(|theme| text::Style {
                color: Some(theme::text_muted(theme))
            }),
    ]
    .spacing(tokens.space(8.0))
    .align_x(Alignment::Center)
    .into()
}

/// Preset picker dropdown
fn preset_picker(
    locale: Locale,
    current: EqualizerPreset,
    context: ResponsiveContext,
) -> Element<'static, Message> {
    let tokens = context.tokens;
    let presets: Vec<EqualizerPreset> = EqualizerPreset::all().to_vec();

    pick_list(Some(current), presets, move |preset| {
        preset.display_name(locale).to_string()
    })
    .on_select(Message::UpdateEqualizerPreset)
    .text_size(tokens.text(TextRole::Label))
    .padding([tokens.space(8.0), tokens.space(16.0)])
    .style(move |theme, status| theme::settings_pick_list(theme, status, tokens.theme_metrics()))
    .menu_style(move |theme| theme::settings_pick_list_menu(theme, tokens.theme_metrics()))
    .into()
}

fn spectrum_mode_picker(
    locale: Locale,
    bars_mode: bool,
    context: ResponsiveContext,
) -> Element<'static, Message> {
    let tokens = context.tokens;
    let option = |bars| {
        let selected = bars == bars_mode;
        button(
            text(locale.get(if bars {
                Key::SpectrumBars
            } else {
                Key::SpectrumLine
            }))
            .size(tokens.text(TextRole::Caption)),
        )
        .padding([tokens.space(6.0), tokens.space(14.0)])
        .style(move |theme, status| {
            theme::pill_button(theme, status, selected, tokens.theme_metrics())
        })
        .on_press(Message::UpdateSpectrumBarsMode(bars))
    };
    container(row![option(true), option(false)])
        .padding(tokens.space(3.0))
        .style(move |theme| container::Style {
            background: Some(theme::pill_track(theme).into()),
            border: iced::border::rounded(tokens.theme_metrics().pill_radius),
            ..Default::default()
        })
        .into()
}

/// EQ curve visualization using Canvas
fn eq_curve_canvas(
    eq_values: [f32; 10],
    enabled: bool,
    context: ResponsiveContext,
) -> Element<'static, Message> {
    Canvas::new(EqCurve {
        enabled,
        values: eq_values,
        tokens: context.tokens,
    })
    .width(Fill)
    .height(Length::Fixed(context.tokens.size(164.0)))
    .into()
}

// ============================================================================
// Canvas Programs
// ============================================================================

/// Canvas program for drawing EQ curve
struct EqCurve {
    enabled: bool,
    values: [f32; 10],
    tokens: UiTokens,
}

impl EqCurve {
    fn hit(&self, bounds: iced::Rectangle, cursor: iced::mouse::Cursor) -> Option<usize> {
        let point = cursor.position_in(bounds)?;
        let plot = self.plot(bounds);
        let index = ((point.x - plot.x) * 9.0 / plot.width)
            .round()
            .clamp(0.0, 9.0) as usize;
        let handle = band_point(plot, index, self.values[index]);
        (self.enabled && point.distance(handle) <= self.tokens.size(16.0)).then_some(index)
    }

    fn plot(&self, bounds: iced::Rectangle) -> iced::Rectangle {
        let column_width = bounds.width / (FREQ_LABELS.len() + 1) as f32;
        iced::Rectangle {
            x: column_width * 1.5,
            y: self.tokens.size(20.0),
            width: (column_width * (FREQ_LABELS.len() - 1) as f32).max(1.0),
            height: (bounds.height - self.tokens.size(if self.enabled { 36.0 } else { 54.0 }))
                .max(1.0),
        }
    }
}

impl canvas::Program<Message> for EqCurve {
    type State = Option<usize>;

    fn mouse_interaction(
        &self,
        dragging: &Self::State,
        bounds: iced::Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> iced::mouse::Interaction {
        if self.enabled && (dragging.is_some() || self.hit(bounds, cursor).is_some()) {
            iced::mouse::Interaction::ResizingVertically
        } else {
            iced::mouse::Interaction::default()
        }
    }

    fn update(
        &self,
        dragging: &mut Self::State,
        event: &canvas::Event,
        bounds: iced::Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        use iced::mouse::{Button, Event};
        use iced::touch::Event as Touch;
        if !self.enabled {
            *dragging = None;
            return None;
        }
        let plot = self.plot(bounds);
        match event {
            canvas::Event::Mouse(Event::ButtonPressed(Button::Left))
            | canvas::Event::Touch(Touch::FingerPressed { .. }) => {
                let cursor = match event {
                    canvas::Event::Touch(Touch::FingerPressed { position, .. }) => {
                        iced::mouse::Cursor::Available(*position)
                    }
                    _ => cursor,
                };
                *dragging = Some(self.hit(bounds, cursor)?);
                Some(canvas::Action::request_redraw().and_capture())
            }
            canvas::Event::Mouse(Event::CursorMoved { position })
            | canvas::Event::Touch(Touch::FingerMoved { position, .. }) => {
                let index = (*dragging)?;
                let gain = 12.0 - (position.y - bounds.y - plot.y) * 24.0 / plot.height;
                let mut values = self.values;
                values[index] = (gain.clamp(-12.0, 12.0) * 2.0).round() / 2.0;
                if values == self.values {
                    return Some(canvas::Action::capture());
                }
                Some(canvas::Action::publish(Message::UpdateEqualizerValues(values)).and_capture())
            }
            canvas::Event::Mouse(Event::ButtonReleased(Button::Left))
            | canvas::Event::Touch(Touch::FingerLifted { .. } | Touch::FingerLost { .. })
                if dragging.take().is_some() =>
            {
                Some(canvas::Action::request_redraw().and_capture())
            }
            canvas::Event::Window(iced::window::Event::Unfocused) => {
                *dragging = None;
                None
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        dragging: &Self::State,
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: iced::Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let plot = self.plot(bounds);
        let bottom = plot.y + plot.height;
        let color = if self.enabled {
            theme::accent(theme)
        } else {
            theme::text_muted(theme).scale_alpha(0.55)
        };
        for gain in [-12, -6, 0, 6, 12] {
            let start = band_point(plot, 0, gain as f32);
            let end = band_point(plot, 9, gain as f32);
            frame.stroke(
                &Path::line(start, end),
                Stroke::default().with_color(theme::text_muted(theme).scale_alpha(if gain == 0 {
                    0.35
                } else {
                    0.13
                })),
            );
            frame.fill_text(Text {
                content: if gain == 0 {
                    "0".into()
                } else {
                    format!("{gain:+}")
                },
                position: Point::new(plot.x / 3.0, start.y),
                align_x: iced::alignment::Horizontal::Center.into(),
                align_y: iced::alignment::Vertical::Center,
                color: theme::text_muted(theme),
                size: iced::Pixels(self.tokens.size(10.0)),
                ..Default::default()
            });
        }
        let points: [Point; 10] =
            std::array::from_fn(|index| band_point(plot, index, self.values[index]));
        let curve = |fill| {
            Path::new(|builder| {
                builder.move_to(points[0]);
                for index in 0..9 {
                    let start = points[index];
                    let end = points[index + 1];
                    let previous = points[index.saturating_sub(1)];
                    let next = points[(index + 2).min(9)];
                    let offset = (end.x - start.x) / 3.0;
                    builder.bezier_curve_to(
                        Point::new(
                            start.x + offset,
                            (start.y + (end.y - previous.y) / 6.0).clamp(plot.y, bottom),
                        ),
                        Point::new(
                            end.x - offset,
                            (end.y - (next.y - start.y) / 6.0).clamp(plot.y, bottom),
                        ),
                        end,
                    );
                }
                if fill {
                    builder.line_to(Point::new(points[9].x, bottom));
                    builder.line_to(Point::new(plot.x, bottom));
                    builder.close();
                }
            })
        };
        draw_curve(
            &mut frame,
            curve(true),
            curve(false),
            bottom,
            |_| color,
            self.tokens,
        );
        let focused = dragging.or_else(|| self.hit(bounds, cursor));
        for (index, point) in points.into_iter().enumerate() {
            let active = self.enabled && focused == Some(index);
            if active {
                frame.fill(
                    &Path::circle(point, self.tokens.size(12.0)),
                    color.scale_alpha(0.2),
                );
            }
            let dot = Path::circle(point, self.tokens.size(if active { 6.0 } else { 4.5 }));
            frame.fill(&dot, theme::background(theme));
            frame.stroke(
                &dot,
                Stroke::default()
                    .with_color(color)
                    .with_width(self.tokens.size(2.0)),
            );
            if !self.enabled && (plot.width > self.tokens.size(330.0) || index % 2 == 0) {
                frame.fill_text(Text {
                    content: FREQ_LABELS[index].into(),
                    position: Point::new(point.x, bottom + self.tokens.size(10.0)),
                    align_x: iced::alignment::Horizontal::Center.into(),
                    size: iced::Pixels(self.tokens.size(11.0)),
                    color: theme::text_muted(theme),
                    ..Default::default()
                });
            }
        }
        vec![frame.into_geometry()]
    }
}

fn band_point(plot: iced::Rectangle, index: usize, gain: f32) -> Point {
    Point::new(
        plot.x + index as f32 * plot.width / 9.0,
        plot.y + (12.0 - gain) * plot.height / 24.0,
    )
}

fn draw_curve(
    frame: &mut Frame,
    area: Path,
    line: Path,
    bottom: f32,
    color: impl Fn(f32) -> Color,
    tokens: UiTokens,
) {
    let gradient = |alpha: f32, fade: bool| {
        let mut ramp = canvas::gradient::Linear::new(Point::new(0.0, bottom), Point::ORIGIN);
        for level in [0.0, 0.5, 0.8, 1.0] {
            let opacity = if fade { alpha * level } else { alpha };
            ramp = ramp.add_stop(level, color(level).scale_alpha(opacity));
        }
        ramp
    };
    frame.fill(&area, gradient(0.38, true));
    for (width, opacity) in [(7.0, 0.1), (2.0, 1.0)] {
        frame.stroke(
            &line,
            Stroke {
                style: canvas::Style::Gradient(gradient(opacity, false).into()),
                width: tokens.size(width),
                ..Default::default()
            },
        );
    }
}

struct VolumeMeter {
    level: f32,
}

fn display_blend(elapsed: f32) -> f32 {
    1.0 - (-elapsed / 0.025).exp()
}

fn release_level(level: f32, elapsed: f32) -> f32 {
    ((level + 0.08) * (-4.5 * elapsed).exp() - 0.08).max(0.0)
}

fn release_redraw(event: &canvas::Event, last: Option<Instant>) -> Option<canvas::Action<Message>> {
    let canvas::Event::Window(iced::window::Event::RedrawRequested(now)) = event else {
        return None;
    };
    (now.saturating_duration_since(last?).as_secs_f32() < 1.0).then(canvas::Action::request_redraw)
}

impl canvas::Program<Message> for VolumeMeter {
    type State = Cell<Option<(Instant, f32)>>;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        _: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let (last, level) = state.get()?;
        if self.level <= 0.0 && level > 0.0 {
            return release_redraw(event, Some(last));
        }
        None
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let radius = (bounds.width / 2.0).into();
        frame.fill(
            &Path::rounded_rectangle(Point::ORIGIN, bounds.size(), radius),
            theme::text_muted(theme).scale_alpha(0.12),
        );
        let target = ((20.0 * self.level.max(0.001).log10() + 60.0) / 60.0).clamp(0.0, 1.0);
        let now = Instant::now();
        let level = match state.get() {
            Some((last, previous)) => {
                let elapsed = now.duration_since(last).as_secs_f32();
                if self.level <= 0.0 {
                    release_level(previous, elapsed)
                } else {
                    previous + (target - previous) * display_blend(elapsed)
                }
            }
            _ => target,
        };
        state.set(Some((now, level)));
        let height = bounds.height * level;
        if height > 0.0 {
            frame.fill(
                &Path::rounded_rectangle(
                    Point::new(0.0, bounds.height - height),
                    iced::Size::new(bounds.width, height),
                    radius,
                ),
                canvas::gradient::Linear::new(Point::new(0.0, bounds.height), Point::ORIGIN)
                    .add_stop(0.0, theme::success(theme))
                    .add_stop(0.55, theme::success(theme))
                    .add_stop(0.65, theme::warning(theme))
                    .add_stop(0.80, theme::warning(theme))
                    .add_stop(0.90, theme::danger(theme))
                    .add_stop(1.0, theme::danger(theme)),
            );
        }
        vec![frame.into_geometry()]
    }
}

struct SpectrumAnalyzer {
    spectrum_db: [f32; SPECTRUM_BARS],
    bars_mode: bool,
    tokens: UiTokens,
}

#[derive(Default)]
struct SpectrumBand {
    level: f32,
    peak: f32,
    hold: f32,
}

impl SpectrumBand {
    fn release(&mut self, elapsed: f32) {
        self.level = release_level(self.level, elapsed);
        self.hold = 0.0;
        self.peak = (self.peak - elapsed * 1.25).max(self.level);
    }
}

#[derive(Default)]
struct SpectrumState {
    last: Option<Instant>,
    bands: Vec<SpectrumBand>,
}

impl canvas::Program<Message> for SpectrumAnalyzer {
    type State = RefCell<SpectrumState>;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        _: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        if !matches!(
            event,
            canvas::Event::Window(iced::window::Event::RedrawRequested(_))
        ) || self.spectrum_db.iter().any(|db| *db > -60.0)
        {
            return None;
        }
        let history = state.get_mut();
        if history
            .bands
            .iter()
            .any(|band| band.level > 0.0 || (self.bars_mode && band.peak > 0.0))
        {
            return release_redraw(event, history.last);
        }
        None
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let width = bounds.width;
        let height = bounds.height - self.tokens.size(26.0);
        let muted = theme::text_muted(theme);
        for step in 1..4 {
            let offset = height * step as f32 / 4.0;
            frame.stroke(
                &Path::line(Point::new(0.0, offset), Point::new(width, offset)),
                Stroke::default().with_color(muted.scale_alpha(0.13)),
            );
        }
        for (index, freq) in [20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000]
            .into_iter()
            .enumerate()
        {
            if width < self.tokens.size(440.0) && matches!(index, 1 | 3 | 5 | 7 | 8) {
                continue;
            }
            let offset = width * (freq as f32 / 20.0).log10() / 3.0;
            frame.fill_text(Text {
                content: if freq >= 1000 {
                    format!("{}k", freq / 1000)
                } else {
                    freq.to_string()
                },
                position: Point::new(offset, height + self.tokens.size(8.0)),
                align_x: match index {
                    0 => iced::alignment::Horizontal::Left,
                    9 => iced::alignment::Horizontal::Right,
                    _ => iced::alignment::Horizontal::Center,
                }
                .into(),
                size: iced::Pixels(self.tokens.size(10.0)),
                color: muted,
                ..Default::default()
            });
        }
        let count = ((width / self.tokens.size(7.0)) as usize).clamp(2, SPECTRUM_BARS);
        let pitch = width / count as f32;
        let gap = self.tokens.size(2.0).min(pitch * 0.3);
        let bar_width = pitch - gap;
        let mut history = state.borrow_mut();
        let now = Instant::now();
        let elapsed = history
            .last
            .replace(now)
            .map_or(0.0, |last| now.duration_since(last).as_secs_f32());
        let silent = self.spectrum_db.iter().all(|db| *db <= -60.0);
        let reset = history.bands.len() != count || elapsed > 1.0;
        if reset {
            history.bands.clear();
            history.bands.resize_with(count, SpectrumBand::default);
        }
        let blend = if reset { 1.0 } else { display_blend(elapsed) };
        let extent =
            |level: f32| (level * (height - self.tokens.size(6.0))).max(self.tokens.size(2.0));
        for (index, band) in history.bands.iter_mut().enumerate() {
            if silent {
                band.release(elapsed);
                continue;
            }
            let bins = &self.spectrum_db
                [index * SPECTRUM_BARS / count..(index + 1) * SPECTRUM_BARS / count];
            let db = bins.iter().copied().fold(-60.0, f32::max);
            let target = spectrum_level(db);
            band.level += (target - band.level) * blend;
            let fall = (elapsed - band.hold).max(0.0);
            band.hold = (band.hold - elapsed).max(0.0);
            band.peak -= fall * 0.55;
            if target >= band.peak {
                band.peak = target;
                band.hold = 0.4;
            }
        }
        let left = |index: usize| index as f32 * pitch + gap / 2.0;
        if self.bars_mode {
            let radius = iced::border::top((bar_width / 2.0).min(self.tokens.size(3.0)));
            const COLOR_STEPS: usize = 40;
            let mut groups: [Option<canvas::path::Builder>; COLOR_STEPS + 1] =
                std::array::from_fn(|_| None);
            for (index, band) in history.bands.iter().enumerate() {
                let bar_height = extent(band.level);
                let step = (band.level * COLOR_STEPS as f32).round() as usize;
                groups[step]
                    .get_or_insert_with(canvas::path::Builder::new)
                    .rounded_rectangle(
                        Point::new(left(index), height - bar_height),
                        iced::Size::new(bar_width, bar_height),
                        radius,
                    );
            }
            for (step, group) in groups.into_iter().enumerate() {
                if let Some(builder) = group {
                    let color = theme::palette::meter(theme, step as f32 / COLOR_STEPS as f32);
                    frame.fill(&builder.build(), color);
                }
            }
            if history.bands.iter().any(|band| band.peak > 0.0) {
                let peaks = Path::new(|builder| {
                    for (index, band) in history.bands.iter().enumerate() {
                        if band.peak > 0.0 {
                            builder.rectangle(
                                Point::new(
                                    left(index),
                                    height - extent(band.peak) - self.tokens.size(4.0),
                                ),
                                iced::Size::new(bar_width, self.tokens.size(1.5)),
                            );
                        }
                    }
                });
                frame.fill(&peaks, theme::text_primary(theme).scale_alpha(0.72));
            }
        } else {
            let points: Vec<_> = history
                .bands
                .iter()
                .enumerate()
                .map(|(index, band)| {
                    Point::new(left(index) + bar_width / 2.0, height - extent(band.level))
                })
                .collect();
            let curve = |fill| {
                Path::new(|builder| {
                    builder.move_to(Point::new(0.0, points[0].y));
                    for pair in points.windows(2) {
                        builder.quadratic_curve_to(
                            pair[0],
                            Point::new(
                                (pair[0].x + pair[1].x) / 2.0,
                                (pair[0].y + pair[1].y) / 2.0,
                            ),
                        );
                    }
                    builder.line_to(Point::new(width, points[count - 1].y));
                    if fill {
                        builder.line_to(Point::new(width, height));
                        builder.line_to(Point::new(0.0, height));
                        builder.close();
                    }
                })
            };
            draw_curve(
                &mut frame,
                curve(true),
                curve(false),
                height,
                |level| theme::palette::meter(theme, level),
                self.tokens,
            );
        }
        vec![frame.into_geometry()]
    }
}

fn format_db(value: f32) -> String {
    format!("{value:+.1}")
}

fn vertical_eq_controls(
    locale: Locale,
    eq_values: [f32; 10],
    preamp: f32,
    context: ResponsiveContext,
) -> Element<'static, Message> {
    let mut controls: Vec<Element<'static, Message>> = Vec::with_capacity(FREQ_LABELS.len() + 1);
    controls.push(vertical_slider_band(
        locale.get(Key::Preamp),
        preamp,
        Message::UpdateEqualizerPreamp,
        context,
    ));
    for (index, value) in eq_values.into_iter().enumerate() {
        let label = FREQ_LABELS[index];
        let values = eq_values;
        controls.push(vertical_slider_band(
            label,
            value,
            move |new_value| {
                let mut next = values;
                next[index] = new_value;
                Message::UpdateEqualizerValues(next)
            },
            context,
        ));
    }

    row(controls).align_y(Alignment::Start).width(Fill).into()
}

fn vertical_slider_band<F>(
    label: &'static str,
    value: f32,
    on_change: F,
    context: ResponsiveContext,
) -> Element<'static, Message>
where
    F: Fn(f32) -> Message + 'static,
{
    let tokens = context.tokens;
    column![
        text(format_db(value))
            .size(tokens.text(TextRole::Caption))
            .style(move |theme| text::Style {
                color: Some(if value != 0.0 {
                    theme::accent(theme)
                } else {
                    theme::settings_value(theme)
                }),
            }),
        vertical_slider(-12.0..=12.0, value, tokens, on_change)
            .step(0.5)
            .width(tokens.size(40.0))
            .height(tokens.size(132.0)),
        text(label)
            .size(tokens.text(TextRole::Caption))
            .style(|theme| text::Style {
                color: Some(theme::settings_desc(theme)),
            }),
    ]
    .spacing(tokens.space(4.0))
    .align_x(Alignment::Center)
    .width(Fill)
    .into()
}

/// Preserve iced's slider palette while resolving its default visual geometry
/// through the application root rem.
fn rem_slider_style(theme: &Theme, status: slider::Status, tokens: UiTokens) -> slider::Style {
    let mut style = slider::default(theme, status);
    style.rail.width = tokens.size(4.0);
    style.rail.border.radius = tokens.size(2.0).into();
    style.handle.shape = slider::HandleShape::Circle {
        radius: tokens.size(7.0),
    };
    style
}

#[cfg(test)]
mod tests {
    use super::*;
    use canvas::Program;
    use iced::mouse::{Button, Cursor, Event};

    #[test]
    fn spectrum_preserves_color_headroom_above_zero_db() {
        assert_eq!(spectrum_level(-60.0), 0.0);
        assert_eq!(spectrum_level(-24.0), 0.5);
        assert!(spectrum_level(0.0) < spectrum_level(12.0));
        assert_eq!(spectrum_level(12.0), 1.0);
        for dark in [false, true] {
            let theme = theme::application(dark);
            let color = |db| theme::palette::meter(&theme, spectrum_level(db));
            assert_ne!(color(-48.0), color(-24.0));
            assert_ne!(color(-24.0), color(0.0));
            assert_eq!(color(12.0), theme::palette::meter(&theme, 1.0));
        }
    }

    #[test]
    fn pause_releases_levels_and_peaks_then_stops_redrawing() {
        let now = Instant::now();
        let event = canvas::Event::Window(iced::window::Event::RedrawRequested(now));
        let analyzer = SpectrumAnalyzer {
            spectrum_db: [-60.0; SPECTRUM_BARS],
            bars_mode: true,
            tokens: UiTokens::default(),
        };
        let mut state = RefCell::new(SpectrumState {
            last: Some(now),
            bands: vec![SpectrumBand {
                level: 0.8,
                peak: 1.0,
                hold: 0.4,
            }],
        });
        let redraw = |state: &mut RefCell<SpectrumState>| {
            analyzer
                .update(
                    state,
                    &event,
                    iced::Rectangle::default(),
                    Cursor::Unavailable,
                )
                .is_some()
        };
        let band = &mut state.get_mut().bands[0];
        band.release(1.0 / 60.0);
        assert!(band.level > 0.0 && band.level < 0.8);
        assert!(band.peak > band.level);
        assert!(redraw(&mut state));
        state.get_mut().bands[0].release(0.6);
        assert_eq!(state.get_mut().bands[0].level, 0.0);
        assert!(redraw(&mut state));
        state.get_mut().bands[0].release(0.3);
        assert!(!redraw(&mut state));
    }

    #[test]
    fn spectrum_moves_between_audio_blocks_at_different_refresh_rates() {
        let advance = |frames: usize, seconds: f32| {
            let blend = display_blend(seconds / frames as f32);
            (0..frames).fold(0.0, |level, _| level + (1.0 - level) * blend)
        };
        let first = advance(1, 1.0 / 60.0);
        let second = advance(2, 2.0 / 60.0);
        assert!(first > 0.0 && second > first && second < 1.0);
        assert!((second - advance(4, 4.0 / 120.0)).abs() < 0.0001);
    }

    #[test]
    fn curve_handles_center_over_the_ten_bands_after_preamp() {
        let curve = EqCurve {
            enabled: true,
            values: [0.0; 10],
            tokens: UiTokens::default(),
        };
        for width in [660.0, 793.0, 1541.0] {
            let plot = curve.plot(iced::Rectangle::new(
                Point::ORIGIN,
                iced::Size::new(width, 164.0),
            ));
            for index in 0..10 {
                let center = (index as f32 + 1.5) * width / 11.0;
                assert!((band_point(plot, index, 0.0).x - center).abs() < 0.001);
            }
        }
    }

    #[test]
    fn drag_changes_only_the_selected_band_and_clamps_gain() {
        let mut curve = EqCurve {
            enabled: false,
            values: [0.0; 10],
            tokens: UiTokens::default(),
        };
        let bounds = iced::Rectangle::new(Point::new(120.0, 240.0), iced::Size::new(660.0, 164.0));
        let handle_cursor = |plot| {
            let handle = band_point(plot, 4, 0.0);
            Cursor::Available(Point::new(bounds.x + handle.x, bounds.y + handle.y))
        };
        let cursor = handle_cursor(curve.plot(bounds));
        let press = canvas::Event::Mouse(Event::ButtonPressed(Button::Left));
        let mut state = None;
        assert!(curve.update(&mut state, &press, bounds, cursor).is_none());
        curve.enabled = true;
        let plot = curve.plot(bounds);
        let cursor = handle_cursor(plot);
        curve.update(&mut state, &press, bounds, cursor).unwrap();
        for (gain, expected) in [(15.0, 12.0), (2.3, 2.5), (-16.0, -12.0)] {
            let position = Point::new(bounds.x, bounds.y + band_point(plot, 0, gain).y);
            let event = canvas::Event::Mouse(Event::CursorMoved { position });
            let action = curve.update(&mut state, &event, bounds, cursor).unwrap();
            let Some(Message::UpdateEqualizerValues(values)) = action.into_inner().0 else {
                panic!("missing equalizer update");
            };
            let mut bands = [0.0; 10];
            bands[4] = expected;
            assert_eq!(values, bands);
        }
        let release = canvas::Event::Mouse(Event::ButtonReleased(Button::Left));
        curve.update(&mut state, &release, bounds, cursor).unwrap();
        assert_eq!(state, None);
    }
}
