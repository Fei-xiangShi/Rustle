//! Application-specific playback action mapping.
//!
//! Generic control widgets live under `ui::widgets` and only receive visual
//! data plus caller-provided messages. This module owns Rustle's `PlayMode` and
//! `Message` mapping at the application boundary.

use iced::Element;

use crate::app::Message;
use crate::features::PlayMode;
use crate::i18n::{Key, Locale};
use crate::ui::icons;
use crate::ui::responsive::UiTokens;
use crate::ui::widgets::{self, PlayModeButtonSize};

/// Build Rustle's play-mode control by translating domain state into the
/// generic widget's icon, label, and action inputs.
pub fn play_mode_button(
    locale: Locale,
    play_mode: PlayMode,
    size: PlayModeButtonSize,
    tokens: UiTokens,
    is_fm_mode: bool,
) -> Element<'static, Message> {
    let (icon, label, action) = if is_fm_mode {
        (
            icons::RADIO_ACTIVE,
            locale.get(Key::DiscoverPersonalFm),
            Message::ShowWarningToast(locale.get(Key::FmModeLocked).to_string()),
        )
    } else {
        let (icon, label) = match play_mode {
            PlayMode::Sequential => (icons::PLAY_SEQUENTIAL, locale.get(Key::TraySequential)),
            PlayMode::LoopAll => (icons::LOOP_ALL, locale.get(Key::TrayLoopAll)),
            PlayMode::LoopOne => (icons::LOOP_ONE, locale.get(Key::TrayLoopOne)),
            PlayMode::Shuffle => (icons::SHUFFLE, locale.get(Key::TrayShuffle)),
        };
        (icon, label, Message::CyclePlayMode)
    };

    widgets::play_mode_button::view(icon, label, size, tokens, action)
}
