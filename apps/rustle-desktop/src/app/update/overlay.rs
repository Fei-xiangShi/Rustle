//! Unified overlay update handler — manages overlay_stack lifecycle.

use iced::Task;

use super::{App, Message};

impl App {
    pub fn handle_overlay(&mut self, message: &Message) -> Option<Task<Message>> {
        match message {
            Message::DismissTopModal => {
                self.dismiss_top_overlay();
                Some(Task::none())
            }

            _ => None,
        }
    }

    /// Dismiss the topmost overlay in the stack.
    fn dismiss_top_overlay(&mut self) {
        self.ui.overlay_stack.pop();
    }
}
