use iced::widget::{container, text};
use iced::{Border, Element, Padding};

use crate::app::Message;
use crate::ui::responsive::{TextRole, UiTokens};
use crate::ui::theme;

pub fn view(label: &str, tokens: UiTokens) -> Element<'static, Message> {
    container(
        text(label.to_owned())
            .font(iced::Font::DEFAULT.weight(theme::BOLD_WEIGHT))
            .size(tokens.text(TextRole::Micro))
            .line_height(text::LineHeight::Relative(1.15))
            .wrapping(text::Wrapping::None)
            .style(|theme| text::Style {
                color: Some(theme::accent(theme)),
            }),
    )
    .padding(
        Padding::new(tokens.size(2.0))
            .left(tokens.size(5.0))
            .right(tokens.size(5.0)),
    )
    .style(move |theme| container::Style {
        border: Border {
            width: tokens.size(1.0).max(1.0),
            radius: tokens.size(4.0).into(),
            color: theme::accent(theme).scale_alpha(0.78),
        },
        ..Default::default()
    })
    .into()
}
