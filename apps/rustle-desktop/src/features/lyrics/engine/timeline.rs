use super::LyricLineData;
use std::ops::RangeInclusive;

#[derive(Default)]
pub(super) struct LineTimeline {
    events: Vec<u64>,
    window: Option<RangeInclusive<u64>>,
}

impl LineTimeline {
    pub(super) fn rebuild(&mut self, lines: &[LyricLineData]) {
        self.window = None;
        self.events.clear();
        self.events
            .extend(lines.iter().flat_map(|line| [line.start_ms, line.end_ms]));
        self.events.sort_unstable();
        self.events.dedup();
    }

    pub(super) fn advance(&mut self, time: u64, is_seek: bool) -> bool {
        if !is_seek
            && self
                .window
                .as_ref()
                .is_some_and(|window| window.contains(&time))
        {
            return false;
        }
        let next = self.events.partition_point(|&event| event <= time);
        let end = self.events.get(next).map_or(u64::MAX, |event| event - 1);
        self.window = Some(time..=end);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_only_frames_within_the_current_event_window() {
        let mut timeline = LineTimeline::default();
        let lines = [LyricLineData {
            start_ms: 20,
            end_ms: 30,
            ..Default::default()
        }];
        timeline.rebuild(&lines);
        assert!(timeline.advance(0, false));
        assert!(!timeline.advance(19, false));
        assert!(timeline.advance(20, false));
        assert!(!timeline.advance(21, false));
        assert!(timeline.advance(21, true));
        assert!(timeline.advance(30, false));
        assert!(!timeline.advance(u64::MAX, false));
        assert!(timeline.advance(25, false));
        timeline.rebuild(&lines);
        assert!(timeline.advance(25, false));
    }
}
