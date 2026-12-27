//! Toast notification widget
//!
use iced::widget::{button, container, row, svg, text};
use iced::{Alignment, Element};

use crate::responsive::{RadiusRole, TextRole, UiTokens};
use crate::{icons, theme};

/// Toast notification style
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastStyle {
    Success,
    Error,
    Warning,
    Info,
}

impl ToastStyle {
    /// Get the accent color for this style (used for icon/indicator only)
    pub fn accent_color(&self, theme: &iced::Theme) -> iced::Color {
        match self {
            ToastStyle::Success => theme::success(theme),
            ToastStyle::Error => theme::danger(theme),
            ToastStyle::Warning => theme::warning(theme),
            ToastStyle::Info => theme::info(theme),
        }
    }

    /// Get the icon SVG for this style
    pub fn icon_svg(&self) -> &'static str {
        match self {
            ToastStyle::Success => icons::CHECK,
            ToastStyle::Error => icons::ERROR,
            ToastStyle::Warning => icons::WARNING,
            ToastStyle::Info => icons::INFO,
        }
    }
}

/// Toast notification data
#[derive(Debug, Clone)]
pub struct Toast {
    pub message: String,
    pub style: ToastStyle,
}

impl Toast {
    pub fn new(message: impl Into<String>, style: ToastStyle) -> Self {
        Self {
            message: message.into(),
            style,
        }
    }

    pub fn success(message: impl Into<String>) -> Self {
        Self::new(message, ToastStyle::Success)
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self::new(message, ToastStyle::Error)
    }

    pub fn warning(message: impl Into<String>) -> Self {
        Self::new(message, ToastStyle::Warning)
    }

    pub fn info(message: impl Into<String>) -> Self {
        Self::new(message, ToastStyle::Info)
    }
}

pub fn view_toast<'a, Message: Clone + 'a>(
    toast: &Toast,
    tokens: UiTokens,
    action: Option<(&'static str, Message)>,
) -> Element<'a, Message> {
    let style = toast.style;
    let icon = toast.style.icon_svg();
    let message = toast.message.clone();

    // Icon with accent color
    let icon_widget = svg(svg::Handle::from_memory(icon.as_bytes()))
        .width(tokens.size(14.0))
        .height(tokens.size(14.0))
        .style(move |theme, _status| svg::Style {
            color: Some(style.accent_color(theme)),
        });

    // Message text
    let message_widget = text(message)
        .wrapping(text::Wrapping::WordOrGlyph)
        .size(tokens.text(TextRole::Label))
        .style(|theme| text::Style {
            color: Some(theme::text_primary(theme)),
        });

    let message_widget = if action.is_some() {
        message_widget.width(iced::Fill)
    } else {
        message_widget
    };
    let mut content = row![icon_widget, message_widget]
        .spacing(tokens.space(10.0))
        .align_y(Alignment::Center);
    if let Some((label, message)) = action {
        content = content.push(
            button(text(label).size(tokens.text(TextRole::Label)))
                .style(move |theme, status| {
                    theme::secondary_button(theme, status, tokens.theme_metrics())
                })
                .on_press(message),
        );
    }
    container(content)
        .width(iced::Length::Fit.max(tokens.size(480.0)))
        .padding([tokens.space(10.0), tokens.space(14.0)])
        .style(move |theme| iced::widget::container::Style {
            // Surface elevated background
            background: Some(iced::Background::Color(theme::surface_elevated(theme))),
            // Subtle border for depth
            border: iced::Border {
                radius: tokens.radius(RadiusRole::Medium).into(),
                width: tokens.size(1.0),
                color: theme::border_color(theme),
            },
            // Soft shadow for floating effect
            shadow: iced::Shadow {
                color: theme::shadow_color(theme),
                offset: iced::Vector::new(0.0, tokens.size(4.0)),
                blur_radius: tokens.size(12.0),
            },
            ..Default::default()
        })
        .into()
}
