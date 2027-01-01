//! Responsive playlist grid and single-row layouts.

use iced::widget::{Space, column, responsive, row};
use iced::{Element, Fill};

use crate::api::PlaylistSummary;
use crate::app::{ImageState, Message};
use crate::image::{ImageKind, ImageVariant};
use crate::ui::animation::HoverAnimations;
use crate::ui::responsive::{
    CardMetrics, ResponsiveContext, playlist_card_metrics, playlist_grid_layout_for_width,
};
use crate::ui::widgets::playlist_card;

fn needs_detail(edge: f32, scale: f32) -> bool {
    edge * scale * playlist_card::HOVER_IMAGE_SCALE > f32::from(ImageVariant::Thumbnail.edge())
}

#[derive(Default)]
pub(crate) struct DiscoverCover<'a> {
    pub handle: Option<&'a iced::widget::image::Handle>,
    request: Option<(u64, ImageKind, u64, u64, &'static [ImageVariant])>,
}

impl<'a> DiscoverCover<'a> {
    pub fn new(images: &'a ImageState, kind: ImageKind, id: u64, edge: f32) -> Self {
        let mut cover = Self {
            handle: images.get(kind, id),
            request: None,
        };
        let Some(url) = images.known_sources.get(&(kind, id)) else {
            return cover;
        };
        let detail = needs_detail(edge, images.window_scale.unwrap_or(1.0));
        let ready =
            detail && images.has_current_remote_variant(kind, id, ImageVariant::Detail, url);
        if ready {
            cover.handle = images.get_variant(kind, id, ImageVariant::Detail);
        }
        let footer = kind == ImageKind::PlaylistCover
            && images.thumbnail_entry(kind, id).is_some_and(|entry| {
                entry.processing_version.is_some() && entry.playlist_footer_handle.is_none()
            });
        let variants: &'static [ImageVariant] = match (footer, detail && !ready) {
            (true, true) => &[ImageVariant::Thumbnail, ImageVariant::Detail],
            (true, false) => &[ImageVariant::Thumbnail],
            (false, true) => &[ImageVariant::Detail],
            (false, false) => return cover,
        };
        cover.request = Some((
            images.generation,
            kind,
            id,
            crate::image::source_url_digest(url),
            variants,
        ));
        cover
    }

    pub fn wrap(self, card: Element<'a, Message>) -> Element<'a, Message> {
        let sensor = iced::widget::Sensor::new(card).key(self.request);
        if let Some((generation, kind, id, _, variants)) = self.request {
            sensor
                .on_show(move |_| Message::DiscoverCoverVisible(generation, kind, id, variants))
                .into()
        } else {
            sensor.into()
        }
    }
}

fn card<'a>(
    playlist: &'a PlaylistSummary,
    image_state: &'a ImageState,
    animations: &'a HoverAnimations<u64>,
    metrics: CardMetrics,
    context: ResponsiveContext,
) -> Element<'a, Message> {
    let hover_progress = animations.get_progress(&playlist.id);
    let cover = DiscoverCover::new(
        image_state,
        ImageKind::PlaylistCover,
        playlist.id,
        metrics.width,
    );
    let card = playlist_card::view_with_metrics(
        &playlist.name,
        cover.handle,
        image_state.get_playlist_footer(playlist.id),
        hover_progress,
        Message::OpenNcmPlaylist(playlist.id),
        Message::PlayDiscoverPlaylist(playlist.id),
        Message::HoverDiscoverPlaylist(Some(playlist.id)),
        Message::HoverDiscoverPlaylist(None),
        metrics,
        context.tokens,
    );
    cover.wrap(card)
}

/// Render one complete responsive row using the shared card token policy.
pub fn view_single_row<'a>(
    playlists: &'a [PlaylistSummary],
    image_state: &'a ImageState,
    animations: &'a HoverAnimations<u64>,
    context: ResponsiveContext,
) -> Element<'a, Message> {
    responsive(move |size| -> Element<'a, Message> {
        let layout = playlist_grid_layout_for_width(context, size.width, 8);
        let metrics = layout.metrics;
        let columns = layout.columns;
        let cards = playlists
            .iter()
            .take(columns)
            .map(|playlist| card(playlist, image_state, animations, metrics, context))
            .collect::<Vec<_>>();

        if cards.is_empty() {
            Space::new().width(Fill).height(metrics.height).into()
        } else {
            row(cards).spacing(metrics.gap).into()
        }
    })
    .width(Fill)
    .height(iced::Length::Shrink)
    .into()
}

/// Render a complete responsive wrapping grid for full-list views.
pub fn view<'a>(
    playlists: &'a [PlaylistSummary],
    image_state: &'a ImageState,
    animations: &'a HoverAnimations<u64>,
    max_items: Option<usize>,
    context: ResponsiveContext,
) -> Element<'a, Message> {
    let base_metrics = playlist_card_metrics(context);
    let items = playlists
        .iter()
        .take(max_items.unwrap_or(usize::MAX))
        .collect::<Vec<_>>();
    if items.is_empty() {
        return Space::new().width(Fill).height(base_metrics.height).into();
    }

    responsive(move |size| -> Element<'a, Message> {
        let layout = playlist_grid_layout_for_width(context, size.width, 8);
        let metrics = layout.metrics;
        let columns = layout.columns;
        let rows = items
            .chunks(columns)
            .map(|chunk| {
                let cards = chunk
                    .iter()
                    .map(|playlist| card(playlist, image_state, animations, metrics, context))
                    .collect::<Vec<_>>();
                row(cards).spacing(metrics.gap).into()
            })
            .collect::<Vec<Element<'a, Message>>>();

        column(rows).spacing(metrics.gap).into()
    })
    .width(Fill)
    .height(iced::Length::Shrink)
    .into()
}

#[cfg(test)]
mod tests {
    use super::{DiscoverCover, ImageKind, ImageState, ImageVariant};
    use crate::ui::responsive::{ResponsiveContext, playlist_grid_layout_for_width};
    use iced::Size;

    #[test]
    fn cover_resolution_includes_display_scale_and_hover_zoom() {
        assert!(!super::needs_detail(192.0, 1.5));
        assert!(super::needs_detail(192.0, 2.0));
        assert!(super::needs_detail(298.0, 1.0));
    }

    #[test]
    fn visible_playlist_recovers_evicted_footer_without_requesting_detail() {
        let mut images = ImageState::default();
        let kind = ImageKind::PlaylistCover;
        let variant = ImageVariant::Thumbnail;
        let source = "https://example.invalid/cover.jpg";
        let entry = crate::image::artwork::prepare(
            kind,
            variant,
            std::env::temp_dir().join("playlist.jpg"),
            source.into(),
            image::DynamicImage::new_rgb8(300, 300),
        );
        images.known_sources.insert((kind, 0), source.into());
        images.set_reduced_budget(true);
        for id in 0..20 {
            images.insert_prepared(kind, id, variant, entry.clone());
        }
        images.set_reduced_budget(false);
        assert!(images.get(kind, 0).is_some());
        assert!(images.get_playlist_footer(0).is_none());
        let cover = DiscoverCover::new(&images, kind, 0, 180.0);
        assert_eq!(cover.request.unwrap().4, &[ImageVariant::Thumbnail]);
        let large = DiscoverCover::new(&images, kind, 0, 360.0);
        assert_eq!(
            large.request.unwrap().4,
            &[ImageVariant::Thumbnail, ImageVariant::Detail]
        );
        assert!(!images.has_current_remote_variant(kind, 0, variant, source));
        images.insert_prepared(kind, 0, variant, entry);
        assert!(images.get_playlist_footer(0).is_some());
        assert!(matches!(
            images.get(kind, 0),
            Some(iced::widget::image::Handle::Path(..))
        ));
        assert!(
            DiscoverCover::new(&images, kind, 0, 180.0)
                .request
                .is_none()
        );
    }

    #[test]
    fn visible_cover_uses_thumbnail_until_matching_detail_arrives() {
        let mut images = ImageState::default();
        images.window_scale = Some(2.0);
        let kind = ImageKind::PlaylistCover;
        let id = 42;
        images.insert_path(kind, id, "thumbnail.png".into());
        images.known_sources.insert((kind, id), "current".into());
        let pending = DiscoverCover::new(&images, kind, id, 180.0);
        assert!(pending.request.is_some());
        assert_eq!(pending.handle, images.get(kind, id));

        let detail = crate::image::artwork::prepare(
            kind,
            ImageVariant::Detail,
            "detail.png".into(),
            "current".into(),
            image::DynamicImage::new_rgb8(2, 2),
        );
        images.insert_prepared(kind, id, ImageVariant::Detail, detail);
        let ready = DiscoverCover::new(&images, kind, id, 180.0);
        assert!(ready.request.is_none());
        assert_eq!(
            ready.handle,
            images.get_variant(kind, id, ImageVariant::Detail)
        );

        images
            .known_sources
            .insert((kind, id), "replacement".into());
        let stale = DiscoverCover::new(&images, kind, id, 180.0);
        assert!(stale.request.is_some());
        assert_eq!(stale.handle, images.get(kind, id));
    }

    fn visible_column_count(available_width: f32, context: ResponsiveContext) -> usize {
        playlist_grid_layout_for_width(context, available_width, 8).columns
    }

    #[test]
    fn responsive_row_never_reports_zero_columns() {
        let context = ResponsiveContext::from_viewport(Size::new(1_920.0, 1_080.0));
        assert!(visible_column_count(0.0, context) >= 1);
        assert!(visible_column_count(160.0, context) >= 1);
    }

    #[test]
    fn contextual_grid_uses_complete_cards_for_validation_viewports() {
        let fixtures = [
            (Size::new(1_440.0, 900.0), 1_116.0, 6),
            (Size::new(1_920.0, 1_080.0), 1_560.0, 8),
            (Size::new(2_560.0, 1_440.0), 2_080.0, 8),
            (Size::new(2_558.0, 1_398.0), 2_078.5, 8),
            (Size::new(960.0, 1_080.0), 828.0, 5),
            (Size::new(1_280.0, 1_440.0), 1_104.0, 5),
            (Size::new(1_280.0, 720.0), 969.0, 5),
            (Size::new(768.0, 1_024.0), 642.0, 3),
            (Size::new(720.0, 800.0), 601.0, 3),
            (Size::new(960.0, 540.0), 841.0, 5),
            (Size::new(560.0, 800.0), 502.0, 3),
        ];

        for (viewport, available_width, expected_columns) in fixtures {
            let context = ResponsiveContext::from_viewport(viewport);
            assert_eq!(
                visible_column_count(available_width, context),
                expected_columns,
                "unexpected complete playlist-card columns for {viewport:?}"
            );
        }
    }

    #[test]
    fn expanded_rows_fill_six_or_eight_complete_cards_without_touching_half_width() {
        let fixtures = [
            (Size::new(1_440.0, 900.0), 1_116.0, 6),
            (Size::new(1_920.0, 1_080.0), 1_560.0, 8),
            (Size::new(2_560.0, 1_440.0), 2_080.0, 8),
            (Size::new(960.0, 1_080.0), 828.0, 5),
        ];

        for (viewport, available_width, expected_columns) in fixtures {
            let context = ResponsiveContext::from_viewport(viewport);
            let layout = playlist_grid_layout_for_width(context, available_width, 8);
            assert_eq!(layout.columns, expected_columns);
            assert!(layout.metrics.width > 0.0);
            assert!(
                layout.metrics.width * expected_columns as f32
                    + layout.metrics.gap * expected_columns.saturating_sub(1) as f32
                    <= available_width + 0.001
            );
        }
    }
}
