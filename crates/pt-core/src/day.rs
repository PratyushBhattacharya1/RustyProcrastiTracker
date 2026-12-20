//! What a node collects on one day.

use crate::Date;

/// One node's activity on one day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Day {
    pub date: Date,
    /// Minutes after the start of the day (midnight, or the configured day start) of the
    /// first sample on this node that day.
    pub first_minute: u16,
    /// Seconds tracked: samples taken while not idle, plus confirmed away time.
    pub active_seconds: u32,
    /// The part of `active_seconds` sampled after input had been quiet for a little
    /// while (the semi-idle setting).
    pub semi_idle_seconds: u32,
    pub keys: u32,
    pub left_clicks: u32,
    pub right_clicks: u32,
    pub scroll_wheel: u32,
}

impl Day {
    /// A record for `date` with nothing in it yet.
    pub fn new(date: Date) -> Day {
        Day {
            date,
            first_minute: 0,
            active_seconds: 0,
            semi_idle_seconds: 0,
            keys: 0,
            left_clicks: 0,
            right_clicks: 0,
            scroll_wheel: 0,
        }
    }

    /// Adds another record's time and counts to this one, keeping this one's date and
    /// first minute, like the C++ `daydata::accumulate(o, false)`. Counts wrap around
    /// on overflow, as they do in the C++ app.
    pub fn add(&mut self, other: &Day) {
        self.active_seconds = self.active_seconds.wrapping_add(other.active_seconds);
        self.semi_idle_seconds = self.semi_idle_seconds.wrapping_add(other.semi_idle_seconds);
        self.keys = self.keys.wrapping_add(other.keys);
        self.left_clicks = self.left_clicks.wrapping_add(other.left_clicks);
        self.right_clicks = self.right_clicks.wrapping_add(other.right_clicks);
        self.scroll_wheel = self.scroll_wheel.wrapping_add(other.scroll_wheel);
    }
}
