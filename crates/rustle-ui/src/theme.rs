//! Theme system for the music streaming application
//! Supports both dark and light modes with consistent color palette

use iced::font::Weight;
use iced::widget::{button, container, pick_list, scrollable, text_input};
use iced::{Background, Border, Color, Shadow, Theme, Vector};
pub mod decoration;
pub mod palette;
pub use palette::{application, colors};

/// Bold UI weight tuned for the native platform's default sans-serif family.
#[cfg(target_os = "macos")]
pub const BOLD_WEIGHT: Weight = Weight::Semibold;

#[cfg(not(target_os = "macos"))]
pub const BOLD_WEIGHT: Weight = Weight::Bold;

/// Medium UI weight tuned for the native platform's default sans-serif family.
#[cfg(target_os = "macos")]
pub const MEDIUM_WEIGHT: Weight = Weight::Medium;

#[cfg(not(target_os = "macos"))]
pub const MEDIUM_WEIGHT: Weight = Weight::Normal;

// ============================================================================
// Typography
// ============================================================================

/// 1080P reference sizes; production callers resolve these through
/// `UiTokens::text` instead of passing them directly to iced.
pub const TEXT_SIZE_MICRO: f32 = 10.0;
pub const TEXT_SIZE_CAPTION: f32 = 12.0;
pub const TEXT_SIZE_LABEL: f32 = 13.0;
pub const TEXT_SIZE_BODY: f32 = 14.0;
pub const TEXT_SIZE_BODY_LARGE: f32 = 16.0;
pub const TEXT_SIZE_SUBTITLE: f32 = 18.0;
pub const TEXT_SIZE_TITLE: f32 = 24.0;
pub const TEXT_SIZE_TITLE_LARGE: f32 = 28.0;
pub const TEXT_SIZE_HERO: f32 = 32.0;
pub const TEXT_SIZE_DISPLAY: f32 = 48.0;

// ============================================================================
// Layout
// ============================================================================

/// 1080P reference height resolved by the shared chrome token.
pub const TOP_BAR_HEIGHT: f32 = 68.0;
pub const TOP_BAR_BACKGROUND_ALPHA: f32 = 0.78;
/// 1080P reference width of Iced's default vertical scrollbar at the right edge.
pub const TOP_BAR_SCROLLBAR_GUTTER_WIDTH: f32 = 10.0;

/// Root-rem-resolved dimensions shared by reusable theme style callbacks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeMetrics {
    pub small_radius: f32,
    pub medium_radius: f32,
    pub large_radius: f32,
    pub pill_radius: f32,
    pub border_width: f32,
    pub popup_shadow_offset_y: f32,
    pub popup_shadow_blur: f32,
}

// ============================================================================
// Color Palette - Dynamic based on theme
// ============================================================================

/// Check if theme is dark mode
fn is_dark(theme: &Theme) -> bool {
    theme.palette().is_dark
}

/// Public function to check if theme is dark mode
pub fn is_dark_theme(theme: &Theme) -> bool {
    is_dark(theme)
}

/// Get background color based on theme
pub fn background(theme: &Theme) -> Color {
    colors(theme).canvas
}

/// Translucent background used by the fixed top-bar overlay.
pub fn top_bar_background(theme: &Theme) -> Color {
    let mut color = background(theme);
    color.a = TOP_BAR_BACKGROUND_ALPHA;
    color
}

/// Get sidebar color based on theme
pub fn sidebar_bg(theme: &Theme) -> Color {
    colors(theme).sidebar
}

/// Get surface color based on theme
pub fn surface(theme: &Theme) -> Color {
    colors(theme).surface
}

/// Get border color based on theme
pub fn border_color(theme: &Theme) -> Color {
    colors(theme).border
}

/// Get muted text color based on theme
pub fn text_muted(theme: &Theme) -> Color {
    colors(theme).muted
}

/// Get secondary text color based on theme
pub fn text_secondary(theme: &Theme) -> Color {
    colors(theme).secondary
}

/// Get primary text color based on theme
pub fn text_primary(theme: &Theme) -> Color {
    colors(theme).text
}

/// Return the RGB portion of a color without carrying its alpha channel.
///
/// SVG color filters do not consistently apply the alpha component as
/// transparency across renderers. Callers that need translucent SVGs should
/// use this for the tint and the SVG widget's `opacity` field for alpha.
#[inline]
pub fn opaque_color(color: Color) -> Color {
    crate::color::with_alpha(color, 1.0)
}

/// Theme-resolved cyan-teal brand and paired foreground.
pub fn accent(theme: &Theme) -> Color {
    colors(theme).accent
}
pub fn accent_hover(theme: &Theme) -> Color {
    colors(theme).accent_hover
}
pub fn on_accent(theme: &Theme) -> Color {
    colors(theme).on_accent
}
pub fn accent_subtle(theme: &Theme) -> Color {
    colors(theme).accent_subtle
}
pub fn disabled(theme: &Theme) -> Color {
    text_muted(theme).scale_alpha(0.5)
}
/// Neutral OKLCH endpoint L=1, for artwork foregrounds and white overlays.
pub fn white(alpha: f32) -> Color {
    crate::color::with_alpha(Color::WHITE, alpha)
}
/// Neutral OKLCH endpoint L=0, for scrims and shadows.
pub fn black(alpha: f32) -> Color {
    crate::color::with_alpha(Color::BLACK, alpha)
}

/// Dynamic surface hover color based on theme
pub fn surface_hover(theme: &Theme) -> Color {
    colors(theme).hover
}

// ============================================================================
// Container Styles
// ============================================================================

/// Main content area background
pub fn main_content(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(background(theme))),
        text_color: Some(text_primary(theme)),
        ..Default::default()
    }
}

/// Sidebar background
pub fn sidebar(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(sidebar_bg(theme))),
        text_color: Some(text_primary(theme)),
        ..Default::default()
    }
}

/// Login popup container
pub fn login_popup(theme: &Theme, metrics: ThemeMetrics) -> container::Style {
    container::Style {
        background: Some(Background::Color(surface(theme))),
        text_color: Some(text_primary(theme)),
        border: Border {
            radius: metrics.large_radius.into(),
            width: metrics.border_width,
            color: border_color(theme),
        },
        shadow: Shadow {
            color: black(0.5),
            offset: Vector::new(0.0, metrics.popup_shadow_offset_y),
            blur_radius: metrics.popup_shadow_blur,
        },
        ..Default::default()
    }
}

// ============================================================================
// Button Styles
// ============================================================================

/// Primary button style
pub fn primary_button(
    theme: &Theme,
    status: button::Status,
    metrics: ThemeMetrics,
) -> button::Style {
    let base = button::Style {
        background: Some(Background::Color(accent(theme))),
        text_color: on_accent(theme),
        border: Border {
            radius: metrics.pill_radius.into(),
            ..Default::default()
        },
        ..Default::default()
    };

    match status {
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(accent_hover(theme))),
            ..base
        },
        button::Status::Pressed => button::Style {
            background: Some(Background::Color(colors(theme).accent_pressed)),
            ..base
        },
        button::Status::Disabled => button::Style {
            background: Some(Background::Color(accent_subtle(theme))),
            text_color: disabled(theme),
            ..base
        },
        _ => base,
    }
}

pub fn pill_track(theme: &Theme) -> Color {
    surface(theme)
}

pub fn pill_button(
    theme: &Theme,
    status: button::Status,
    selected: bool,
    metrics: ThemeMetrics,
) -> button::Style {
    let background = match status {
        button::Status::Disabled => surface(theme),
        button::Status::Pressed => lerp_color(accent_subtle(theme), accent(theme), 0.18),
        button::Status::Hovered if selected => {
            lerp_color(accent_subtle(theme), accent(theme), 0.08)
        }
        button::Status::Hovered => surface_hover(theme),
        button::Status::Active if selected => accent_subtle(theme),
        button::Status::Active => Color::TRANSPARENT,
    };
    button::Style {
        background: Some(background.into()),
        text_color: match status {
            button::Status::Disabled => disabled(theme),
            button::Status::Active if !selected => text_secondary(theme),
            _ => accent(theme),
        },
        border: iced::border::rounded(metrics.pill_radius),
        ..Default::default()
    }
}

pub fn secondary_button(
    theme: &Theme,
    status: button::Status,
    metrics: ThemeMetrics,
) -> button::Style {
    pill_button(theme, status, true, metrics)
}

/// Text button (no background, just text color change on hover)
pub fn text_button(theme: &Theme, status: button::Status) -> button::Style {
    let base = button::Style {
        background: Some(Background::Color(Color::TRANSPARENT)),
        text_color: text_secondary(theme),
        border: Border::default(),
        ..Default::default()
    };

    match status {
        button::Status::Hovered => button::Style {
            text_color: text_primary(theme),
            ..base
        },
        _ => base,
    }
}

/// Danger button (red for destructive actions)
pub fn danger_button(
    theme: &Theme,
    status: button::Status,
    metrics: ThemeMetrics,
) -> button::Style {
    let base = button::Style {
        background: Some(Background::Color(danger(theme))),
        text_color: palette::on_color(danger(theme)),
        border: Border {
            radius: metrics.pill_radius.into(),
            ..Default::default()
        },
        ..Default::default()
    };

    match status {
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(danger_hover(theme))),
            ..base
        },
        _ => base,
    }
}

/// Hover background color based on theme
pub fn hover_bg(theme: &Theme) -> Color {
    if is_dark(theme) {
        white(0.12)
    } else {
        black(0.08)
    }
}

/// Play button hover color - slightly lighter/darker than text_primary
pub fn play_button_hover(theme: &Theme) -> Color {
    lerp_color(text_primary(theme), text_secondary(theme), 0.25)
}

/// Surface elevated color (for cards, popups)
pub fn surface_elevated(theme: &Theme) -> Color {
    colors(theme).raised
}

/// Surface container color (for input fields, panels)
pub fn surface_container(theme: &Theme) -> Color {
    colors(theme).surface
}

/// Danger/error color
pub fn danger(theme: &Theme) -> Color {
    colors(theme).danger
}

/// Danger hover color
pub fn danger_hover(theme: &Theme) -> Color {
    colors(theme).danger_hover
}

/// Success color
pub fn success(theme: &Theme) -> Color {
    colors(theme).success
}

/// Warning color
pub fn warning(theme: &Theme) -> Color {
    colors(theme).warning
}

/// Info color
pub fn info(theme: &Theme) -> Color {
    colors(theme).info
}

/// Divider/separator color
pub fn divider(theme: &Theme) -> Color {
    if is_dark(theme) {
        white(0.1)
    } else {
        black(0.1)
    }
}

/// Overlay backdrop color
pub fn overlay_backdrop(theme: &Theme, opacity: f32) -> Color {
    if is_dark(theme) {
        black(opacity)
    } else {
        black(opacity * 0.7)
    }
}

/// Navigation menu item - inactive
pub fn nav_item(theme: &Theme, status: button::Status, metrics: ThemeMetrics) -> button::Style {
    let base = button::Style {
        background: Some(Background::Color(Color::TRANSPARENT)),
        text_color: text_muted(theme),
        border: Border {
            radius: metrics.medium_radius.into(),
            ..Default::default()
        },
        ..Default::default()
    };

    match status {
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(hover_bg(theme))),
            text_color: text_primary(theme),
            ..base
        },
        _ => base,
    }
}

/// Transparent button - no background, no hover effect (for icon buttons with custom hover)
pub fn transparent_btn(theme: &Theme, _status: button::Status) -> button::Style {
    button::Style {
        background: Some(Background::Color(Color::TRANSPARENT)),
        text_color: text_primary(theme),
        border: Border::default(),
        ..Default::default()
    }
}

/// Danger button (for destructive actions)
pub fn button_danger(
    theme: &Theme,
    status: button::Status,
    metrics: ThemeMetrics,
) -> button::Style {
    danger_button(theme, status, metrics)
}

// ============================================================================
// Text Input Styles
// ============================================================================

// ============================================================================
// Scrollable Styles
// ============================================================================

// ============================================================================
// Pick List (Dropdown) Styles
// ============================================================================

pub fn settings_pick_list(
    theme: &Theme,
    status: pick_list::Status,
    metrics: ThemeMetrics,
) -> pick_list::Style {
    let (background, foreground, outline) = match status {
        pick_list::Status::Active => (surface(theme), text_primary(theme), Color::TRANSPARENT),
        pick_list::Status::Hovered => (
            surface_hover(theme),
            text_primary(theme),
            border_color(theme),
        ),
        pick_list::Status::Opened { .. } => (accent_subtle(theme), accent(theme), accent(theme)),
        pick_list::Status::Disabled => (surface(theme), disabled(theme), Color::TRANSPARENT),
    };
    pick_list::Style {
        text_color: foreground,
        placeholder_color: text_muted(theme),
        handle_color: foreground,
        background: background.into(),
        border: Border {
            radius: metrics.pill_radius.into(),
            width: metrics.border_width,
            color: outline,
        },
    }
}

pub fn settings_pick_list_menu(theme: &Theme, metrics: ThemeMetrics) -> iced::overlay::menu::Style {
    iced::overlay::menu::Style {
        text_color: text_primary(theme),
        background: Background::Color(surface_elevated(theme)),
        border: Border {
            radius: metrics.large_radius.into(),
            width: metrics.border_width,
            color: border_color(theme),
        },
        selected_text_color: accent(theme),
        selected_background: Background::Color(accent_subtle(theme)),
        shadow: Shadow {
            color: shadow_color(theme),
            offset: Vector::new(0.0, metrics.popup_shadow_offset_y),
            blur_radius: metrics.popup_shadow_blur,
        },
    }
}

// ============================================================================
// Scrollable Styles
// ============================================================================

/// Scrollbar style for main content
pub fn dark_scrollable(
    theme: &Theme,
    _status: scrollable::Status,
    metrics: ThemeMetrics,
) -> scrollable::Style {
    let scrollbar = scrollable::Rail {
        background: Some(Background::Color(Color::TRANSPARENT)),
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(border_color(theme)),
            border: Border {
                radius: metrics.small_radius.into(),
                ..Default::default()
            },
        },
    };

    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: scrollbar,
        horizontal_rail: scrollbar,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: Background::Color(surface(theme)),
            border: Border::default(),
            shadow: Shadow::default(),
            icon: text_muted(theme),
        },
    }
}

// ============================================================================
// Theme-aware color helpers for components
// ============================================================================

/// Panel background (queue panel, popups)
pub fn panel_bg(theme: &Theme) -> Color {
    colors(theme).raised
}

/// Panel border color
pub fn panel_border(theme: &Theme) -> Color {
    colors(theme).border
}

/// Shadow color for panels
pub fn shadow_color(theme: &Theme) -> Color {
    if is_dark(theme) {
        black(0.5)
    } else {
        black(0.15)
    }
}

/// Player bar background
pub fn player_bar_bg(theme: &Theme) -> Color {
    sidebar_bg(theme)
}

/// Top border color used by the player bar and matching sidebar footer separator
pub fn player_bar_border(theme: &Theme) -> Color {
    colors(theme).border
}

/// Header text color (slightly dimmed)
pub fn header_text(theme: &Theme) -> Color {
    colors(theme).secondary
}

/// Dimmed text color (for indices, durations)
pub fn dimmed_text(theme: &Theme) -> Color {
    colors(theme).muted
}

/// Icon color (muted)
pub fn icon_muted(theme: &Theme) -> Color {
    colors(theme).muted
}

/// Hover background with alpha
pub fn hover_bg_alpha(theme: &Theme, alpha: f32) -> Color {
    if is_dark(theme) {
        white(alpha)
    } else {
        black(alpha * 0.7)
    }
}

/// Interpolate between two colors for animated UI state transitions.
pub fn lerp_color(from: Color, to: Color, progress: f32) -> Color {
    crate::color::mix(from, to, progress)
}

/// Animated text color based on progress (for hover animations)
pub fn animated_text(theme: &Theme, progress: f32) -> Color {
    lerp_color(text_secondary(theme), text_primary(theme), progress)
}

/// Animated brightness for sidebar items
pub fn animated_brightness(theme: &Theme, progress: f32) -> Color {
    lerp_color(text_secondary(theme), text_primary(theme), progress)
}

/// Close button hover (muted red adapted to the active theme)
pub fn close_button_hover(theme: &Theme) -> Color {
    crate::color::with_alpha(lerp_color(surface(theme), danger(theme), 0.22), 0.92)
}

/// Spectrum meter colors
pub fn spectrum_green() -> Color {
    palette::DARK.success
}

pub fn spectrum_yellow() -> Color {
    palette::DARK.warning
}

pub fn spectrum_red() -> Color {
    palette::DARK.danger
}

/// Settings page title color
pub fn settings_title(theme: &Theme) -> Color {
    colors(theme).text
}

/// Settings page label color
pub fn settings_label(theme: &Theme) -> Color {
    colors(theme).text
}

/// Settings page description color
pub fn settings_desc(theme: &Theme) -> Color {
    colors(theme).muted
}

/// Settings page value color
pub fn settings_value(theme: &Theme) -> Color {
    colors(theme).secondary
}

/// Settings section title color
pub fn settings_section_title(theme: &Theme) -> Color {
    colors(theme).secondary
}

/// Settings inactive tab color
pub fn settings_inactive_tab(theme: &Theme) -> Color {
    colors(theme).muted
}

/// Settings inactive underline color
pub fn settings_inactive_underline(theme: &Theme) -> Color {
    colors(theme).border
}

pub fn form_input(
    theme: &Theme,
    status: text_input::Status,
    border_width: f32,
    radius: f32,
) -> text_input::Style {
    let palette = colors(theme);
    let color = match status {
        text_input::Status::Hovered | text_input::Status::Focused { .. } => palette.accent,
        _ => palette.control_border,
    };
    text_input::Style {
        background: Background::Color(palette.surface),
        border: Border {
            color,
            width: border_width,
            radius: radius.into(),
        },
        placeholder: palette.muted,
        value: palette.text,
        selection: palette.accent,
    }
}

/// Shortcut key background color
pub fn shortcut_key_bg(theme: &Theme) -> Color {
    colors(theme).accent_subtle
}

/// Shortcut background color
pub fn shortcut_bg(theme: &Theme) -> Color {
    colors(theme).surface
}

#[cfg(test)]
mod control_tests {
    use super::*;

    #[test]
    fn form_input_borders_contrast_in_both_themes() {
        for dark in [false, true] {
            let theme = application(dark);
            let input = |status| form_input(&theme, status, 1.0, 6.0);
            let idle = input(text_input::Status::Active);
            assert_eq!(idle.background, Background::Color(surface(&theme)));
            assert!(idle.border.color.relative_contrast(surface(&theme)) >= 3.0);
            for status in [
                text_input::Status::Hovered,
                text_input::Status::Focused { is_hovered: false },
            ] {
                let border = input(status).border;
                assert_eq!(border.color, accent(&theme));
                assert!(border.color.relative_contrast(surface(&theme)) >= 3.0);
            }
        }
    }

    #[test]
    fn pills_and_open_menus_follow_the_application_palette() {
        let metrics = crate::responsive::UiTokens::default().theme_metrics();
        for dark in [false, true] {
            let theme = application(dark);
            let selected = pill_button(&theme, button::Status::Active, true, metrics);
            let menu = settings_pick_list_menu(&theme, metrics);
            let trigger = settings_pick_list(&theme, pick_list::Status::Active, metrics);
            assert_eq!(selected.text_color, accent(&theme));
            assert_eq!(menu.selected_text_color, selected.text_color);
            assert_eq!(Some(menu.selected_background), selected.background);
            assert_eq!(menu.background, Background::Color(surface_elevated(&theme)));
            assert_eq!(trigger.border.radius, selected.border.radius);
            assert_ne!(menu.background, menu.selected_background);
        }
    }
}
