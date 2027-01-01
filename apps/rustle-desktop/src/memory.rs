pub(crate) const IMAGE_CACHE_BYTES: usize = 20 * 1024 * 1024;
pub(crate) const IMAGE_CACHE_ENTRIES: usize = 128;
pub(crate) const RECENT_SONGS: i64 = 200;
pub(crate) const HIDDEN_IMAGE_BYTES: usize = 6 * 1024 * 1024;
pub(crate) const IDLE_GRACE: std::time::Duration = std::time::Duration::from_secs(15);
pub(crate) const IMAGE_RETRY: std::time::Duration = std::time::Duration::from_secs(30);
pub(crate) const IMAGE_JOBS: usize = 3;
pub(crate) const MAX_CACHED_BITMAPS: usize = 2048;
pub(crate) const LYRICS_HISTORY: usize = 256;
pub(crate) static BACKGROUND_JOBS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
pub(crate) static AUTOMIX_JOBS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

#[derive(Default, Debug)]
pub(crate) struct Lifecycle {
    hidden: bool,
    lyrics_active: bool,
    generation: u64,
}

impl Lifecycle {
    pub(crate) fn transition(&mut self, hidden: bool, lyrics_active: bool) -> Option<u64> {
        if (self.hidden, self.lyrics_active) == (hidden, lyrics_active) {
            return None;
        }
        self.hidden = hidden;
        self.lyrics_active = lyrics_active;
        self.generation = self.generation.wrapping_add(1);
        (!lyrics_active).then_some(self.generation)
    }

    pub(crate) fn idle(&self, generation: u64) -> bool {
        generation == self.generation && !self.lyrics_active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_idle_timers_do_not_reclaim_reopened_resources() {
        let mut state = Lifecycle::default();
        assert_eq!(state.transition(false, true), None);
        let closed = state.transition(false, false).unwrap();
        assert_eq!(state.transition(false, false), None);
        assert!(state.idle(closed));
        let hidden = state.transition(true, false).unwrap();
        assert!(!state.idle(closed));
        state.transition(false, true);
        assert!(!state.idle(hidden));
    }
}
