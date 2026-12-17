//! Toast message handlers

use iced::Task;

use crate::app::message::Message;
use crate::app::state::App;
use crate::ui::widgets::Toast;

impl App {
    fn show_toast(&mut self, toast: Toast, hide_after_secs: u64) -> Task<Message> {
        if self.ui.toast_visible
            && self
                .ui
                .toast
                .as_ref()
                .is_some_and(|old| old.message == toast.message && old.style == toast.style)
        {
            return Task::none();
        }
        self.ui.undo_removal = None;
        self.ui.toast_generation = self.ui.toast_generation.wrapping_add(1);
        let generation = self.ui.toast_generation;
        self.ui.toast = Some(toast);
        self.ui.toast_visible = true;

        Task::perform(
            async move {
                tokio::time::sleep(std::time::Duration::from_secs(hide_after_secs)).await;
            },
            move |_| Message::HideToast(generation),
        )
    }

    /// Handle toast-related messages
    pub fn handle_toast(&mut self, message: &Message) -> Option<Task<Message>> {
        match message {
            Message::SongRemoved(removed) => {
                self.ui.toast_visible = false;
                let timer = self.show_toast(
                    Toast::success(self.core.locale.get(crate::i18n::Key::RemovedFromPlaylist)),
                    6,
                );
                self.ui.undo_removal = Some(*removed);
                Some(Task::batch([
                    timer,
                    self.reload_local_playlist(removed.playlist_id),
                ]))
            }
            Message::UndoRemoval(generation) => {
                if *generation != self.ui.toast_generation {
                    return Some(Task::none());
                }
                let Some(removed) = self.ui.undo_removal.take() else {
                    return Some(Task::none());
                };
                self.ui.toast_visible = false;
                let Some(db) = self.core.db.clone() else {
                    return Some(Self::toast_error(
                        self.core.locale.get(crate::i18n::Key::StorageError),
                    ));
                };
                Some(Task::perform(
                    async move { db.restore_membership(removed).await },
                    move |result| match result {
                        Ok(_) => Message::MembershipChanged(removed.playlist_id, true),
                        Err(error) => Message::WriteFailed(error.into()),
                    },
                ))
            }
            Message::ShowInfoToast(msg) => Some(self.show_toast(Toast::info(msg.clone()), 3)),
            Message::ShowSuccessToast(msg) => Some(self.show_toast(Toast::success(msg.clone()), 3)),
            Message::ShowWarningToast(msg) => Some(self.show_toast(Toast::warning(msg.clone()), 4)),
            Message::ShowErrorToast(msg) => Some(self.show_toast(Toast::error(msg.clone()), 4)),
            Message::HideToast(generation) => {
                if *generation != self.ui.toast_generation {
                    return Some(Task::none());
                }
                self.ui.toast_visible = false;
                self.ui.undo_removal = None;
                Some(Task::none())
            }
            _ => None,
        }
    }

    /// Create a task that shows an error toast
    pub fn toast_error(msg: impl Into<String>) -> Task<Message> {
        Task::done(Message::ShowErrorToast(msg.into()))
    }

    /// Create a task that shows a warning toast
    pub fn toast_warning(msg: impl Into<String>) -> Task<Message> {
        Task::done(Message::ShowWarningToast(msg.into()))
    }

    /// Create a task that shows a success toast
    pub fn toast_success(msg: impl Into<String>) -> Task<Message> {
        Task::done(Message::ShowSuccessToast(msg.into()))
    }

    /// Create a task that shows an info toast
    pub fn toast_info(msg: impl Into<String>) -> Task<Message> {
        Task::done(Message::ShowInfoToast(msg.into()))
    }
}
