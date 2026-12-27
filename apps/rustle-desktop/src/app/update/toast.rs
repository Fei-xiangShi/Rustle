//! Toast message handlers

use iced::Task;

use crate::app::message::Message;
use crate::app::state::{App, UiState};
use crate::ui::widgets::Toast;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoticeAction {
    Downloads,
    SignIn,
}

impl UiState {
    fn show_toast(
        &mut self,
        toast: Toast,
        hide_after_secs: u64,
        action: Option<NoticeAction>,
    ) -> Task<Message> {
        if self.toast_action == action
            && self
                .toast
                .as_ref()
                .is_some_and(|old| old.message == toast.message && old.style == toast.style)
        {
            return Task::none();
        }
        self.toast_action = action;
        self.toast_generation = self.toast_generation.wrapping_add(1);
        let generation = self.toast_generation;
        self.toast = Some(toast);

        Task::perform(
            async move {
                tokio::time::sleep(std::time::Duration::from_secs(hide_after_secs)).await;
            },
            move |_| Message::HideToast(generation),
        )
    }

    fn hide_toast(&mut self, generation: u64) {
        if generation == self.toast_generation {
            self.toast = None;
            self.toast_action = None;
        }
    }

    fn expire_undo(&mut self, generation: u64) {
        if generation == self.undo_generation {
            self.undo_removal = None;
        }
    }
}

impl App {
    /// Handle toast-related messages
    pub fn handle_toast(&mut self, message: &Message) -> Option<Task<Message>> {
        match message {
            Message::Navigate(crate::ui::components::NavItem::Downloads)
                if self.ui.toast_action == Some(NoticeAction::Downloads) =>
            {
                self.ui.hide_toast(self.ui.toast_generation);
                None
            }
            Message::ToggleLoginPopup if self.ui.toast_action == Some(NoticeAction::SignIn) => {
                self.ui.hide_toast(self.ui.toast_generation);
                None
            }
            Message::SongRemoved(removed) => {
                self.ui.undo_generation = self.ui.undo_generation.wrapping_add(1);
                let generation = self.ui.undo_generation;
                let timer = Task::perform(
                    async { tokio::time::sleep(std::time::Duration::from_secs(6)).await },
                    move |_| Message::ExpireUndo(generation),
                );
                self.ui.undo_removal = Some(*removed);
                Some(Task::batch([
                    timer,
                    self.reload_local_playlist(removed.playlist_id),
                ]))
            }
            Message::ExpireUndo(generation) => {
                self.ui.expire_undo(*generation);
                Some(Task::none())
            }
            Message::UndoRemoval(generation) => {
                if *generation != self.ui.undo_generation {
                    return Some(Task::none());
                }
                let Some(removed) = self.ui.undo_removal.take() else {
                    return Some(Task::none());
                };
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
            Message::DownloadSummary(label, failed) => {
                let toast = if *failed {
                    Toast::warning(label)
                } else {
                    Toast::success(label)
                };
                Some(self.ui.show_toast(toast, 5, Some(NoticeAction::Downloads)))
            }
            Message::SignInNeeded => Some(self.ui.show_toast(
                Toast::info(self.core.locale.get(crate::i18n::Key::LoginRequired)),
                6,
                Some(NoticeAction::SignIn),
            )),
            Message::ShowInfoToast(msg) => {
                Some(self.ui.show_toast(Toast::info(msg.clone()), 3, None))
            }
            Message::ShowSuccessToast(msg) => {
                Some(self.ui.show_toast(Toast::success(msg.clone()), 3, None))
            }
            Message::ShowWarningToast(msg) => {
                Some(self.ui.show_toast(Toast::warning(msg.clone()), 4, None))
            }
            Message::ShowErrorToast(msg) => {
                Some(self.ui.show_toast(Toast::error(msg.clone()), 4, None))
            }
            Message::HideToast(generation) => {
                self.ui.hide_toast(*generation);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_notices_and_stale_timers_cannot_cancel_undo() {
        let mut ui = UiState::new();
        ui.undo_generation = 2;
        ui.undo_removal = Some(crate::database::RemovedMembership {
            playlist_id: 1,
            song_id: 2,
            position: 3,
            added_at: 4,
        });
        let _ = ui.show_toast(Toast::info("first"), 3, None);
        let first = ui.toast_generation;
        let _ = ui.show_toast(Toast::info("first"), 3, None);
        assert_eq!(ui.toast_generation, first);
        let _ = ui.show_toast(Toast::success("second"), 5, Some(NoticeAction::Downloads));
        ui.hide_toast(first);
        assert!(ui.toast.is_some());
        ui.hide_toast(ui.toast_generation);
        assert!(ui.toast.is_none());
        ui.expire_undo(1);
        assert!(ui.undo_removal.is_some());
        ui.expire_undo(2);
        assert!(ui.undo_removal.is_none());
    }
}
