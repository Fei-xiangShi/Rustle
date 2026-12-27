//! Wide home feature card used by Daily Recommend, Private Radar and FM.

use iced::widget::{Space, button, column, container, mouse_area, row, svg, text};
use iced::{Alignment, Color, Element, Fill, Length};

use crate::responsive::{CardRole, IconRole, RadiusRole, ResponsiveContext, TextRole, UiTokens};
use crate::{theme, widgets};

#[expect(
    clippy::too_many_arguments,
    reason = "generic card leaf keeps caller-owned content and action types independent; remove when FeatureCardView is introduced"
)]
pub fn view<'a, Message: Clone + 'a>(
    title: String,
    subtitle: String,
    badge: Option<String>,
    icon: &'static str,
    cover_handle: Option<&'a iced::widget::image::Handle>,
    gradient: (Color, Color),
    width: Length,
    hover_progress: f32,
    on_click: Message,
    on_play: Message,
    on_hover: Message,
    on_unhover: Message,
    context: ResponsiveContext,
) -> Element<'a, Message> {
    let tokens = context.tokens;
    let metrics = tokens.card(CardRole::Feature);
    let card_height = metrics.height;
    let card_radius = metrics.radius.max(tokens.radius(RadiusRole::Medium));
    let play_button_size = widgets::cover_play_button::size(tokens);

    let fallback = container(Space::new())
        .width(Fill)
        .height(card_height)
        .style(move |_theme| gradient_style(gradient, card_radius));
    let cover: Element<'a, Message> = widgets::crossfade_image(cover_handle.cloned())
        .width(Fill)
        .height(card_height)
        .content_fit(iced::ContentFit::Cover)
        .content_position(widgets::ContentPosition::TOP)
        .border_radius(card_radius)
        .scale(widgets::playlist_card::cover_image_scale(hover_progress))
        .into();
    let background = iced::widget::stack![fallback, cover];

    let scrim = container(Space::new())
        .width(Fill)
        .height(card_height)
        .style(move |_theme| scrim_style(card_radius));

    let icon = svg(svg::Handle::from_memory(icon.as_bytes()))
        .width(tokens.icon(IconRole::Large))
        .height(tokens.icon(IconRole::Large))
        .style(|_theme, _status| svg::Style {
            color: Some(Color::WHITE),
        });
    let title = text(title)
        .size(tokens.text(TextRole::Title))
        .color(Color::WHITE)
        .font(iced::Font::DEFAULT.weight(theme::BOLD_WEIGHT));
    let mut top = row![icon, title]
        .spacing(tokens.space(9.0))
        .align_y(Alignment::Center)
        .width(Fill);
    if let Some(badge) = badge {
        top = top.push(Space::new().width(Fill)).push(
            text(badge)
                .size(tokens.text(TextRole::Display))
                .color(crate::theme::white(0.92))
                .font(iced::Font::DEFAULT.weight(theme::BOLD_WEIGHT)),
        );
    }

    let play: Element<'a, Message> = if hover_progress > 0.001 {
        widgets::cover_play_button::view(on_play, hover_progress, tokens)
    } else {
        Space::new()
            .width(play_button_size)
            .height(play_button_size)
            .into()
    };

    let bottom = row![
        text(subtitle)
            .size(tokens.text(TextRole::Body))
            .color(crate::theme::white(0.92)),
        Space::new().width(Fill),
        play,
    ]
    .align_y(Alignment::End)
    .width(Fill);

    let foreground = container(column![top, Space::new().height(Fill), bottom])
        .width(Fill)
        .height(card_height)
        .padding(tokens.space(16.0));
    let content = iced::widget::stack![background, scrim, foreground];

    let card = button(content)
        .padding(0)
        .width(width)
        .height(card_height)
        .style(move |_theme, _status| iced::widget::button::Style {
            background: None,
            border: iced::Border {
                radius: card_radius.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .on_press(on_click);

    mouse_area(
        container(card).style(move |_theme| shadow_style(hover_progress, card_radius, tokens)),
    )
    .on_enter(on_hover.clone())
    .on_exit(on_unhover)
    .into()
}

fn gradient_style(colors: (Color, Color), radius: f32) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(iced::Background::Gradient(iced::Gradient::Linear(
            crate::color::gradient(std::f32::consts::PI * 0.82, colors.0, colors.1),
        ))),
        border: iced::Border {
            radius: radius.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn scrim_style(radius: f32) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(iced::Background::Gradient(iced::Gradient::Linear(
            iced::gradient::Linear::new(std::f32::consts::FRAC_PI_2)
                .add_stop(0.0, crate::theme::black(0.1))
                .add_stop(1.0, crate::theme::black(0.62)),
        ))),
        border: iced::Border {
            radius: radius.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn shadow_style(
    hover_progress: f32,
    radius: f32,
    tokens: UiTokens,
) -> iced::widget::container::Style {
    iced::widget::container::Style {
        border: iced::Border {
            radius: radius.into(),
            ..Default::default()
        },
        shadow: iced::Shadow {
            color: crate::theme::black(0.22 + 0.14 * hover_progress),
            offset: iced::Vector::new(0.0, tokens.size(5.0 + 3.0 * hover_progress)),
            blur_radius: tokens.size(18.0 + 8.0 * hover_progress),
        },
        ..Default::default()
    }
}
