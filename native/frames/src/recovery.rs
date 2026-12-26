use backon::{BackoffBuilder, ExponentialBackoff, ExponentialBuilder};
use std::time::{Duration, Instant};

pub(super) const FRAME_STALL_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RECOVERY_DELAY: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Delivery {
    Paused,
    Expected,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum StallAction {
    Wait,
    Restart,
}

pub(super) struct Recovery {
    last_decoded: Option<Instant>,
    delays: ExponentialBackoff,
    allowed_at: Instant,
}

impl Recovery {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            last_decoded: None,
            delays: ExponentialBuilder::default()
                .with_min_delay(FRAME_STALL_TIMEOUT)
                .with_max_delay(MAX_RECOVERY_DELAY)
                .without_max_times()
                .build(),
            allowed_at: now,
        }
    }

    pub(super) fn last_decoded(&self) -> Option<Instant> {
        self.last_decoded
    }

    pub(super) fn decoded(&mut self, now: Instant) {
        if self
            .last_decoded
            .is_none_or(|previous| now.duration_since(previous) >= FRAME_STALL_TIMEOUT)
        {
            *self = Self::new(now);
        }
        self.last_decoded = Some(now);
    }

    pub(super) fn stalled(&self, now: Instant, delivery: Delivery) -> StallAction {
        match delivery {
            Delivery::Paused => StallAction::Wait,
            Delivery::Expected if now < self.allowed_at => StallAction::Wait,
            Delivery::Expected => StallAction::Restart,
        }
    }

    pub(super) fn restarted(&mut self, now: Instant) {
        self.allowed_at = now + self.delays.next().unwrap_or(MAX_RECOVERY_DELAY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_stalls_back_off_until_video_resumes() {
        let mut now = Instant::now();
        let mut recovery = Recovery::new(now);
        recovery.decoded(now);
        now += FRAME_STALL_TIMEOUT;
        for seconds in [10, 20, 40, 60, 60] {
            assert_eq!(
                recovery.stalled(now, Delivery::Expected),
                StallAction::Restart
            );
            recovery.restarted(now);
            let before_deadline = now + Duration::from_millis(seconds * 1000 - 1);
            now += Duration::from_secs(seconds);
            assert_eq!(
                recovery.stalled(before_deadline, Delivery::Expected),
                StallAction::Wait
            );
        }
        recovery.restarted(now);
        recovery.decoded(now);
        now += FRAME_STALL_TIMEOUT;
        assert_eq!(
            recovery.stalled(now, Delivery::Expected),
            StallAction::Restart
        );
        recovery.restarted(now);
        assert_eq!(
            recovery.stalled(now + FRAME_STALL_TIMEOUT, Delivery::Expected),
            StallAction::Restart
        );
    }

    #[test]
    fn paused_tracks_wait_for_delivery_to_resume() {
        let now = Instant::now();
        let recovery = Recovery::new(now);
        assert_eq!(recovery.stalled(now, Delivery::Paused), StallAction::Wait);
        assert_eq!(
            recovery.stalled(now, Delivery::Expected),
            StallAction::Restart
        );
    }
}
