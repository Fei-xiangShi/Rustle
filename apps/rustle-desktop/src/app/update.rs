//! Message update handlers - thin dispatcher delegating to submodules

pub(super) mod audio_index;
pub mod audio_preload_manager;
mod context_menu;
mod database;
mod discord;
mod discover;
mod images;
mod import;
mod keyboard;
mod lyrics;
pub mod lyrics_preload_manager;
pub mod lyrics_render_manager;
mod mpris;
mod navigation;
mod ncm;
mod open_files;
mod overlay;
pub mod page_loader;
mod playback;
mod player_controller;
mod playlist;
mod podcast;
mod preload;
pub mod preload_coordinator;
mod protocol;
mod queue;
pub mod queue_navigator;
pub(super) mod release;
mod router;
mod scroll;
mod search;
mod settings;
pub mod song_resolver;
pub(super) mod toast;
mod tray;
mod window;

use iced::Task;

use super::{App, Message};

impl App {
    /// Handle messages by delegating to appropriate submodule handlers
    pub fn update(&mut self, message: Message) -> Task<Message> {
        if self.playback.persistence.exiting {
            return if matches!(message, Message::ExitReady) {
                iced::exit()
            } else {
                Task::none()
            };
        }
        if let Message::SessionResult(generation, result) = message {
            return if generation == self.core.session_generation {
                self.update(*result)
            } else {
                Task::none()
            };
        }
        if let Message::ReclaimIdleResources(generation) = message {
            if self.core.memory.idle(generation) {
                self.ui
                    .image_state
                    .set_reduced_budget(self.core.is_window_hidden());
                self.ui.lyrics.textured_bg_shader.release_cover();
                self.ui.lyrics.cached_shaped_lines = None;
                self.playback.lyrics_render_manager.invalidate_shaping();
                if let Some(engine) = &self.ui.lyrics.engine {
                    engine.borrow_mut().set_cached_shaped_lines(Vec::new());
                }
                crate::features::lyrics::engine::sdf_cache::release_glyphs();
            }
            return Task::none();
        }
        if let Message::LocalQualitiesReady(results) = message {
            for result in results {
                result.publish();
            }
            return Task::none();
        }
        self.invalidate_open_files_for_message(&message);
        if let Message::DownloadsLoaded(history) = message {
            self.core.download_manager.merge_history(history);
            return Task::none();
        }

        macro_rules! handle {
            ($handler:ident) => {
                if let Some(task) = self.$handler(&message) {
                    return self.with_image_tasks(&message, task);
                }
            };
        }

        // Try each handler in order until one handles the message
        handle!(handle_audio_index);
        handle!(handle_toast);
        handle!(handle_navigation);
        handle!(handle_context_menu);
        handle!(handle_overlay);
        handle!(handle_database);
        handle!(handle_import);
        handle!(handle_download);
        handle!(handle_playback);
        handle!(handle_scroll);
        handle!(handle_playlist);
        handle!(handle_queue);
        handle!(handle_updates);
        handle!(handle_settings);
        handle!(handle_window);
        handle!(handle_tray);
        handle!(handle_mpris);
        handle!(handle_discord);
        handle!(handle_keyboard);
        handle!(handle_lyrics);
        handle!(handle_image);
        handle!(handle_ncm);
        handle!(handle_discover);
        handle!(handle_search);
        handle!(handle_podcast);
        handle!(handle_preload);
        handle!(handle_protocol);
        handle!(handle_open_files);

        // Default: no task
        Task::none()
    }

    fn with_image_tasks(&mut self, message: &Message, task: Task<Message>) -> Task<Message> {
        let source_task = self.refresh_audio_index_after_message(message);
        let image_tasks = self.collect_image_tasks_after_message(message);
        self.ui
            .playlist_page
            .sync_gradient_animation(self.core.settings.display.power_saving_mode);
        let hidden = self.core.is_window_hidden();
        let active =
            !hidden && self.ui.lyrics.is_open && !self.core.settings.display.power_saving_mode;
        if let Some(generation) = self.core.memory.transition(hidden, active) {
            let cleanup = Task::perform(
                async { tokio::time::sleep(crate::memory::IDLE_GRACE).await },
                move |_| Message::ReclaimIdleResources(generation),
            );
            return Task::batch([task, image_tasks, source_task, cleanup]);
        }
        Task::batch([task, image_tasks, source_task])
    }
}
