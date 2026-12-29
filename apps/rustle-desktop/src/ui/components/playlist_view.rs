//! Reusable playlist view component
//!
//! A generic song list component with virtual scrolling, hover animations,
//! and customizable columns. Can be used for playlists, albums, search results, etc.
//!
//! Performance optimizations:
//! - Pre-computed display strings (no format! in render loop)
//! - Pre-loaded image handles (no disk IO in render loop)
//! - Cached SVG handles (no repeated parsing)

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::LazyLock;

use iced::widget::text::{Ellipsis, Wrapping};
use iced::widget::{Space, button, column, container, mouse_area, row, svg, text};
use iced::{Alignment, Color, Element, Fill, Length, Padding};
use rustle_ui::theme::decoration::{self, Tone};

use crate::app::{ImageState, Message};
use crate::i18n::{Key, Locale};
use crate::ui::animation::{SmoothScrollEvent, SmoothScrollTarget};
use crate::ui::responsive::{
    CoverRadiusRole, LayoutProfile, ResponsiveContext, TargetRole, TextRole, UiTokens,
};
use crate::ui::theme::BOLD_WEIGHT;
use crate::ui::widgets::{VirtualList, VirtualListState};
use crate::ui::{icons, theme, widgets};
use crate::utils::Source;

/// Song row height constant for virtual list
// Visual dimensions are 1080P reference pixels resolved through `UiTokens`.
pub const SONG_ROW_HEIGHT: f32 = 62.0;
/// Favorite glyph size is intentionally smaller than its interaction target.
const FAVORITE_GLYPH_SIZE: f32 = 16.0;

/// Resolve the virtual-list row height from the current root rem.
#[inline]
fn song_row_height(tokens: UiTokens) -> f32 {
    tokens.size(SONG_ROW_HEIGHT)
}

#[inline]
fn favorite_glyph_size(tokens: UiTokens) -> f32 {
    tokens.size(FAVORITE_GLYPH_SIZE)
}

#[inline]
fn favorite_crossfade(progress: f32) -> (f32, f32) {
    let favorite_opacity = progress.clamp(0.0, 1.0);
    (1.0 - favorite_opacity, favorite_opacity)
}

/// Pre-cached SVG handles to avoid repeated parsing in render loop
static PLAY_ICON_HANDLE: LazyLock<svg::Handle> =
    LazyLock::new(|| svg::Handle::from_memory(icons::PLAY.as_bytes()));
static PLAYING_ICON_HANDLE: LazyLock<svg::Handle> =
    LazyLock::new(|| svg::Handle::from_memory(icons::PLAYING.as_bytes()));
static HEART_ICON_HANDLE: LazyLock<svg::Handle> =
    LazyLock::new(|| svg::Handle::from_memory(icons::HEART.as_bytes()));
static HEART_OUTLINE_ICON_HANDLE: LazyLock<svg::Handle> =
    LazyLock::new(|| svg::Handle::from_memory(icons::HEART_OUTLINE.as_bytes()));
static CLOCK_ICON_HANDLE: LazyLock<svg::Handle> =
    LazyLock::new(|| svg::Handle::from_memory(icons::CLOCK.as_bytes()));

/// Song item data for display in the list
/// All display strings and image handles are pre-computed for performance
#[derive(Debug, Clone)]
pub struct SongItem {
    pub id: i64,
    /// Stable image-cache identity. Persisted NCM rows may have a positive DB
    /// ID, so the view must not re-derive this from `id` alone.
    pub cover_key: Option<(crate::image::ImageKind, u64)>,
    /// Remote cover URL when the row represents an online song.
    /// Local songs resolve their cover through the local image cache.
    pub cover_url: Option<String>,
    /// Pre-formatted index string to avoid format! in render loop
    pub index_str: String,
    /// Original title for search/filter
    pub title: String,
    /// Original artist for search/filter
    pub artist: String,
    /// Pre-normalized searchable text to avoid lowercasing on every view rebuild.
    search_text: String,
    pub display_album: String,
    pub duration: String,
    pub added_date: Option<i64>,
    pub quality: Option<crate::api::NcmQualityLevel>,
    pub(crate) local_quality: Option<crate::metadata::quality::LocalQuality>,
    pub availability: crate::api::TrackAvailability,
    /// Song source for display badge
    pub source: Source,
}

pub struct SongItemData {
    pub id: i64,
    pub cover_key: Option<(crate::image::ImageKind, u64)>,
    pub cover_url: Option<String>,
    pub index: usize,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: String,
    pub added_date: Option<i64>,
    pub source: Source,
}

impl SongItem {
    /// Create a new SongItem with pre-computed display values.
    /// Cover resolution is deferred to `image::resolve`.
    pub fn new(data: SongItemData) -> Self {
        let SongItemData {
            id,
            cover_key,
            cover_url,
            index,
            title,
            artist,
            album,
            duration,
            added_date,
            source,
        } = data;
        let display_album = album.clone();
        let index_str = index.to_string();
        let search_text = format!(
            "{}\n{}\n{}",
            title.to_lowercase(),
            artist.to_lowercase(),
            album.to_lowercase()
        );

        Self {
            id,
            cover_key,
            cover_url,
            index_str,
            title,
            artist,
            search_text,
            display_album,
            duration,
            added_date,
            source,
            quality: None,
            local_quality: matches!(
                cover_key,
                Some((crate::image::ImageKind::LocalSongCover, _))
            )
            .then(Default::default),
            availability: crate::api::TrackAvailability::Unknown,
        }
    }
}

#[derive(Clone, Copy)]
pub struct PlayingTrack<'a> {
    pub id: i64,
    pub quality: Option<&'a str>,
}

pub struct SongListView<'a> {
    pub focused_song: Option<i64>,
    pub selected: Option<&'a HashSet<i64>>,
    pub locale: Locale,
    pub songs: &'a [SongItem],
    pub filtered_indices: Option<Vec<usize>>,
    pub image_state: &'a ImageState,
    pub song_animations: &'a crate::ui::animation::HoverAnimations<i64>,
    pub liked_songs: Option<&'a HashSet<u64>>,
    pub columns: PlaylistColumns,
    pub scroll_state: Rc<RefCell<VirtualListState>>,
    pub playing_track: Option<PlayingTrack<'a>>,
    pub context: ResponsiveContext,
}

/// Configuration for playlist view columns
#[derive(Debug, Clone, Copy)]
pub struct PlaylistColumns {
    pub playlist_access: bool,
    /// Search results already have a single known source.
    pub show_source: bool,
    /// Show the like button column (for online playlists)
    pub show_like: bool,
    /// Show the added date column (for local playlists)
    pub show_added_date: bool,
    /// Show album column
    pub show_album: bool,
    /// Use a compact detail-row composition while retaining secondary data.
    pub compact: bool,
}

impl Default for PlaylistColumns {
    fn default() -> Self {
        Self {
            playlist_access: false,
            show_source: true,
            show_like: true,
            show_added_date: false,
            show_album: true,
            compact: false,
        }
    }
}

impl PlaylistColumns {
    /// Configuration for local playlists (with added date, no like button)
    pub fn local() -> Self {
        Self {
            show_like: false,
            show_added_date: true,
            ..Self::default()
        }
    }

    /// Configuration for online/cloud playlists (with like button, no added date)
    pub fn online() -> Self {
        Self::default()
    }

    /// Adapt the table columns to the available composition profile.
    pub fn for_context(self, context: ResponsiveContext) -> Self {
        let compact = matches!(
            context.profile,
            LayoutProfile::Compact | LayoutProfile::Tablet | LayoutProfile::Narrow
        );
        Self { compact, ..self }
    }
}

/// Build the song list header row
pub fn build_header(
    locale: Locale,
    columns: PlaylistColumns,
    context: ResponsiveContext,
) -> Element<'static, Message> {
    let tokens = context.tokens;
    let mut header_items: Vec<Element<'static, Message>> = vec![
        container(
            text(locale.get(Key::PlaylistHeaderNumber))
                .size(tokens.text(TextRole::Label))
                .style(|theme| text::Style {
                    color: Some(theme::header_text(theme)),
                }),
        )
        .width(tokens.size(48.0))
        .center_x(tokens.size(48.0))
        .into(),
        Space::new().width(tokens.space(44.0)).into(), // Cover space
        Space::new().width(tokens.space(14.0)).into(),
        text(locale.get(Key::PlaylistHeaderTitle))
            .size(tokens.text(TextRole::Label))
            .style(|theme| text::Style {
                color: Some(theme::header_text(theme)),
            })
            .into(),
        Space::new().width(Fill).into(),
    ];

    if columns.show_album && !columns.compact {
        header_items.push(
            container(
                text(locale.get(Key::PlaylistHeaderAlbum))
                    .size(tokens.text(TextRole::Label))
                    .style(|theme| text::Style {
                        color: Some(theme::header_text(theme)),
                    }),
            )
            .width(tokens.size(200.0))
            .into(),
        );
    }

    if columns.show_added_date && !columns.compact {
        header_items.push(
            container(
                text(locale.get(Key::PlaylistHeaderAddedDate))
                    .size(tokens.text(TextRole::Label))
                    .style(|theme| text::Style {
                        color: Some(theme::header_text(theme)),
                    }),
            )
            .width(tokens.size(90.0))
            .into(),
        );
    }

    // Duration/clock icon column - use cached handle
    header_items.push(
        container(
            svg(CLOCK_ICON_HANDLE.clone())
                .width(tokens.icon(crate::ui::responsive::IconRole::Small))
                .height(tokens.icon(crate::ui::responsive::IconRole::Small))
                .style(|theme, _status| svg::Style {
                    color: Some(theme::opaque_color(theme::header_text(theme))),
                })
                .opacity(0.6_f32),
        )
        .width(tokens.size(50.0))
        .center_x(tokens.size(50.0))
        .into(),
    );

    let header = row(header_items).align_y(Alignment::Center).padding(
        Padding::new(tokens.space(14.0))
            .left(tokens.space(20.0))
            .right(tokens.space(24.0)),
    );

    let header_container = container(header).width(Fill);

    // Divider line
    let divider = container(Space::new().height(tokens.size(1.0)))
        .width(Fill)
        .padding(
            Padding::new(0.0)
                .left(tokens.space(20.0))
                .right(tokens.space(20.0)),
        )
        .style(|theme| iced::widget::container::Style {
            background: Some(iced::Background::Color(theme::divider(theme))),
            ..Default::default()
        });

    column![
        header_container,
        divider,
        Space::new().height(tokens.space(8.0)),
    ]
    .spacing(0)
    .width(Fill)
    .into()
}

/// Build the virtual song list
pub fn build_list<'a>(view: SongListView<'a>) -> Element<'a, Message> {
    build_list_for_target(view, SmoothScrollTarget::PlaylistSongs)
}

/// Reuse the complete playlist row and image-demand contract on search pages.
pub fn build_search_list<'a>(mut view: SongListView<'a>) -> Element<'a, Message> {
    view.columns.show_source = false;
    build_list_for_target(view, SmoothScrollTarget::SearchSongs).map(|message| match message {
        Message::HoverSong(id) => Message::HoverSearchSong(id),
        Message::PlaySong(id) => Message::PlaySearchSong(id.unsigned_abs()),
        other => other,
    })
}

fn build_list_for_target<'a>(
    view: SongListView<'a>,
    target: SmoothScrollTarget,
) -> Element<'a, Message> {
    let SongListView {
        focused_song,
        selected,
        locale,
        songs,
        filtered_indices,
        image_state,
        song_animations,
        liked_songs,
        columns,
        scroll_state,
        playing_track,
        context,
    } = view;
    let tokens = context.tokens;
    let row_height = song_row_height(tokens);
    let filtered_indices = filtered_indices.map(Rc::new);
    let song_count = filtered_indices
        .as_ref()
        .map_or(songs.len(), |idx| idx.len());

    if song_count == 0 {
        return container(
            text(locale.get(Key::PlaylistNoSongs))
                .size(tokens.text(TextRole::Body))
                .style(|theme| text::Style {
                    color: Some(theme::dimmed_text(theme)),
                }),
        )
        .width(Fill)
        .padding(Padding::new(tokens.space(32.0)))
        .center_x(Fill)
        .into();
    }

    let indices_for_builder = filtered_indices.clone();
    let indices_for_hover = filtered_indices.clone();
    let item_builder = move |index: usize| -> Element<'a, Message> {
        let song_index = indices_for_builder
            .as_ref()
            .and_then(|indices| indices.get(index).copied())
            .unwrap_or(index);

        let Some(song) = songs.get(song_index) else {
            return Space::new().height(row_height).into();
        };

        let playing = playing_track.filter(|track| track.id == song.id);
        let animation_progress = song_animations.get_progress(&song.id);
        container(build_song_row(
            SongRowStyle {
                selected: focused_song == Some(song.id)
                    || selected.is_some_and(|ids| ids.contains(&song.id)),
                locale,
                columns,
                tokens,
            },
            song,
            image_state,
            playing,
            animation_progress,
            liked_songs,
        ))
        .padding(
            Padding::new(tokens.space(1.0))
                .left(tokens.space(12.0))
                .right(tokens.space(12.0)),
        )
        .into()
    };

    let indices_for_key = filtered_indices.clone();
    let indices_for_visible = filtered_indices.clone();
    let songs_for_visible = songs;
    let image_generation = image_state.generation;
    let image_token = image_generation.wrapping_add(image_state.artwork_epoch << 32);

    VirtualList::new(song_count, row_height, tokens, item_builder)
        .keyed_by(move |index| {
            let song_index = indices_for_key
                .as_ref()
                .and_then(|indices| indices.get(index).copied())
                .unwrap_or(index);

            songs
                .get(song_index)
                .map(|song| (song.id, song_index))
                .unwrap_or((i64::MIN, index))
        })
        .state(scroll_state)
        .width(Length::Fill)
        .height(Length::Fill)
        .spacing(0.0)
        .on_empty_area(Message::HoverSong(None))
        .on_item_hover(move |index| {
            let song_index = indices_for_hover
                .as_ref()
                .and_then(|indices| indices.get(index).copied())
                .unwrap_or(index);
            let song_id = songs.get(song_index).map(|s| s.id);
            Message::HoverSong(song_id)
        })
        .on_smooth_scroll(move |delta| {
            Message::SmoothScroll(SmoothScrollEvent::Requested { target, delta })
        })
        .on_smooth_scroll_cancel(Message::SmoothScroll(SmoothScrollEvent::Cancelled {
            target,
        }))
        .on_visible_range(move |(start, end)| {
            let mut images = Vec::new();
            let mut probes = Vec::new();
            for index in start..end {
                let song_index = indices_for_visible
                    .as_ref()
                    .and_then(|indices| indices.get(index).copied())
                    .unwrap_or(index);
                let Some(song) = songs_for_visible.get(song_index) else {
                    continue;
                };
                let Some((kind, id)) = song.cover_key else {
                    continue;
                };
                let url = song
                    .cover_url
                    .clone()
                    .unwrap_or_else(|| format!("ncm://{id}"));
                if let Some(slot) = &song.local_quality
                    && slot.pending()
                    && crate::metadata::quality::is_audio_path(&url)
                {
                    probes.push((url.clone(), slot.clone()));
                }
                images.push((kind, id, url));
            }
            Message::ImageViewportChanged(image_generation, images, probes)
        })
        .visible_range_token(image_token)
        .into()
}

struct SongRowStyle {
    selected: bool,
    locale: Locale,
    columns: PlaylistColumns,
    tokens: UiTokens,
}

#[derive(Debug, PartialEq)]
enum AccessMark {
    Vip,
    NoSource,
    Label(&'static str),
    Hidden,
}

fn access_mark(
    playlist: bool,
    availability: &crate::api::TrackAvailability,
    locale: Locale,
) -> AccessMark {
    use crate::api::TrackAvailability;
    match availability {
        TrackAvailability::Unavailable => AccessMark::NoSource,
        TrackAvailability::VipOnly if playlist => AccessMark::Vip,
        TrackAvailability::Free | TrackAvailability::VipOnlyHighRate if playlist => {
            AccessMark::Hidden
        }
        _ => locale
            .availability(availability)
            .map_or(AccessMark::Hidden, AccessMark::Label),
    }
}

fn access_badge(label: &'static str, tone: Tone, tokens: UiTokens) -> Element<'static, Message> {
    container(
        text(label)
            .font(iced::Font::DEFAULT.weight(BOLD_WEIGHT))
            .size(tokens.text(TextRole::Micro))
            .line_height(text::LineHeight::Relative(1.15))
            .wrapping(Wrapping::None)
            .style(move |theme| text::Style {
                color: Some(decoration::ink(tone, theme)),
            }),
    )
    .padding([tokens.size(2.0), tokens.size(5.0)])
    .style(move |theme| {
        let ink = decoration::ink(tone, theme);
        container::Style {
            background: Some(ink.scale_alpha(0.13).into()),
            border: iced::Border {
                width: tokens.size(1.0).max(1.0),
                radius: tokens.size(4.0).into(),
                color: ink.scale_alpha(0.55),
            },
            ..Default::default()
        }
    })
    .into()
}

/// Build a single song row with hover effect
fn build_song_row(
    style: SongRowStyle,
    song: &SongItem,
    image_state: &ImageState,
    playing: Option<PlayingTrack<'_>>,
    animation_progress: f32,
    liked_songs: Option<&HashSet<u64>>,
) -> Element<'static, Message> {
    let SongRowStyle {
        selected,
        locale,
        columns,
        tokens,
    } = style;
    let song_id = song.id;
    let is_playing = playing.is_some();

    // Clone strings for 'static lifetime (these are pre-computed, so cheap)
    let index_str = song.index_str.clone();
    let display_title = locale.track_title(&song.title).to_owned();
    let display_artist = locale.track_artist(&song.artist).to_owned();
    let display_album = locale.track_album(&song.display_album).to_owned();
    let duration = song.duration.clone();
    let added_date = if columns.show_added_date {
        song.added_date
            .map(|timestamp| crate::utils::format_relative_time(locale, timestamp))
            .unwrap_or_else(|| locale.get(Key::RecentlyPlayedList).to_owned())
    } else {
        String::new()
    };

    // --- Index or play icon (fixed slot width; content is re-diffed by VirtualList) ---
    // Keep both states mounted and cross-fade them. SVG opacity must be applied
    // through the widget's opacity field; alpha in `svg::Style::color` is only
    // a tint in the renderer and is not a reliable transparency control.
    let hover_progress = animation_progress.clamp(0.0, 1.0);
    let (duration_opacity, favorite_opacity) = favorite_crossfade(hover_progress);
    let hovered_icon = svg(PLAY_ICON_HANDLE.clone())
        .width(tokens.icon(crate::ui::responsive::IconRole::Small))
        .height(tokens.icon(crate::ui::responsive::IconRole::Small))
        .style(|theme, _status| svg::Style {
            color: Some(theme::text_primary(theme)),
        })
        .opacity(hover_progress);
    let index_content: Element<'static, Message> = if is_playing {
        let playing_icon = svg(PLAYING_ICON_HANDLE.clone())
            .width(tokens.icon(crate::ui::responsive::IconRole::Small))
            .height(tokens.icon(crate::ui::responsive::IconRole::Small))
            .style(|_theme, _status| svg::Style {
                color: Some(theme::accent(_theme)),
            })
            .opacity(1.0 - hover_progress);

        iced::widget::stack![
            container(playing_icon).center(Fill),
            container(hovered_icon).center(Fill),
        ]
        .width(Fill)
        .height(tokens.target(TargetRole::Icon))
        .into()
    } else {
        let index = text(index_str)
            .size(tokens.text(TextRole::BodyLarge))
            .style(move |theme| text::Style {
                color: Some(theme::dimmed_text(theme).scale_alpha(1.0 - hover_progress)),
            });

        // Stack clamps overlay layers to the base layer's size, so the base must
        // span the whole slot; otherwise a single-digit index shrinks the icon.
        iced::widget::stack![
            container(index).center(Fill),
            container(hovered_icon).center(Fill),
        ]
        .width(Fill)
        .height(tokens.target(TargetRole::Icon))
        .into()
    };
    let play = song_action(
        index_content,
        tokens.target(TargetRole::Icon),
        hover_progress,
        Message::PlaySong(song_id),
    );

    // --- Song cover (use pre-loaded handle, no disk IO) ---
    let cover_handle = song
        .cover_key
        .and_then(|(kind, id)| image_state.get(kind, id));
    let cover = crate::ui::components::cover_image::custom(
        cover_handle,
        crate::image::ImageKind::SongCover,
        tokens.size(44.0),
        tokens.cover_radius(CoverRadiusRole::Thumbnail),
        tokens,
    );

    let title = text(display_title)
        .size(tokens.text(TextRole::BodyLarge))
        .width(Fill)
        .wrapping(Wrapping::None)
        .ellipsis(Ellipsis::End)
        .style(move |theme| text::Style {
            color: Some(if is_playing {
                theme::accent(theme)
            } else {
                theme::text_primary(theme)
            }),
        })
        .font(iced::Font::DEFAULT.weight(BOLD_WEIGHT));
    // Keep badges next to the artist's intrinsic width, before compact album data.
    let mut secondary_line = row![].align_y(Alignment::Center).spacing(tokens.space(6.0));
    if columns.show_source {
        secondary_line = secondary_line.push(super::source_badge::source_badge(
            locale,
            song.source,
            tokens,
        ));
    }
    let access = access_mark(columns.playlist_access, &song.availability, locale);
    secondary_line = match access {
        AccessMark::Vip => secondary_line.push(access_badge("VIP", Tone::Gold, tokens)),
        AccessMark::NoSource => secondary_line.push(access_badge(
            locale.get(Key::Unavailable),
            Tone::Orange,
            tokens,
        )),
        _ => secondary_line,
    };
    let quality = match playing {
        Some(track) => track.quality,
        None => song.quality.map(|level| locale.quality_badge(level)),
    }
    .or_else(|| song.local_quality.as_ref()?.label());
    if let Some(quality) = quality {
        secondary_line = secondary_line.push(super::quality_badge::view(quality, tokens));
    }
    secondary_line = secondary_line.push(
        text(display_artist)
            .size(tokens.text(TextRole::Label))
            .width(Length::Fit.max(tokens.size(240.0)))
            .wrapping(Wrapping::None)
            .ellipsis(Ellipsis::End)
            .style(move |theme| text::Style {
                color: Some(theme::animated_text(theme, animation_progress)),
            }),
    );
    if let AccessMark::Label(label) = access {
        secondary_line = secondary_line.push(
            text(label)
                .size(tokens.text(TextRole::Caption))
                .wrapping(Wrapping::None)
                .style(|theme| text::Style {
                    color: Some(theme::text_muted(theme)),
                }),
        );
    }
    if columns.compact {
        let mut extra = display_album.clone();
        if columns.show_added_date && !added_date.is_empty() {
            if !extra.is_empty() {
                extra.push_str(" · ");
            }
            extra.push_str(&added_date);
        }
        if !extra.is_empty() {
            secondary_line = secondary_line.push(
                text(format!("· {extra}"))
                    .size(tokens.text(TextRole::Label))
                    .width(Fill)
                    .wrapping(Wrapping::None)
                    .ellipsis(Ellipsis::End)
                    .style(move |theme| text::Style {
                        color: Some(theme::animated_text(theme, animation_progress)),
                    }),
            );
        }
    }
    let title_info = column![title, secondary_line.width(Fill)].spacing(tokens.space(3.0));

    // --- Like button handling ---
    let ncm_song_id = if song_id < 0 {
        (-song_id) as u64
    } else {
        song_id as u64
    };
    let is_liked = liked_songs.is_some_and(|songs| songs.contains(&ncm_song_id));

    // Duration and favorite share one fixed trailing target at every profile.
    // Both widgets stay mounted while opacity alone performs the cross-fade,
    // preserving virtual-row geometry and touch/pointer event identity.
    let duration_or_like: Element<'static, Message> = if columns.show_like {
        let favorite_target_size = tokens.target(TargetRole::Icon);
        let favorite_glyph_size = favorite_glyph_size(tokens);
        let duration_text: Element<'static, Message> = container(
            text(duration)
                .size(tokens.text(TextRole::Body))
                .wrapping(Wrapping::None)
                .ellipsis(Ellipsis::End)
                .style(move |theme| text::Style {
                    color: Some(
                        theme::animated_text(theme, animation_progress * 0.8)
                            .scale_alpha(duration_opacity),
                    ),
                }),
        )
        .center(favorite_target_size)
        .into();

        let heart_handle = if is_liked {
            HEART_ICON_HANDLE.clone()
        } else {
            HEART_OUTLINE_ICON_HANDLE.clone()
        };
        let heart = song_action(
            svg(heart_handle)
                .width(favorite_glyph_size)
                .height(favorite_glyph_size)
                .style(move |theme, _status| svg::Style {
                    color: Some(if is_liked {
                        theme::accent(theme)
                    } else {
                        theme::text_primary(theme)
                    }),
                })
                .opacity(favorite_opacity)
                .into(),
            favorite_target_size,
            favorite_opacity,
            Message::ToggleFavorite(ncm_song_id),
        );

        container(iced::widget::stack![duration_text, heart])
            .width(tokens.size(50.0))
            .center_x(tokens.size(50.0))
            .into()
    } else {
        text(duration)
            .size(tokens.text(TextRole::Body))
            .wrapping(Wrapping::None)
            .ellipsis(Ellipsis::End)
            .style(move |theme| text::Style {
                color: Some(theme::animated_text(theme, animation_progress * 0.8)),
            })
            .into()
    };

    // --- Build row content (flattened structure) ---
    let mut row_items: Vec<Element<'static, Message>> = vec![
        container(play)
            .width(tokens.size(48.0))
            .center_x(tokens.size(48.0))
            .into(),
        cover,
        Space::new().width(tokens.space(14.0)).into(),
        title_info.width(Fill).into(),
    ];

    if columns.show_album && !columns.compact {
        row_items.push(
            text(display_album)
                .size(tokens.text(TextRole::Body))
                .wrapping(Wrapping::None)
                .ellipsis(Ellipsis::End)
                .style(move |theme| text::Style {
                    color: Some(theme::animated_text(theme, animation_progress)),
                })
                .width(tokens.size(200.0))
                .into(),
        );
    }

    if columns.show_added_date && !columns.compact {
        row_items.push(
            text(added_date)
                .size(tokens.text(TextRole::Body))
                .wrapping(Wrapping::None)
                .ellipsis(Ellipsis::End)
                .style(move |theme| text::Style {
                    color: Some(theme::animated_text(theme, animation_progress)),
                })
                .width(tokens.size(90.0))
                .into(),
        );
    }

    let duration_slot_width = tokens.size(50.0);
    row_items.push(
        container(duration_or_like)
            .width(duration_slot_width)
            .center_x(duration_slot_width)
            .into(),
    );

    let row_content = row(row_items).align_y(Alignment::Center).padding(
        Padding::new(tokens.space(8.0))
            .left(tokens.space(8.0))
            .right(tokens.space(12.0)),
    );

    let content = container(row_content).width(Fill).style(move |theme| {
        let bg_color = if selected {
            theme::accent(theme).scale_alpha(0.18)
        } else if animation_progress > 0.001 {
            theme::hover_bg_alpha(theme, 0.12 * animation_progress)
        } else {
            Color::TRANSPARENT
        };
        container::Style {
            background: Some(iced::Background::Color(bg_color)),
            border: iced::Border {
                radius: tokens
                    .radius(crate::ui::responsive::RadiusRole::Small)
                    .into(),
                ..Default::default()
            },
            text_color: Some(theme::text_primary(theme)),
            ..Default::default()
        }
    });

    // Hover is now handled by VirtualList's on_item_hover for reliable tracking
    mouse_area(content)
        .on_press(Message::SongPressed(song_id))
        .on_double_click(Message::SongDoubleClicked(song_id))
        .on_right_press(Message::RightClickSong(song_id))
        .into()
}

fn song_action(
    content: Element<'static, Message>,
    size: f32,
    opacity: f32,
    message: Message,
) -> Element<'static, Message> {
    let action = button(container(content).center(size))
        .width(size)
        .height(size)
        .padding(0)
        .style(transparent_button)
        .on_press(message);
    widgets::hover_surface(action)
        .style(move |theme, progress| container::Style {
            background: Some(iced::Background::Color(theme::hover_bg_alpha(
                theme,
                0.14 * opacity * progress,
            ))),
            border: iced::Border {
                radius: (size / 2.0).into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .scale_on_hover(1.06)
        .into()
}

fn transparent_button(
    _theme: &iced::Theme,
    _status: button::Status,
) -> iced::widget::button::Style {
    iced::widget::button::Style {
        background: None,
        ..Default::default()
    }
}

/// Filter songs by search query (title, artist, album)
pub fn filter_song_indices(songs: &[SongItem], query: &str) -> Option<Vec<usize>> {
    if query.is_empty() {
        return None;
    }

    let query_lower = query.to_lowercase();
    Some(
        songs
            .iter()
            .enumerate()
            .filter_map(|(index, song)| song.search_text.contains(&query_lower).then_some(index))
            .collect(),
    )
}

#[cfg(test)]
mod access_tests {
    use super::{AccessMark, PlaylistColumns, access_mark};
    use crate::api::TrackAvailability::*;
    use crate::i18n::{Language, Locale};

    #[test]
    fn unavailable_tracks_use_a_localized_badge_in_all_lists() {
        for (language, expected) in [
            (Language::Chinese, "无可用音源"),
            (Language::English, "No audio source available"),
        ] {
            let locale = Locale::new(language);
            assert_eq!(locale.availability(&Unavailable), Some(expected));
            for playlist in [true, false] {
                assert_eq!(
                    access_mark(playlist, &Unavailable, locale),
                    AccessMark::NoSource
                );
            }
        }
    }

    #[test]
    fn only_playlists_hide_free_and_high_rate_notices_and_badge_vip() {
        for language in [Language::Chinese, Language::English] {
            let locale = Locale::new(language);
            assert_eq!(access_mark(true, &VipOnly, locale), AccessMark::Vip);
            for availability in [Free, VipOnlyHighRate, Unknown] {
                assert_eq!(access_mark(true, &availability, locale), AccessMark::Hidden);
            }
            assert_eq!(
                access_mark(true, &Payment, locale),
                AccessMark::Label(locale.availability(&Payment).unwrap())
            );
            for availability in [Free, VipOnly, VipOnlyHighRate] {
                assert_eq!(
                    access_mark(
                        PlaylistColumns::online().playlist_access,
                        &availability,
                        locale
                    ),
                    AccessMark::Label(locale.availability(&availability).unwrap())
                );
            }
        }
    }
}

#[cfg(test)]
mod favorite_tests {
    use super::{FAVORITE_GLYPH_SIZE, favorite_crossfade, favorite_glyph_size};
    use crate::ui::responsive::{ResponsiveContext, TargetRole};
    use iced::Size;

    #[test]
    fn favorite_glyph_stays_smaller_than_its_hit_target() {
        let viewports = [
            Size::new(1_920.0, 1_080.0),
            Size::new(2_560.0, 1_440.0),
            Size::new(960.0, 1_080.0),
            Size::new(768.0, 1_024.0),
            Size::new(720.0, 800.0),
            Size::new(960.0, 540.0),
            Size::new(560.0, 800.0),
        ];

        for viewport in viewports {
            let context = ResponsiveContext::from_viewport(viewport);
            assert!(
                favorite_glyph_size(context.tokens) < context.tokens.target(TargetRole::Icon),
                "favorite glyph must not consume its hit target at {viewport:?}"
            );
            assert!(
                favorite_glyph_size(context.tokens) >= context.tokens.size(FAVORITE_GLYPH_SIZE),
                "favorite glyph must preserve the intended visual size at {viewport:?}"
            );
        }
    }

    #[test]
    fn favorite_glyph_uses_the_small_icon_reference_size() {
        assert_eq!(FAVORITE_GLYPH_SIZE, 16.0);
    }

    #[test]
    fn favorite_crossfade_hides_the_glyph_at_rest() {
        assert_eq!(favorite_crossfade(0.0), (1.0, 0.0));
        assert_eq!(favorite_crossfade(0.5), (0.5, 0.5));
        assert_eq!(favorite_crossfade(1.0), (0.0, 1.0));
        assert_eq!(favorite_crossfade(-1.0), (1.0, 0.0));
        assert_eq!(favorite_crossfade(2.0), (0.0, 1.0));
    }
}
