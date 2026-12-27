//! Discovery-first home page.

use iced::widget::{Space, column, container, responsive, row, scrollable, text};
use iced::{Element, Fill, Length, Padding};

use crate::api::PRIVATE_RADAR_PLAYLIST_ID;
use crate::app::{DiscoverPageState, DiscoverViewMode, ImageState, Message};
use crate::i18n::{Key, Locale};
use crate::image::ImageKind;
use crate::ui::components::playlist_grid::DiscoverCover;
use crate::ui::components::{feature_card, playlist_grid};
use crate::ui::responsive::{
    CardRole, ResponsiveContext, TextRole, UiTokens, calculate_grid_columns_clamped, top_bar_height,
};
use crate::ui::theme;
use crate::ui::widgets::{self, section_header};

const DAILY_FEATURE_ID: u64 = 0;
const PERSONAL_FM_FEATURE_ID: u64 = u64::MAX;
const FEATURE_SCROLL_ID: &str = "discover_feature_scroll";
fn personal_fm_action() -> Message {
    Message::Navigate(crate::ui::components::NavItem::Radio)
}

fn page_padding(tokens: UiTokens) -> Padding {
    Padding::new(tokens.space(32.0))
}

fn show_local_listening(state: &DiscoverPageState) -> bool {
    use DiscoverViewMode::*;
    state.view_mode == Overview
        && !state
            .failed_sections
            .iter()
            .any(|(_, code)| code.category() == crate::error::ErrorCategory::Authentication)
        && state.hot_playlists.is_empty()
        && state.official_playlists.is_empty()
        && state.recommended_playlists.is_empty()
        && state.daily_recommend_preview.is_none()
        && state.personal_fm_preview.is_none()
        && state.private_radar.is_none()
        && [AllHot, AllOfficial, AllRecommended]
            .into_iter()
            .filter(|section| *section != AllRecommended || !state.guest)
            .all(|section| {
                state
                    .failed_sections
                    .iter()
                    .any(|(failed, _)| *failed == section)
            })
}

pub fn view<'a>(
    state: &'a DiscoverPageState,
    image_state: &'a ImageState,
    locale: Locale,
    active_personal_fm_cover: Option<&'a iced::widget::image::Handle>,
    local_playlist: Option<i64>,
    context: ResponsiveContext,
) -> Element<'a, Message> {
    if show_local_listening(state) {
        let tokens = context.tokens;
        let network = state
            .failed_sections
            .iter()
            .all(|(_, code)| *code == crate::error::ErrorCode::NetworkRequestFailed);
        let title = if network {
            Key::NetworkListening
        } else {
            Key::OfflineNotice
        };
        let action = move |label, message, primary| {
            iced::widget::button(text(locale.get(label)).size(tokens.text(TextRole::Body)))
                .padding([tokens.space(10.), tokens.space(18.)])
                .style(move |theme, status| {
                    if primary {
                        theme::primary_button(theme, status, tokens.theme_metrics())
                    } else {
                        theme::secondary_button(theme, status, tokens.theme_metrics())
                    }
                })
                .on_press(message)
        };
        let mut content = column![text(locale.get(title)).size(tokens.text(TextRole::Title))]
            .align_x(iced::Alignment::Center)
            .spacing(tokens.space(14.));
        if let Some(id) = local_playlist {
            content = content.push(action(Key::OpenLocal, Message::OpenPlaylist(id), true));
        } else {
            content = content.push(
                text(locale.get(Key::LocalListeningHint))
                    .size(tokens.text(TextRole::Body))
                    .align_x(iced::Alignment::Center)
                    .style(|theme| text::Style {
                        color: Some(theme::text_secondary(theme)),
                    }),
            );
        }
        content = content
            .push(action(
                Key::ImportLocalPlaylist,
                Message::ImportLocalPlaylist,
                local_playlist.is_none(),
            ))
            .push(action(
                if network {
                    Key::Reconnect
                } else {
                    Key::DownloadRetry
                },
                Message::RetryDiscover(DiscoverViewMode::Overview),
                false,
            ));
        return container(content)
            .padding(page_padding(tokens))
            .center(Fill)
            .into();
    }
    match state.view_mode {
        DiscoverViewMode::Overview => view_overview(
            state,
            image_state,
            locale,
            active_personal_fm_cover,
            context,
        ),
        DiscoverViewMode::AllRecommended => view_all_playlists(
            state,
            image_state,
            locale,
            Key::DiscoverRecommended,
            context,
        ),
        DiscoverViewMode::AllHot => {
            view_all_playlists(state, image_state, locale, Key::DiscoverHot, context)
        }
        DiscoverViewMode::AllOfficial => view_all_playlists(
            state,
            image_state,
            locale,
            Key::DiscoverOfficialPicks,
            context,
        ),
    }
}

fn view_overview<'a>(
    state: &'a DiscoverPageState,
    image_state: &'a ImageState,
    locale: Locale,
    active_personal_fm_cover: Option<&'a iced::widget::image::Handle>,
    context: ResponsiveContext,
) -> Element<'a, Message> {
    let tokens = context.tokens;
    let feature_row = responsive(move |size| {
        personal_feature_row(
            state,
            image_state,
            locale,
            active_personal_fm_cover,
            size.width,
            context,
        )
    })
    .width(Fill)
    .height(Length::Shrink);

    let content = column![
        Space::new().height(top_bar_height(&context) + tokens.space(4.0)),
        feature_row,
        Space::new().height(tokens.space(40.0)),
        section_header::view(
            locale.get(Key::DiscoverRecommended),
            locale.get(Key::DiscoverSeeAll),
            Some(Message::SeeAllRecommended),
            tokens,
        ),
        Space::new().height(tokens.space(16.0)),
        section_body(
            state,
            image_state,
            locale,
            DiscoverViewMode::AllRecommended,
            context
        ),
        Space::new().height(tokens.space(40.0)),
        section_header::view(
            locale.get(Key::DiscoverHot),
            locale.get(Key::DiscoverSeeAll),
            Some(Message::SeeAllHot),
            tokens,
        ),
        Space::new().height(tokens.space(16.0)),
        section_body(
            state,
            image_state,
            locale,
            DiscoverViewMode::AllHot,
            context
        ),
        Space::new().height(tokens.space(40.0)),
        section_header::view(
            locale.get(Key::DiscoverOfficialPicks),
            locale.get(Key::DiscoverSeeAll),
            Some(Message::SeeAllOfficial),
            tokens,
        ),
        Space::new().height(tokens.space(16.0)),
        section_body(
            state,
            image_state,
            locale,
            DiscoverViewMode::AllOfficial,
            context
        ),
        Space::new().height(tokens.space(40.0)),
    ]
    .padding(page_padding(tokens));

    container(widgets::page_scrollable(
        content,
        "discover_scroll",
        tokens,
        Message::SmoothScroll,
    ))
    .width(Fill)
    .height(Fill)
    .style(theme::main_content)
    .into()
}

fn personal_feature_row<'a>(
    state: &'a DiscoverPageState,
    image_state: &'a ImageState,
    locale: Locale,
    active_personal_fm_cover: Option<&'a iced::widget::image::Handle>,
    available_width: f32,
    context: ResponsiveContext,
) -> Element<'a, Message> {
    let tokens = context.tokens;
    let feature_metrics = tokens.card(CardRole::Feature);
    let fits_inline = feature_cards_fit(available_width, context);
    let edge = if fits_inline {
        (available_width - 2.0 * feature_metrics.gap) / 3.0
    } else {
        feature_metrics.width
    }
    .max(feature_metrics.height);
    let track_cover = |track: &crate::api::Track| {
        DiscoverCover::new(image_state, ImageKind::SongCover, track.id, edge)
    };
    let daily_cover = state
        .daily_recommend_preview
        .as_ref()
        .map(track_cover)
        .unwrap_or_default();
    let radar_cover = DiscoverCover::new(
        image_state,
        ImageKind::PlaylistCover,
        PRIVATE_RADAR_PLAYLIST_ID,
        edge,
    );
    let fm_cover = state
        .personal_fm_preview
        .as_ref()
        .filter(|_| active_personal_fm_cover.is_none())
        .map(track_cover)
        .unwrap_or_default();
    let feature_width = if fits_inline {
        Length::FillPortion(1)
    } else {
        Length::Fixed(feature_metrics.width)
    };
    let day = format!("{:02}", jiff::ZonedDateTime::now().day());
    let daily = feature_card::view(
        locale.get(Key::DiscoverDailyRecommend).to_string(),
        locale.get(Key::DiscoverDailyRecommendDesc).to_string(),
        Some(day),
        crate::ui::icons::CALENDAR,
        daily_cover.handle,
        (
            rustle_ui::theme::decoration::feature(0)[0],
            rustle_ui::theme::decoration::feature(0)[1],
        ),
        feature_width,
        state.card_animations.get_progress(&DAILY_FEATURE_ID),
        Message::OpenNcmPlaylist(DAILY_FEATURE_ID),
        Message::PlayDiscoverPlaylist(DAILY_FEATURE_ID),
        Message::HoverDiscoverPlaylist(Some(DAILY_FEATURE_ID)),
        Message::HoverDiscoverPlaylist(None),
        context,
    );

    let radar = state.private_radar.as_ref();
    let radar_title = radar
        .map(|playlist| playlist.name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| locale.get(Key::DiscoverPrivateRadar).to_string());
    let radar_subtitle = locale.get(Key::DiscoverPrivateRadarDesc).to_string();
    let radar = feature_card::view(
        radar_title,
        radar_subtitle,
        None,
        crate::ui::icons::BROWSE,
        radar_cover.handle,
        (
            rustle_ui::theme::decoration::feature(1)[0],
            rustle_ui::theme::decoration::feature(1)[1],
        ),
        feature_width,
        state
            .card_animations
            .get_progress(&PRIVATE_RADAR_PLAYLIST_ID),
        Message::OpenNcmPlaylist(PRIVATE_RADAR_PLAYLIST_ID),
        Message::PlayDiscoverPlaylist(PRIVATE_RADAR_PLAYLIST_ID),
        Message::HoverDiscoverPlaylist(Some(PRIVATE_RADAR_PLAYLIST_ID)),
        Message::HoverDiscoverPlaylist(None),
        context,
    );

    let personal_fm_action = personal_fm_action();
    let personal_fm = feature_card::view(
        locale.get(Key::DiscoverPersonalFm).to_string(),
        locale.get(Key::DiscoverPersonalFmDesc).to_string(),
        None,
        crate::ui::icons::RADIO,
        active_personal_fm_cover.or(fm_cover.handle),
        (
            rustle_ui::theme::decoration::feature(2)[0],
            rustle_ui::theme::decoration::feature(2)[1],
        ),
        feature_width,
        state.card_animations.get_progress(&PERSONAL_FM_FEATURE_ID),
        personal_fm_action.clone(),
        personal_fm_action,
        Message::HoverDiscoverPlaylist(Some(PERSONAL_FM_FEATURE_ID)),
        Message::HoverDiscoverPlaylist(None),
        context,
    );

    let cards = row![
        daily_cover.wrap(daily),
        radar_cover.wrap(radar),
        fm_cover.wrap(personal_fm)
    ]
    .spacing(feature_metrics.gap);
    if fits_inline {
        cards.width(Fill).into()
    } else {
        widgets::scaled_scroll(
            scrollable(cards)
                .direction(widgets::hidden_horizontal_scrollbar())
                .id(iced::widget::Id::new(FEATURE_SCROLL_ID))
                .width(Fill)
                .height(feature_metrics.height),
            tokens,
        )
        .into()
    }
}

fn feature_cards_fit(available_width: f32, context: ResponsiveContext) -> bool {
    let metrics = context.tokens.card(CardRole::Feature);
    calculate_grid_columns_clamped(available_width, metrics.width, metrics.gap, 3) == 3
}

fn section_body<'a>(
    state: &'a DiscoverPageState,
    images: &'a ImageState,
    locale: Locale,
    section: DiscoverViewMode,
    context: ResponsiveContext,
) -> Element<'a, Message> {
    use DiscoverViewMode::*;
    let tokens = context.tokens;
    let (items, loading) = match section {
        AllRecommended => (&state.recommended_playlists, state.recommended_loading),
        AllHot => (&state.hot_playlists, state.hot_loading),
        AllOfficial => (&state.official_playlists, state.official_loading),
        Overview => return Space::new().into(),
    };
    let mut body = column![].spacing(tokens.space(12.));
    if section == AllRecommended && state.guest {
        return iced::widget::button(
            text(locale.get(Key::ClickToLogin)).size(tokens.text(TextRole::Label)),
        )
        .on_press(Message::ToggleLoginPopup)
        .style(move |theme, status| theme::secondary_button(theme, status, tokens.theme_metrics()))
        .into();
    }
    if let Some((_, code)) = state
        .failed_sections
        .iter()
        .find(|(failed, _)| *failed == section)
    {
        use crate::error::ErrorCode;
        let (label, action) = match code {
            ErrorCode::AuthenticationRequired | ErrorCode::AuthenticationExpired => {
                (Key::ClickToLogin, Message::ToggleLoginPopup)
            }
            _ => (Key::DownloadRetry, Message::RetryDiscover(section)),
        };
        let reason = match code {
            ErrorCode::NetworkTimeout => Key::TimedOut,
            ErrorCode::AuthenticationRequired | ErrorCode::AuthenticationExpired => {
                Key::LoginRequired
            }
            _ => Key::OfflineNotice,
        };
        body = body.push(
            row![
                text(locale.get(reason)).size(tokens.text(TextRole::Label)),
                iced::widget::button(text(locale.get(label)).size(tokens.text(TextRole::Label)))
                    .style(move |theme, status| {
                        theme::secondary_button(theme, status, tokens.theme_metrics())
                    })
                    .on_press(action)
            ]
            .align_y(iced::Alignment::Center)
            .spacing(tokens.space(10.)),
        );
    } else if items.is_empty() && loading {
        return row((0..3).map(|_| {
            container(Space::new().height(tokens.size(108.)))
                .width(Fill)
                .style(|theme| container::Style {
                    background: Some(theme::surface_container(theme).into()),
                    ..Default::default()
                })
                .into()
        }))
        .spacing(tokens.space(16.))
        .into();
    } else if items.is_empty() {
        return text(locale.get(Key::ProfileNoPlaylists))
            .size(tokens.text(TextRole::Label))
            .into();
    }
    if !items.is_empty() {
        body = body.push(if state.view_mode == Overview {
            playlist_grid::view_single_row(items, images, &state.card_animations, context)
        } else {
            playlist_grid::view(items, images, &state.card_animations, None, context)
        });
    }
    body.into()
}

fn view_all_playlists<'a>(
    state: &'a DiscoverPageState,
    image_state: &'a ImageState,
    locale: Locale,
    title: Key,
    context: ResponsiveContext,
) -> Element<'a, Message> {
    let tokens = context.tokens;
    let content = column![
        Space::new().height(top_bar_height(&context) + tokens.space(4.0)),
        text(locale.get(title)).size(tokens.text(TextRole::Title)),
        Space::new().height(tokens.space(24.0)),
        section_body(state, image_state, locale, state.view_mode, context),
        Space::new().height(tokens.space(40.0)),
    ]
    .padding(page_padding(tokens));

    container(widgets::page_scrollable(
        content,
        "discover_scroll",
        tokens,
        Message::SmoothScroll,
    ))
    .width(Fill)
    .height(Fill)
    .style(theme::main_content)
    .into()
}

#[cfg(test)]
mod tests {
    use super::{feature_cards_fit, personal_fm_action};
    use crate::app::Message;
    use crate::ui::components::NavItem;
    use crate::ui::responsive::ResponsiveContext;
    use iced::Size;

    #[test]
    fn local_listening_requires_all_relevant_sections_to_have_failed() {
        use super::{DiscoverPageState, DiscoverViewMode::*, show_local_listening};
        use crate::error::ErrorCode::NetworkRequestFailed;
        let mut state = DiscoverPageState::default();
        assert!(!show_local_listening(&state));
        state.failed_sections.push((AllHot, NetworkRequestFailed));
        assert!(!show_local_listening(&state));
        state
            .failed_sections
            .push((AllOfficial, NetworkRequestFailed));
        assert!(show_local_listening(&state));
        state.guest = false;
        assert!(!show_local_listening(&state));
        state
            .failed_sections
            .push((AllRecommended, NetworkRequestFailed));
        assert!(show_local_listening(&state));
        state.failed_sections[2].1 = crate::error::ErrorCode::AuthenticationRequired;
        assert!(!show_local_listening(&state));
        state.failed_sections[2].1 = NetworkRequestFailed;
        state.view_mode = AllHot;
        assert!(!show_local_listening(&state));
    }

    #[test]
    fn personal_fm_card_reuses_sidebar_navigation_action() {
        assert!(matches!(
            personal_fm_action(),
            Message::Navigate(NavItem::Radio)
        ));
    }

    #[test]
    fn feature_cards_scroll_as_one_horizontal_sequence_when_three_do_not_fit() {
        let fixtures = [
            (Size::new(1_920.0, 1_080.0), 1_575.0, true),
            (Size::new(2_560.0, 1_440.0), 2_100.0, true),
            (Size::new(960.0, 1_080.0), 833.0, false),
            (Size::new(768.0, 1_024.0), 647.0, false),
            (Size::new(720.0, 800.0), 605.0, false),
            (Size::new(960.0, 540.0), 845.0, false),
            (Size::new(560.0, 800.0), 506.0, false),
        ];

        for (viewport, available_width, expected_inline) in fixtures {
            let context = ResponsiveContext::from_viewport(viewport);
            assert_eq!(
                feature_cards_fit(available_width, context),
                expected_inline,
                "unexpected feature-card composition for {viewport:?}"
            );
        }
    }
}
