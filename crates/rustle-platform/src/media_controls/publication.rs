use super::{MediaMetadata, MediaPlaybackStatus, MediaState};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PLAYBACK_SYNC_INTERVAL: Duration = Duration::from_secs(2);
const POSITION_SYNC_TOLERANCE_US: u64 = 750_000;

#[derive(Default)]
pub(super) struct PublishedState {
    metadata: Option<Arc<MediaMetadata>>,
    playback: Option<(MediaPlaybackStatus, i64, Instant)>,
}

impl PublishedState {
    pub(super) fn sync_metadata(
        &mut self,
        metadata: &Arc<MediaMetadata>,
        publish: impl FnOnce(&MediaMetadata) -> bool,
    ) {
        if self.metadata.as_ref() == Some(metadata) {
            return;
        }
        self.metadata = publish(metadata).then(|| metadata.clone());
        self.playback = None;
    }

    pub(super) fn sync_playback(
        &mut self,
        state: &MediaState,
        now: Instant,
        publish: impl FnOnce(MediaPlaybackStatus, u64) -> bool,
    ) {
        let position = state.position_us.max(0);
        if let Some((status, previous, synced)) = self.playback
            && status == state.status
        {
            let elapsed = now.saturating_duration_since(synced);
            let unchanged = match status {
                MediaPlaybackStatus::Playing => {
                    elapsed < PLAYBACK_SYNC_INTERVAL
                        && previous
                            .saturating_add(elapsed.as_micros() as i64)
                            .abs_diff(position)
                            < POSITION_SYNC_TOLERANCE_US
                }
                MediaPlaybackStatus::Paused => position == previous,
                MediaPlaybackStatus::Stopped => true,
            };
            if unchanged {
                return;
            }
        }
        self.playback =
            publish(state.status, position as u64).then_some((state.status, position, now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_ticks_skip_both_calls_but_late_art_and_failed_updates_retry() {
        let mut published = PublishedState::default();
        let mut state = MediaState::default();
        let now = Instant::now();
        let mut calls = (0, 0);
        let mut tick = |state: &MediaState, metadata_ok, playback_ok| {
            published.sync_metadata(&state.metadata, |_| {
                calls.0 += 1;
                metadata_ok
            });
            published.sync_playback(state, now, |_, _| {
                calls.1 += 1;
                playback_ok
            });
            calls
        };
        assert_eq!(tick(&state, true, true), (1, 1));
        state.metadata = Arc::new((*state.metadata).clone());
        assert_eq!(tick(&state, true, true), (1, 1));
        Arc::make_mut(&mut state.metadata).cover_source = Some("cover.jpg".into());
        assert_eq!(tick(&state, false, true), (2, 2));
        assert_eq!(tick(&state, true, false), (3, 3));
        assert_eq!(tick(&state, true, true), (3, 4));
        assert_eq!(tick(&state, true, true), (3, 4));
    }

    #[test]
    fn playback_follows_clock_until_drift_deadline_or_paused_seek() {
        let mut published = PublishedState::default();
        let start = Instant::now();
        let mut tick = |status, millis, position_us| {
            let state = MediaState {
                status,
                position_us,
                ..Default::default()
            };
            let mut sent = None;
            published.sync_playback(
                &state,
                start + Duration::from_millis(millis),
                |_, position| {
                    sent = Some(position);
                    true
                },
            );
            sent
        };
        use MediaPlaybackStatus::{Paused, Playing, Stopped};
        assert_eq!(tick(Playing, 0, i64::MIN), Some(0));
        assert_eq!(tick(Playing, 1000, 1_749_999), None);
        assert_eq!(tick(Playing, 1000, 1_750_000), Some(1_750_000));
        assert_eq!(tick(Playing, 2999, 3_749_000), None);
        assert_eq!(tick(Playing, 3000, 3_750_000), Some(3_750_000));
        assert_eq!(tick(Paused, 3000, 3_750_000), Some(3_750_000));
        assert_eq!(tick(Paused, 6000, 3_750_000), None);
        assert_eq!(tick(Paused, 6000, 3_750_001), Some(3_750_001));
        assert_eq!(tick(Stopped, 6000, 3_750_001), Some(3_750_001));
        assert_eq!(tick(Stopped, 7000, 0), None);
    }
}
