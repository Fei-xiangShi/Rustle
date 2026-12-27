//! Linux MPRIS D-Bus integration using LocalPlayerInterface trait

use crate::{APP_DISPLAY_NAME, APP_ID};
use mpris_server::{
    LocalPlayerInterface, LocalRootInterface, LocalServer, LoopStatus, Metadata, PlaybackRate,
    PlaybackStatus, Property, Time, TrackId, Volume,
    zbus::{Result, fdo},
};
use rustle_domain::playback::PlayMode;
use tokio::sync::{mpsc, watch};

use super::{MediaCommand, MediaMetadata, MediaPlaybackStatus, MediaState};

/// Convert MediaMetadata to mpris-server Metadata
fn to_mpris_metadata(meta: &MediaMetadata) -> Metadata {
    let mut builder = Metadata::builder();

    if let Some(track_id) = meta.track_id {
        builder = builder.trackid(
            TrackId::try_from(track_id.mpris_path().as_str()).unwrap_or(TrackId::NO_TRACK),
        );
    }

    if let Some(ref title) = meta.title {
        builder = builder.title(title);
    }

    if !meta.artists.is_empty() {
        builder = builder.artist(meta.artists.clone());
    }

    if let Some(ref album) = meta.album {
        builder = builder.album(album);
    }

    if !meta.album_artists.is_empty() {
        builder = builder.album_artist(meta.album_artists.clone());
    }

    if let Some(length) = meta.length_us {
        builder = builder.length(Time::from_micros(length));
    }

    if let Some(art_url) = meta.art_url() {
        builder = builder.art_url(art_url.as_ref());
    }

    builder.build()
}

impl From<MediaPlaybackStatus> for PlaybackStatus {
    fn from(status: MediaPlaybackStatus) -> Self {
        match status {
            MediaPlaybackStatus::Playing => PlaybackStatus::Playing,
            MediaPlaybackStatus::Paused => PlaybackStatus::Paused,
            MediaPlaybackStatus::Stopped => PlaybackStatus::Stopped,
        }
    }
}

fn loop_status(mode: PlayMode) -> LoopStatus {
    match mode {
        PlayMode::LoopOne => LoopStatus::Track,
        PlayMode::LoopAll => LoopStatus::Playlist,
        _ => LoopStatus::None,
    }
}

fn changed_properties(previous: Option<&MediaState>, state: &MediaState) -> Vec<Property> {
    let mut changes = Vec::new();
    if previous.is_none_or(|old| old.status != state.status) {
        changes.push(Property::PlaybackStatus(state.status.into()));
    }
    if previous.is_none_or(|old| old.metadata != state.metadata) {
        changes.push(Property::Metadata(to_mpris_metadata(&state.metadata)));
    }
    if previous.is_none_or(|old| loop_status(old.play_mode) != loop_status(state.play_mode)) {
        changes.push(Property::LoopStatus(loop_status(state.play_mode)));
    }
    if previous.is_none_or(|old| {
        (old.play_mode == PlayMode::Shuffle) != (state.play_mode == PlayMode::Shuffle)
    }) {
        changes.push(Property::Shuffle(state.play_mode == PlayMode::Shuffle));
    }
    if previous.is_none_or(|old| old.volume != state.volume) {
        changes.push(Property::Volume(state.volume));
    }
    if previous.is_none_or(|old| old.can_go_next != state.can_go_next) {
        changes.push(Property::CanGoNext(state.can_go_next));
    }
    if previous.is_none_or(|old| old.can_go_previous != state.can_go_previous) {
        changes.push(Property::CanGoPrevious(state.can_go_previous));
    }
    if previous.is_none_or(|old| old.can_play != state.can_play) {
        changes.push(Property::CanPlay(state.can_play));
    }
    if previous.is_none_or(|old| old.can_pause != state.can_pause) {
        changes.push(Property::CanPause(state.can_pause));
    }
    if previous.is_none_or(|old| old.can_seek != state.can_seek) {
        changes.push(Property::CanSeek(state.can_seek));
    }
    changes
}

struct MprisPlayer {
    state: watch::Receiver<MediaState>,
    cmd_tx: mpsc::UnboundedSender<MediaCommand>,
}

impl LocalRootInterface for MprisPlayer {
    async fn raise(&self) -> fdo::Result<()> {
        let _ = self.cmd_tx.send(MediaCommand::Raise);
        Ok(())
    }

    async fn quit(&self) -> fdo::Result<()> {
        let _ = self.cmd_tx.send(MediaCommand::Quit);
        Ok(())
    }

    async fn can_quit(&self) -> fdo::Result<bool> {
        Ok(true)
    }

    async fn fullscreen(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn set_fullscreen(&self, _fullscreen: bool) -> Result<()> {
        Ok(())
    }

    async fn can_set_fullscreen(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn can_raise(&self) -> fdo::Result<bool> {
        Ok(true)
    }

    async fn has_track_list(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn identity(&self) -> fdo::Result<String> {
        Ok(APP_DISPLAY_NAME.to_string())
    }

    async fn desktop_entry(&self) -> fdo::Result<String> {
        Ok(APP_ID.to_string())
    }

    async fn supported_uri_schemes(&self) -> fdo::Result<Vec<String>> {
        Ok(vec!["file".to_string(), "rustle".to_string()])
    }

    async fn supported_mime_types(&self) -> fdo::Result<Vec<String>> {
        Ok(vec![
            "audio/mpeg".to_string(),
            "audio/ogg".to_string(),
            "audio/flac".to_string(),
        ])
    }
}

impl LocalPlayerInterface for MprisPlayer {
    async fn next(&self) -> fdo::Result<()> {
        let _ = self.cmd_tx.send(MediaCommand::Next);
        Ok(())
    }

    async fn previous(&self) -> fdo::Result<()> {
        let _ = self.cmd_tx.send(MediaCommand::Previous);
        Ok(())
    }

    async fn pause(&self) -> fdo::Result<()> {
        let _ = self.cmd_tx.send(MediaCommand::Pause);
        Ok(())
    }

    async fn play(&self) -> fdo::Result<()> {
        let _ = self.cmd_tx.send(MediaCommand::Play);
        Ok(())
    }

    async fn play_pause(&self) -> fdo::Result<()> {
        let _ = self.cmd_tx.send(MediaCommand::PlayPause);
        Ok(())
    }

    async fn stop(&self) -> fdo::Result<()> {
        let _ = self.cmd_tx.send(MediaCommand::Stop);
        Ok(())
    }

    async fn seek(&self, offset: Time) -> fdo::Result<()> {
        let _ = self.cmd_tx.send(MediaCommand::Seek(offset.as_micros()));
        Ok(())
    }

    async fn set_position(&self, track_id: TrackId, position: Time) -> fdo::Result<()> {
        let _ = self.cmd_tx.send(MediaCommand::SetPosition(
            track_id.to_string(),
            position.as_micros(),
        ));
        Ok(())
    }

    async fn open_uri(&self, uri: String) -> fdo::Result<()> {
        let _ = self.cmd_tx.send(MediaCommand::OpenUri(uri));
        Ok(())
    }

    async fn playback_status(&self) -> fdo::Result<PlaybackStatus> {
        Ok(self.state.borrow().status.into())
    }

    async fn loop_status(&self) -> fdo::Result<LoopStatus> {
        Ok(loop_status(self.state.borrow().play_mode))
    }

    async fn set_loop_status(&self, status: LoopStatus) -> Result<()> {
        if status != loop_status(self.state.borrow().play_mode) {
            let mode = match status {
                LoopStatus::None => PlayMode::Sequential,
                LoopStatus::Track => PlayMode::LoopOne,
                LoopStatus::Playlist => PlayMode::LoopAll,
            };
            let _ = self.cmd_tx.send(MediaCommand::SetPlayMode(mode));
        }
        Ok(())
    }

    async fn rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(PlaybackRate::default())
    }

    async fn set_rate(&self, _rate: PlaybackRate) -> Result<()> {
        Ok(())
    }

    async fn shuffle(&self) -> fdo::Result<bool> {
        Ok(self.state.borrow().play_mode == PlayMode::Shuffle)
    }

    async fn set_shuffle(&self, shuffle: bool) -> Result<()> {
        if shuffle != (self.state.borrow().play_mode == PlayMode::Shuffle) {
            let mode = if shuffle {
                PlayMode::Shuffle
            } else {
                PlayMode::Sequential
            };
            let _ = self.cmd_tx.send(MediaCommand::SetPlayMode(mode));
        }
        Ok(())
    }

    async fn metadata(&self) -> fdo::Result<Metadata> {
        Ok(to_mpris_metadata(&self.state.borrow().metadata))
    }

    async fn volume(&self) -> fdo::Result<Volume> {
        Ok(self.state.borrow().volume)
    }

    async fn set_volume(&self, volume: Volume) -> Result<()> {
        let _ = self.cmd_tx.send(MediaCommand::SetVolume(volume));
        Ok(())
    }

    async fn position(&self) -> fdo::Result<Time> {
        Ok(Time::from_micros(self.state.borrow().position_us))
    }

    async fn minimum_rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(PlaybackRate::default())
    }

    async fn maximum_rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(PlaybackRate::default())
    }

    async fn can_go_next(&self) -> fdo::Result<bool> {
        Ok(self.state.borrow().can_go_next)
    }

    async fn can_go_previous(&self) -> fdo::Result<bool> {
        Ok(self.state.borrow().can_go_previous)
    }

    async fn can_play(&self) -> fdo::Result<bool> {
        Ok(self.state.borrow().can_play)
    }

    async fn can_pause(&self) -> fdo::Result<bool> {
        Ok(self.state.borrow().can_pause)
    }

    async fn can_seek(&self) -> fdo::Result<bool> {
        Ok(self.state.borrow().can_seek)
    }

    async fn can_control(&self) -> fdo::Result<bool> {
        Ok(true)
    }
}

/// Handle to control media controls from the application (Linux implementation)
#[derive(Debug, Clone)]
pub struct LinuxMediaHandle {
    state_tx: watch::Sender<MediaState>,
    seek_tx: mpsc::UnboundedSender<i64>,
}

impl LinuxMediaHandle {
    pub fn update(&self, state: MediaState) {
        self.state_tx.send_replace(state);
    }

    pub fn seeked(&self, position_us: i64) {
        let _ = self.seek_tx.send(position_us);
    }
}

/// Start MPRIS service
pub fn start(
    spawn_worker: crate::runtime::WorkerSpawner,
) -> (LinuxMediaHandle, mpsc::UnboundedReceiver<MediaCommand>) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (state_tx, mut state_rx) = watch::channel(MediaState {
        volume: 1.0,
        ..Default::default()
    });
    let (seek_tx, mut seek_rx) = mpsc::unbounded_channel();
    let player = MprisPlayer {
        state: state_rx.clone(),
        cmd_tx: cmd_tx.clone(),
    };

    // Spawn MPRIS on a dedicated panic-contained thread with its own runtime.
    let spawn_result = spawn_worker(
        "linux-mpris",
        "mpris_service",
        Box::new(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    tracing::error!(%error, "Failed to create the MPRIS runtime");
                    return;
                }
            };

            let local = tokio::task::LocalSet::new();
            local.block_on(&rt, async move {
                // Start the MPRIS server
                let server = match LocalServer::new(APP_ID, player).await {
                    Ok(server) => server,
                    Err(error) => {
                        tracing::error!(%error, "Failed to create the MPRIS server");
                        return;
                    }
                };

                // Run server and handle state updates concurrently
                tokio::select! {
                    _ = server.run() => {}
                    _ = async {
                        let mut published = None;
                        while state_rx.changed().await.is_ok() {
                            let state = state_rx.borrow_and_update().clone();
                            let changes = changed_properties(published.as_ref(), &state);
                            if !changes.is_empty() && let Err(error) = server.properties_changed(changes).await {
                                tracing::warn!(%error, "MPRIS update failed");
                                continue;
                            }
                            published = Some(state);
                        }
                    } => {}
                    _ = async {
                        while let Some(position) = seek_rx.recv().await {
                            if let Err(error) = server.emit(mpris_server::Signal::Seeked { position: Time::from_micros(position) }).await {
                                tracing::warn!(%error, "MPRIS seek notification failed");
                            }
                        }
                    } => {}
                }
            });
        }),
    );
    if let Err(error) = spawn_result {
        tracing::error!(
            error_kind = ?error.kind(),
            "Failed to spawn the MPRIS worker"
        );
    }

    (LinuxMediaHandle { state_tx, seek_tx }, cmd_rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_negative_song_ids_have_distinct_valid_object_paths() {
        let first = super::super::MediaTrackId {
            song: -42,
            entry: 1,
        };
        let next = super::super::MediaTrackId { entry: 2, ..first };
        assert_ne!(first.mpris_path(), next.mpris_path());
        assert!(TrackId::try_from(first.mpris_path().as_str()).is_ok());
        assert!(TrackId::try_from(next.mpris_path().as_str()).is_ok());
    }

    #[test]
    fn position_only_updates_do_not_republish_properties() {
        let previous = MediaState::default();
        let mut current = MediaState {
            position_us: 2_000_000,
            ..previous.clone()
        };
        assert!(changed_properties(Some(&previous), &current).is_empty());
        current.volume = 0.75;
        assert_eq!(
            changed_properties(Some(&previous), &current),
            [Property::Volume(0.75)]
        );
        current.play_mode = PlayMode::LoopOne;
        assert!(
            changed_properties(Some(&previous), &current)
                .contains(&Property::LoopStatus(LoopStatus::Track))
        );
    }
}
