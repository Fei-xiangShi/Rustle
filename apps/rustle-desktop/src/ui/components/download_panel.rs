//! Download management panel — matching settings page layout conventions

use iced::widget::text::{Ellipsis, Wrapping};
use iced::widget::{Space, button, column, container, row, scrollable, svg, text};
use iced::{Alignment, Background, Color, Element, Length, Padding};

use crate::app::{DownloadTab, ImageState, Message};
use crate::download::{DownloadManager, DownloadStatus, DownloadTask};
use crate::i18n::{Key, Locale};
use crate::image::ImageKind;
use crate::ui::animation::SmoothScrollTarget;
use crate::ui::components::cover_image;
use crate::ui::responsive::{
    CoverRadiusRole, LayoutProfile, RadiusRole, ResponsiveContext, TargetRole, TextRole, UiTokens,
    top_bar_height,
};
use crate::ui::theme;

pub fn download_panel(
    locale: Locale,
    manager: &DownloadManager,
    tab: DownloadTab,
    image_state: &ImageState,
    context: ResponsiveContext,
) -> Element<'static, Message> {
    let tokens = context.tokens;
    let narrow = matches!(
        context.profile,
        LayoutProfile::Tablet | LayoutProfile::Narrow
    );
    let inset = tokens.space(if narrow { 16.0 } else { 32.0 });
    let active_count = manager.active.len() + manager.pending.len();
    let completed_count = manager.completed.len();
    let failed_count = manager.failed.len();
    let mut controls = row![].spacing(tokens.space(10.)).align_y(Alignment::Center);
    if active_count > 0 {
        controls = controls.push(
            button(
                text(locale.get(if manager.paused() {
                    Key::ResumeAll
                } else {
                    Key::PauseAll
                }))
                .size(tokens.text(TextRole::Label)),
            )
            .style(button::secondary)
            .on_press(Message::ToggleDownloads),
        );
    }
    if failed_count > 0 {
        controls = controls.push(
            button(text(locale.get(Key::RetryAll)).size(tokens.text(TextRole::Label)))
                .style(button::secondary)
                .on_press(Message::RetryDownloads),
        );
    }
    let done = manager.finished + manager.errors + manager.skipped;
    let summary = if done + active_count > 0 {
        format!(
            "{}/{}    {} {} · {} {} · {} {}",
            done,
            done + active_count,
            locale.get(Key::DownloadCompleted),
            manager.finished,
            locale.get(Key::DownloadFailed),
            manager.errors,
            locale.get(Key::Skipped),
            manager.skipped
        )
    } else {
        locale.get(Key::DownloadSubtitle).to_owned()
    };
    let title = text(locale.get(Key::DownloadPanelTitle))
        .size(tokens.text(TextRole::TitleLarge))
        .font(iced::Font::DEFAULT.weight(theme::BOLD_WEIGHT))
        .style(|theme| text::Style {
            color: Some(theme::text_primary(theme)),
        });
    let summary = text(summary)
        .size(tokens.text(TextRole::Label))
        .style(|theme| text::Style {
            color: Some(theme::text_secondary(theme)),
        });
    let mut header = column![title, summary]
        .spacing(tokens.space(6.0))
        .width(Length::Fill);
    if active_count + failed_count > 0 {
        if narrow {
            header = header.push(controls);
        } else {
            header = column![
                row![header, controls]
                    .align_y(Alignment::Center)
                    .spacing(tokens.space(16.0))
            ];
        }
    }
    let tab_active = make_tab_button(
        format!("{} ({})", locale.get(Key::DownloadActive), active_count),
        tab == DownloadTab::Active,
        Message::SwitchDownloadTab(DownloadTab::Active),
        context,
    );
    let tab_done = make_tab_button(
        format!(
            "{} ({})",
            locale.get(Key::DownloadCompleted),
            completed_count
        ),
        tab == DownloadTab::Completed,
        Message::SwitchDownloadTab(DownloadTab::Completed),
        context,
    );
    let tab_failed = make_tab_button(
        format!("{} ({})", locale.get(Key::DownloadFailed), failed_count),
        tab == DownloadTab::Failed,
        Message::SwitchDownloadTab(DownloadTab::Failed),
        context,
    );

    let card = |task: &DownloadTask| download_card(task, image_state, locale, context);
    let (cards, empty): (Vec<_>, _) = match tab {
        DownloadTab::Active => (
            manager
                .active
                .iter()
                .chain(&manager.pending)
                .map(card)
                .collect(),
            Key::DownloadNoActive,
        ),
        DownloadTab::Completed => (
            manager.completed.iter().map(card).collect(),
            Key::DownloadNoCompleted,
        ),
        DownloadTab::Failed => (
            manager.failed.iter().map(card).collect(),
            Key::DownloadNoFailed,
        ),
    };
    let body = if cards.is_empty() {
        empty_placeholder(locale.get(empty).to_owned(), context)
    } else {
        column(cards).spacing(tokens.space(10.0)).into()
    };

    // Fixed header — matches settings header_container
    let header_container = container(
        column![
            header,
            Space::new().height(tokens.space(14.0)),
            crate::ui::widgets::scaled_scroll(
                scrollable(row![tab_active, tab_done, tab_failed].spacing(0))
                    .direction(crate::ui::widgets::hidden_horizontal_scrollbar())
                    .id(iced::widget::Id::new("downloads_tabs_scroll"))
                    .width(Length::Fill),
                tokens,
            ),
        ]
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(
        Padding::new(inset)
            .top(top_bar_height(&context))
            .bottom(tokens.space(12.0)),
    )
    .style(|theme| container::Style {
        background: Some(Background::Color(theme::background(theme))),
        ..Default::default()
    });

    // Scrollable body — matches settings scrollable_content
    let scrollable_content = crate::ui::widgets::smooth_scroll(
        scrollable(
            container(body)
                .width(Length::Fill)
                .padding(Padding::new(inset).top(0.0).bottom(tokens.space(60.0))),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(crate::ui::widgets::vertical_scrollbar(tokens))
        .id(iced::widget::Id::new("downloads_scroll")),
        SmoothScrollTarget::Native("downloads_scroll"),
        tokens,
        Message::SmoothScroll,
    );

    container(
        column![header_container, scrollable_content]
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::main_content)
    .into()
}

fn empty_placeholder(msg: String, context: ResponsiveContext) -> Element<'static, Message> {
    let tokens = context.tokens;
    container(
        text(msg)
            .size(tokens.text(TextRole::Body))
            .style(|theme| text::Style {
                color: Some(theme::text_muted(theme)),
            }),
    )
    .width(Length::Fill)
    .center_x(Length::Fill)
    .padding(tokens.space(60.0))
    .into()
}

// ── Tabs (matches settings brand accent style) ────────────────────────────────

fn make_tab_button(
    label: String,
    active: bool,
    msg: Message,
    context: ResponsiveContext,
) -> Element<'static, Message> {
    let tokens = context.tokens;
    let underline: Element<'static, Message> = if active {
        container(Space::new().height(tokens.size(2.0)))
            .width(Length::Fill)
            .style(|_theme: &iced::Theme| container::Style {
                background: Some(Background::Color(theme::accent(_theme))),
                ..Default::default()
            })
            .into()
    } else {
        Space::new().height(tokens.size(2.0)).into()
    };
    column![
        button(
            text(label)
                .size(tokens.text(TextRole::Body))
                .style(move |theme| text::Style {
                    color: Some(if active {
                        theme::accent(theme)
                    } else {
                        theme::text_muted(theme)
                    }),
                }),
        )
        .on_press(msg)
        .padding([tokens.space(9.0), tokens.space(14.0)])
        .style(|_theme, status| {
            let bg = if status == button::Status::Hovered {
                Background::Color(theme::hover_bg_alpha(_theme, 0.05))
            } else {
                Background::Color(Color::TRANSPARENT)
            };
            button::Style {
                background: Some(bg),
                ..Default::default()
            }
        }),
        underline,
    ]
    .width(Length::Shrink)
    .align_x(Alignment::Center)
    .into()
}

fn download_card(
    task: &DownloadTask,
    image_state: &ImageState,
    locale: Locale,
    context: ResponsiveContext,
) -> Element<'static, Message> {
    let tokens = context.tokens;
    let narrow = matches!(
        context.profile,
        LayoutProfile::Tablet | LayoutProfile::Narrow
    );
    let cover = download_cover(task, image_state, tokens);
    let title = text(locale.track_title(&task.metadata.title).to_owned())
        .size(tokens.text(TextRole::BodyLarge))
        .font(iced::Font::DEFAULT.weight(theme::BOLD_WEIGHT))
        .width(Length::Fill)
        .wrapping(Wrapping::None)
        .ellipsis(Ellipsis::End)
        .style(|theme| text::Style {
            color: Some(theme::text_primary(theme)),
        });
    let artist = text(locale.track_artist(&task.metadata.artist).to_owned())
        .size(tokens.text(TextRole::Label))
        .width(Length::Fill)
        .wrapping(Wrapping::None)
        .ellipsis(Ellipsis::End)
        .style(|theme| text::Style {
            color: Some(theme::text_secondary(theme)),
        });
    let quality = quality_badge_el(
        task.quality.display_name(locale),
        quality_tone(task.quality),
        tokens,
    );
    let mut info = column![
        title,
        row![quality, artist]
            .align_y(Alignment::Center)
            .spacing(tokens.space(8.0))
    ]
    .spacing(tokens.space(5.0))
    .width(Length::Fill);
    let mut progress = 0.0;
    let mut actions = row![].spacing(tokens.space(6.0)).align_y(Alignment::Center);
    let mut details = Vec::new();
    match &task.status {
        DownloadStatus::Active {
            progress: fraction,
            speed,
        } => {
            if task.file_size > 0 && fraction.is_finite() {
                progress = fraction.clamp(0.0, 1.0);
                details.push(format!(
                    "{} / {}",
                    format_size(task.downloaded),
                    format_size(task.file_size)
                ));
                actions = actions.push(
                    text(format!("{}%", (progress * 100.0) as u32))
                        .size(tokens.text(TextRole::BodyLarge))
                        .font(iced::Font::DEFAULT.weight(theme::BOLD_WEIGHT))
                        .style(|theme| text::Style {
                            color: Some(theme::accent(theme)),
                        }),
                );
            } else {
                details.push(format_size(task.downloaded));
            }
            if !speed.is_empty() {
                details.push(format!("{} {}", locale.get(Key::DownloadSpeed), speed));
            }
            if let Some(seconds) = task.eta {
                details.push(format!(
                    "{} {}",
                    locale.get(Key::RemainingTime),
                    crate::utils::format_time(seconds as f32)
                ));
            }
            actions = actions.push(icon_danger_btn(task.song_id, tokens));
        }
        DownloadStatus::Pending => {
            actions = actions
                .push(
                    text(locale.get(Key::DownloadPending))
                        .size(tokens.text(TextRole::Label))
                        .style(|theme| text::Style {
                            color: Some(theme::text_secondary(theme)),
                        }),
                )
                .push(icon_danger_btn(task.song_id, tokens));
        }
        DownloadStatus::Completed(_) => {
            details.push(if task.missing {
                locale.get(Key::MissingFile).to_owned()
            } else {
                format_size(task.file_size)
            });
            if let Some(timestamp) = task.downloaded_at {
                details.push(crate::utils::format_relative_time(locale, timestamp));
            }
            actions = completed_actions(task, locale, tokens);
        }
        DownloadStatus::Failed(error) => {
            details.push(locale.download_error(error).to_owned());
            actions = actions
                .push(
                    button(text(locale.get(Key::DownloadRetry)).size(tokens.text(TextRole::Label)))
                        .style(button::secondary)
                        .on_press(Message::DownloadSong(task.song_id)),
                )
                .push(icon_danger_btn(task.song_id, tokens));
        }
    }
    let warning = task.missing || matches!(task.status, DownloadStatus::Failed(_));
    let metadata = text(details.join("  ·  "))
        .size(tokens.text(TextRole::Caption))
        .wrapping(Wrapping::WordOrGlyph)
        .style(move |theme| text::Style {
            color: Some(if warning {
                theme::danger(theme)
            } else {
                theme::text_secondary(theme)
            }),
        });
    let gap = tokens.space(12.0);
    let content = if narrow && !details.is_empty() {
        column![
            row![cover, info].align_y(Alignment::Center).spacing(gap),
            row![container(metadata).width(Length::Fill), actions]
                .align_y(Alignment::Center)
                .spacing(gap)
        ]
        .spacing(tokens.space(8.0))
    } else {
        if !details.is_empty() {
            info = info.push(metadata);
        }
        column![
            row![cover, info, actions]
                .align_y(Alignment::Center)
                .spacing(gap)
        ]
    };
    container(content)
        .width(Length::Fill)
        .padding(tokens.space(14.0))
        .style(move |theme| container::Style {
            background: Some(card_background(theme, progress)),
            border: iced::Border {
                radius: tokens.radius(RadiusRole::Medium).into(),
                width: tokens.size(1.0),
                color: theme::panel_border(theme),
            },
            ..Default::default()
        })
        .into()
}

fn card_background(theme: &iced::Theme, progress: f32) -> Background {
    let base = theme::panel_bg(theme);
    if progress <= 0.0 {
        return base.into();
    }
    let strength = if theme::is_dark_theme(theme) {
        0.20
    } else {
        0.12
    };
    let fill = rustle_ui::color::mix(base, theme::accent(theme), strength);
    if progress >= 1.0 {
        return fill.into();
    }
    iced::gradient::Linear::new(std::f32::consts::FRAC_PI_2)
        .add_stop(0.0, fill)
        .add_stop((progress - 0.001).max(0.0), fill)
        .add_stop(progress, base)
        .add_stop(1.0, base)
        .into()
}

fn completed_actions(
    task: &DownloadTask,
    locale: Locale,
    tokens: UiTokens,
) -> iced::widget::Row<'static, Message> {
    let song_id = task.song_id;
    let actions = if task.missing {
        row![
            button(text(locale.get(Key::DownloadRetry)).size(tokens.text(TextRole::Label)))
                .style(button::secondary)
                .on_press_maybe((task.ncm_id > 0).then_some(Message::DownloadSong(song_id)))
        ]
    } else {
        row![
            svg_btn(crate::ui::icons::PLAY, Message::PlaySong(song_id), tokens),
            svg_btn(
                crate::ui::icons::EDIT,
                Message::EditSongTags(song_id),
                tokens
            ),
            svg_btn(
                crate::ui::icons::FOLDER,
                Message::RevealDownload(song_id),
                tokens
            )
        ]
    };
    actions
        .push(iced::widget::tooltip(
            svg_btn(
                crate::ui::icons::TRASH,
                Message::DeleteDownloadHistory(song_id),
                tokens,
            ),
            text(locale.get(Key::RemoveHistory)).size(tokens.text(TextRole::Caption)),
            iced::widget::tooltip::Position::Top,
        ))
        .spacing(tokens.space(4.))
        .align_y(Alignment::Center)
}

fn quality_tone(
    quality: crate::features::settings::MusicQuality,
) -> rustle_ui::theme::decoration::Tone {
    use crate::features::settings::MusicQuality;
    use rustle_ui::theme::decoration::Tone;
    match quality {
        MusicQuality::Standard => Tone::Slate,
        MusicQuality::Higher | MusicQuality::Dolby => Tone::Cyan,
        MusicQuality::High => Tone::Green,
        MusicQuality::Lossless | MusicQuality::JvEffect => Tone::Violet,
        MusicQuality::HiRes => Tone::Gold,
        MusicQuality::Sky => Tone::Blue,
        MusicQuality::JyMaster => Tone::Orange,
    }
}

fn download_cover(
    task: &DownloadTask,
    image_state: &ImageState,
    tokens: UiTokens,
) -> Element<'static, Message> {
    let render = |kind, handle| {
        cover_image::custom(
            handle,
            kind,
            tokens.size(56.0),
            tokens.cover_radius(CoverRadiusRole::Thumbnail),
            tokens,
        )
    };
    let DownloadStatus::Completed(path) = &task.status else {
        let kind = ImageKind::SongCover;
        return render(kind, image_state.get(kind, task.ncm_id));
    };
    let kind = ImageKind::LocalSongCover;
    let path = path.to_string_lossy();
    let Some(id) = crate::image::download_cover_id(&path).filter(|_| !task.missing) else {
        return render(kind, None);
    };
    let handle = image_state.get(kind, id);
    let cover = render(kind, handle);
    if handle.is_some() {
        return cover;
    }
    let generation = image_state.generation;
    let path = path.into_owned();
    iced::widget::Sensor::new(cover)
        .key((generation, id))
        .on_show(move |_| Message::DownloadCoverVisible(generation, path.clone()))
        .into()
}

fn quality_badge_el(
    label: &'static str,
    tone: rustle_ui::theme::decoration::Tone,
    tokens: UiTokens,
) -> Element<'static, Message> {
    container(
        text(label)
            .size(tokens.text(TextRole::Micro))
            .style(move |theme| text::Style {
                color: Some(rustle_ui::theme::decoration::ink(tone, theme)),
            }),
    )
    .padding(
        Padding::new(tokens.space(1.0))
            .left(tokens.space(6.0))
            .right(tokens.space(6.0)),
    )
    .style(move |_theme| container::Style {
        background: Some(Background::Color(
            rustle_ui::theme::decoration::ink(tone, _theme).scale_alpha(0.15),
        )),
        border: iced::Border {
            radius: tokens.radius(RadiusRole::Small).into(),
            width: tokens.size(1.0),
            color: rustle_ui::theme::decoration::ink(tone, _theme).scale_alpha(0.25),
        },
        ..Default::default()
    })
    .into()
}

fn format_size(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f32 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f32 / 1024.0)
    } else {
        format!("{} B", bytes)
    }
}

// ── Button helpers (SVG icons, no emoji) ─────────────────────────────────

fn svg_btn(icon_svg: &'static str, msg: Message, tokens: UiTokens) -> Element<'static, Message> {
    button(
        container(
            svg(svg::Handle::from_memory(icon_svg.as_bytes()))
                .width(tokens.icon(crate::ui::responsive::IconRole::Small))
                .height(tokens.icon(crate::ui::responsive::IconRole::Small))
                .style(|theme, _status| svg::Style {
                    color: Some(theme::text_secondary(theme)),
                }),
        )
        .center(Length::Fill),
    )
    .on_press(msg)
    .width(tokens.target(TargetRole::Control))
    .height(tokens.target(TargetRole::Control))
    .padding(0)
    .style(move |theme, status| {
        let bg = if status == button::Status::Hovered {
            Background::Color(theme::surface(theme))
        } else {
            Background::Color(Color::TRANSPARENT)
        };
        button::Style {
            background: Some(bg),
            border: iced::Border {
                radius: tokens.radius(RadiusRole::Medium).into(),
                ..Default::default()
            },
            ..Default::default()
        }
    })
    .into()
}

fn icon_danger_btn(song_id: i64, tokens: UiTokens) -> Element<'static, Message> {
    button(
        container(
            svg(svg::Handle::from_memory(crate::ui::icons::CLOSE.as_bytes()))
                .width(tokens.icon(crate::ui::responsive::IconRole::Small))
                .height(tokens.icon(crate::ui::responsive::IconRole::Small))
                .style(|theme, status| svg::Style {
                    color: Some(if status == svg::Status::Hovered {
                        theme::danger(theme)
                    } else {
                        theme::text_muted(theme)
                    }),
                }),
        )
        .center(Length::Fill),
    )
    .on_press(Message::DownloadCancel(song_id))
    .width(tokens.target(TargetRole::Control))
    .height(tokens.target(TargetRole::Control))
    .padding(0)
    .style(move |_theme, status| {
        let bg = if status == button::Status::Hovered {
            Background::Color(theme::danger(_theme).scale_alpha(0.1))
        } else {
            Background::Color(Color::TRANSPARENT)
        };
        button::Style {
            background: Some(bg),
            border: iced::Border {
                radius: tokens.radius(RadiusRole::Pill).into(),
                ..Default::default()
            },
            ..Default::default()
        }
    })
    .into()
}
