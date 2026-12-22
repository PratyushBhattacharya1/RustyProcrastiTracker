//! Resolves provisional samples when activity resumes or passes the idle threshold.

/// The last input and sampled continuous activity. Timeout epochs are retained only
/// when the caller needs to resolve provisional samples.
#[derive(Default)]
pub struct IdleClock {
    input_ms: u64,
    continuous_ms: u64,
    continuous_until: u64,
    retain_expired: bool,
    expired: Vec<u64>,
}

impl IdleClock {
    pub fn start(&mut self, now_ms: u64, retain_expired: bool) {
        *self = Self {
            input_ms: now_ms,
            retain_expired,
            ..Self::default()
        };
    }

    pub fn last_input_ms(&self) -> u64 {
        self.input_ms
    }

    pub fn activity_ms(&self) -> u64 {
        self.input_ms.max(self.continuous_ms)
    }

    pub fn set_retain_expired(&mut self, enabled: bool) {
        self.retain_expired = enabled;
        if !enabled {
            self.expired.clear();
        }
    }

    pub fn take_expired(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.expired)
    }

    /// Reports a real pause on input. A continuous sample can cover one sampling period.
    pub fn input(&mut self, now_ms: u64, idle_seconds: u32) -> Option<u32> {
        if now_ms <= self.input_ms {
            return None;
        }
        let pause = self.end_pause(now_ms, idle_seconds);
        self.input_ms = now_ms;
        pause
    }

    /// Refreshes or clears the sampled exception. A new active sample resolves
    /// any previous non-exempt pause without posting a separate away prompt.
    pub fn continuous(
        &mut self,
        now_ms: u64,
        sample_seconds: u32,
        idle_seconds: u32,
        active: bool,
    ) {
        if active {
            self.end_pause(now_ms, idle_seconds);
            self.continuous_ms = self.continuous_ms.max(now_ms);
            self.continuous_until = now_ms.saturating_add(u64::from(sample_seconds) * 1000);
        } else {
            self.credit_continuous(now_ms);
            self.continuous_until = 0;
        }
    }

    fn credit_continuous(&mut self, now_ms: u64) {
        self.continuous_ms = self.continuous_ms.max(self.continuous_until.min(now_ms));
    }

    fn end_pause(&mut self, now_ms: u64, idle_seconds: u32) -> Option<u32> {
        self.credit_continuous(now_ms);
        let before = self.activity_ms();
        if now_ms <= self.continuous_until || !timed_out(before, now_ms, idle_seconds) {
            return None;
        }
        if self.retain_expired {
            self.expired.push(before);
        }
        Some((now_ms.saturating_sub(before) / 1000).min(u64::from(u32::MAX)) as u32)
    }
}

/// Samples waiting for confirmation, plus expired epochs for in-flight observations.
pub struct IdleTail<T> {
    activity_ms: u64,
    pending: Vec<T>,
    expired: Vec<u64>,
}

impl<T> Default for IdleTail<T> {
    fn default() -> Self {
        Self {
            activity_ms: 0,
            pending: Vec::new(),
            expired: Vec::new(),
        }
    }
}

impl<T> IdleTail<T> {
    pub fn advance(
        &mut self,
        now_ms: u64,
        activity_ms: u64,
        idle_seconds: u32,
        expired: Vec<u64>,
    ) -> Vec<T> {
        self.expired.extend(expired);
        let mut confirmed = Vec::new();
        if activity_ms > self.activity_ms {
            let before = std::mem::replace(&mut self.activity_ms, activity_ms);
            if self.expired.contains(&before) {
                self.pending.clear();
            } else {
                confirmed = self.take();
            }
        }
        if timed_out(self.activity_ms, now_ms, idle_seconds) {
            self.pending.clear();
            if !self.expired.contains(&self.activity_ms) {
                self.expired.push(self.activity_ms);
            }
        }
        confirmed
    }

    /// Resolves a captured sample using the elapsed-time state of its own epoch.
    pub fn hold(&mut self, sample: T, activity_ms: u64) -> Option<T> {
        if self.expired.contains(&activity_ms) {
            return None;
        }
        if activity_ms < self.activity_ms {
            return Some(sample);
        }
        self.pending.push(sample);
        None
    }

    /// Call after consuming the in-flight observation, before requesting the next.
    pub fn prune_old_epochs(&mut self) {
        self.expired.retain(|epoch| *epoch >= self.activity_ms);
    }

    /// Keeps remaining pending samples when discarding idle time is turned off.
    pub fn take(&mut self) -> Vec<T> {
        std::mem::take(&mut self.pending)
    }
}

fn timed_out(start_ms: u64, end_ms: u64, idle_seconds: u32) -> bool {
    end_ms.saturating_sub(start_ms) / 1000 > u64::from(idle_seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_after_a_short_pause_keeps_the_samples_even_if_more_input_follows() {
        let mut tail = IdleTail::default();
        let mut clock = IdleClock::default();
        clock.start(100, true);
        tail.advance(1_100, 100, 5, clock.take_expired());
        assert_eq!(tail.hold("one", 100), None);
        assert_eq!(clock.input(5_200, 5), None);
        assert_eq!(clock.input(10_000, 5), None);
        assert_eq!(
            tail.advance(10_500, clock.activity_ms(), 5, clock.take_expired()),
            ["one"]
        );
        assert_eq!(
            tail.hold("delayed after a short gap", 100),
            Some("delayed after a short gap")
        );

        assert_eq!(tail.hold("two", 10_000), None);
        assert_eq!(clock.input(16_000, 5), Some(6));
        assert!(
            tail.advance(16_100, clock.activity_ms(), 5, clock.take_expired())
                .is_empty()
        );
        assert_eq!(tail.hold("delayed after idle", 10_000), None);
        assert!(tail.take().is_empty());
    }

    #[test]
    fn continuous_activity_covers_a_long_sample_period() {
        let mut clock = IdleClock::default();
        clock.start(1_000, true);
        clock.continuous(2_000, 60, 5, true);
        assert_eq!(clock.input(30_000, 5), None);
        clock.continuous(61_000, 60, 5, false);
        assert_eq!(clock.input(68_000, 5), Some(7));
        assert_eq!(clock.take_expired(), [61_000]);
    }
}
