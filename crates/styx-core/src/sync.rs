//! Audio-master A/V sync clock. Audio position is the reference; video frames
//! are presented, delayed, or dropped relative to it.

use std::time::Duration;

/// Tolerance inside which a frame is presented immediately.
const PRESENT_WINDOW: Duration = Duration::from_millis(10);
/// A frame this far behind audio is dropped rather than shown late.
const DROP_THRESHOLD: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncAction {
    Present,
    Wait(Duration),
    Drop,
}

#[derive(Debug, Default)]
pub struct SyncClock {
    audio_pos: Duration,
    paused_at: Option<Duration>,
}

impl SyncClock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reported playback position. Frozen while paused.
    pub fn position(&self) -> Duration {
        self.paused_at.unwrap_or(self.audio_pos)
    }

    pub fn set_audio_position(&mut self, pos: Duration) {
        if self.paused_at.is_none() {
            self.audio_pos = pos;
        }
    }

    /// Move the position directly (seek). Works while paused too.
    pub fn jump(&mut self, pos: Duration) {
        self.audio_pos = pos;
        if self.paused_at.is_some() {
            self.paused_at = Some(pos);
        }
    }

    /// Advance by wall time when there is no audio master. Ignored while paused.
    pub fn advance(&mut self, dt: Duration) {
        if self.paused_at.is_none() {
            self.audio_pos += dt;
        }
    }

    pub fn pause(&mut self) {
        if self.paused_at.is_none() {
            self.paused_at = Some(self.audio_pos);
        }
    }

    pub fn resume(&mut self) {
        if let Some(p) = self.paused_at.take() {
            self.audio_pos = p;
        }
    }

    pub fn decide(&self, video_pts: Duration) -> SyncAction {
        let now = self.position();
        if video_pts > now + PRESENT_WINDOW {
            SyncAction::Wait(video_pts - now)
        } else if now > video_pts + DROP_THRESHOLD {
            SyncAction::Drop
        } else {
            SyncAction::Present
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn frame_ahead_of_audio_waits_for_difference() {
        let mut c = SyncClock::new();
        c.set_audio_position(ms(1000));
        assert_eq!(c.decide(ms(1040)), SyncAction::Wait(ms(40)));
    }

    #[test]
    fn frame_at_audio_position_is_presented() {
        let mut c = SyncClock::new();
        c.set_audio_position(ms(1000));
        assert_eq!(c.decide(ms(1000)), SyncAction::Present);
    }

    #[test]
    fn frame_far_behind_audio_is_dropped() {
        let mut c = SyncClock::new();
        c.set_audio_position(ms(1000));
        assert_eq!(c.decide(ms(800)), SyncAction::Drop);
    }

    #[test]
    fn jump_moves_position_even_while_paused() {
        let mut c = SyncClock::new();
        c.set_audio_position(ms(5000));
        c.pause();
        c.jump(ms(1000));
        assert_eq!(c.position(), ms(1000));
        c.resume();
        assert_eq!(c.position(), ms(1000));
    }

    #[test]
    fn advance_moves_clock_only_when_playing() {
        let mut c = SyncClock::new();
        c.advance(ms(30));
        assert_eq!(c.position(), ms(30));
        c.pause();
        c.advance(ms(500));
        assert_eq!(c.position(), ms(30));
    }

    #[test]
    fn pause_freezes_position_and_resume_does_not_jump() {
        let mut c = SyncClock::new();
        c.set_audio_position(ms(5000));
        c.pause();
        c.set_audio_position(ms(9000)); // audio keeps reporting while paused: ignored
        assert_eq!(c.position(), ms(5000));
        c.resume();
        assert_eq!(c.position(), ms(5000));
        c.set_audio_position(ms(5100));
        assert_eq!(c.position(), ms(5100));
    }
}
