//! The time graph: one bar per day, week, month or year that has time in it, split up by
//! tag, like the "Time View" tab of the C++ statistics window.

use std::collections::BTreeMap;

use crate::Date;

use super::TagSeconds;

/// How long each bar of the graph is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Period {
    #[default]
    Day,
    /// Monday to Sunday.
    Week,
    Month,
    Year,
}

impl Period {
    pub const ALL: [Period; 4] = [Period::Day, Period::Week, Period::Month, Period::Year];

    /// What the period list calls it.
    pub fn name(self) -> &'static str {
        match self {
            Period::Day => "Per Day",
            Period::Week => "Per Week",
            Period::Month => "Per Month",
            Period::Year => "Per Year",
        }
    }

    /// The most a bar can hold: a day can't have more than 24 hours, so anything beyond
    /// is a collection error that would otherwise flatten every correct bar.
    pub fn max_seconds(self) -> u64 {
        let days = match self {
            Period::Day => 1,
            Period::Week => 7,
            Period::Month => 31,
            Period::Year => 366,
        };
        days * 24 * 60 * 60
    }

    /// The first day of the period `date` is in.
    pub fn start(self, date: Date) -> Date {
        let (y, m, _) = date.ymd();
        let start = match self {
            Period::Day => Some(date),
            Period::Week => date.add_days(-(date.weekday() as i32)),
            Period::Month => Date::from_ymd(y, m, 1),
            Period::Year => Date::from_ymd(y, 1, 1),
        };
        // Only a week can start before the earliest date there is.
        start.unwrap_or(Date::MIN)
    }

    /// The first and the last day of the period `date` is in, cut down to the range
    /// `within`, which holds `date`.
    pub fn bounds(self, date: Date, within: (Date, Date)) -> (Date, Date) {
        let first = self.start(date);
        let (year, month, _) = first.ymd();
        let next = match self {
            Self::Day => first.add_days(1),
            Self::Week => first.add_days(7),
            Self::Month => Date::from_ymd(year + i32::from(month == 12), month % 12 + 1, 1),
            Self::Year => Date::from_ymd(year + 1, 1, 1),
        };
        let last = next.and_then(|day| day.add_days(-1)).unwrap_or(Date::MAX);
        (first.max(within.0), last.min(within.1))
    }

    /// How the period a bar stands for is named above the panel beside the graph.
    pub fn label(self, date: Date) -> String {
        let (y, m, d) = self.start(date).ymd();
        match self {
            Period::Day => format!("{y}-{m}-{d}"),
            Period::Week => format!("Week of {y}-{m}-{d}"),
            Period::Month => format!("{y}-{m}"),
            Period::Year => format!("{y}"),
        }
    }
}

/// One bar: the days with time in one period.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bar {
    /// The first and the last day in the period that have time.
    pub first: Date,
    pub last: Date,
    pub tags: TagSeconds,
    pub total: u64,
}

impl Bar {
    pub fn contains(&self, date: Date) -> bool {
        (self.first..=self.last).contains(&date)
    }

    /// Its tags, most time first, leaving out the ones without any.
    pub fn tags_by_time(&self) -> Vec<(usize, u64)> {
        let mut tags: Vec<(usize, u64)> = self
            .tags
            .iter()
            .map(|(&tag, &seconds)| (tag, seconds))
            .filter(|&(_, seconds)| seconds > 0)
            .collect();
        tags.sort_by_key(|&(_, s)| std::cmp::Reverse(s));
        tags
    }
}

/// The bars for days' totals per tag, as [`super::Accumulation::days`] gives them.
pub fn bars(days: &BTreeMap<Date, TagSeconds>, period: Period) -> Vec<Bar> {
    let mut bars: Vec<Bar> = Vec::new();
    for (&date, tags) in days {
        let total: u64 = tags.values().sum();
        if total == 0 {
            continue;
        }
        match bars.last_mut() {
            Some(bar) if period.start(bar.first) == period.start(date) => {
                bar.last = date;
                for (&tag, &seconds) in tags {
                    *bar.tags.entry(tag).or_default() += seconds;
                }
                bar.total += total;
            }
            _ => bars.push(Bar {
                first: date,
                last: date,
                tags: tags.clone(),
                total,
            }),
        }
    }
    bars
}

/// How the daily graph handles days with no tracked time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Spacing {
    #[default]
    Compact,
    Weekdays,
    Calendar,
}

impl Spacing {
    pub const OPTIONS: [(Self, &'static str); 3] = [
        (Self::Compact, "Hide empty days"),
        (Self::Weekdays, "Show weekday gaps"),
        (Self::Calendar, "Show all day gaps"),
    ];
}

/// The positions of recorded bars. Empty dates are represented by gaps between
/// positions, so even a large gap needs no per-day allocation.
#[derive(Default)]
pub struct Slots(Vec<i32>);

impl Slots {
    pub fn new(bars: &[Bar], period: Period, spacing: Spacing) -> Self {
        let mut positions = Vec::with_capacity(bars.len());
        let mut previous: Option<Date> = None;
        let mut slot = 0;
        for bar in bars {
            if period == Period::Day
                && let Some(before) = previous
            {
                let gap = bar.first.days_since_epoch() - before.days_since_epoch() - 1;
                slot += match spacing {
                    Spacing::Compact => 0,
                    Spacing::Calendar => gap,
                    Spacing::Weekdays => {
                        let start = before.weekday() as i32 + 1;
                        gap / 7 * 5
                            + (0..gap % 7)
                                .filter(|offset| (start + offset) % 7 < 5)
                                .count() as i32
                    }
                };
            }
            positions.push(slot);
            slot += 1;
            previous = Some(bar.first);
        }
        Self(positions)
    }

    pub fn position(&self, bar: usize) -> i32 {
        self.0[bar]
    }

    pub fn first_at_or_after(&self, slot: i32) -> usize {
        self.0.partition_point(|&position| position < slot)
    }

    fn count(&self) -> i32 {
        self.0.last().map_or(0, |last| last + 1)
    }
}

/// How the bars fit a graph of a given size, which painting, clicking and scrolling all
/// have to agree on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub bar_width: i32,
    pub total_width: i32,
    /// The time the full height stands for, unless the bars are normalized.
    pub scale: u64,
}

/// The narrowest a bar gets, in pixels at 96 dots per inch: past that, the graph
/// scrolls.
pub const MIN_BAR_WIDTH: i32 = 20;

/// The bars in a graph `width` pixels wide, each at least `min_bar_width` wide.
pub fn layout(
    bars: &[Bar],
    slots: &Slots,
    period: Period,
    width: i32,
    min_bar_width: i32,
) -> Layout {
    let biggest = bars.iter().map(|b| b.total).max().unwrap_or(0);
    let count = slots.count().max(1);
    let bar_width = if bars.is_empty() {
        0
    } else {
        (width / count).max(min_bar_width)
    };
    Layout {
        bar_width,
        total_width: bar_width.saturating_mul(count),
        scale: biggest.min(period.max_seconds()),
    }
}

/// The bar under `x` pixels from the graph's left edge, with the graph scrolled by
/// `scroll` pixels.
pub fn hit(slots: &Slots, layout: &Layout, x: i32, scroll: i32) -> Option<usize> {
    if layout.bar_width == 0 || x < 0 {
        return None;
    }
    let slot = x.saturating_add(scroll) / layout.bar_width;
    slots.0.binary_search(&slot).ok()
}

/// The scroll position closest to `scroll` that shows all of a bar in a graph `width`
/// pixels wide, or the bar's left end if it doesn't fit.
pub fn scroll_to_bar(slots: &Slots, layout: &Layout, bar: usize, scroll: i32, width: i32) -> i32 {
    let left = slots.position(bar).saturating_mul(layout.bar_width);
    let right = left.saturating_add(layout.bar_width);
    scroll.clamp((right - width).min(left), left)
}

/// One coloured piece of a bar, in pixels from the top of the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub tag: usize,
    pub top: i32,
    pub bottom: i32,
}

/// The pieces of one bar in a graph `height` pixels high. Bars hang centred, which lines
/// the tags of bars of different heights up better than a shared floor does; a
/// normalized bar is scaled to its own total and fills the height.
pub fn segments(
    bar: &Bar,
    layout: &Layout,
    period: Period,
    normalized: bool,
    height: i32,
) -> Vec<Segment> {
    let scale = if normalized { bar.total } else { layout.scale }.min(period.max_seconds());
    if scale == 0 || height <= 0 {
        return Vec::new();
    }
    let h = u64::try_from(height).unwrap_or(0);
    let pixels = |seconds: u64| i32::try_from(seconds.min(scale) * h / scale).unwrap_or(height);
    let base = height - (height - pixels(bar.total)) / 2;
    let mut segments = Vec::new();
    let mut bottom = base;
    let mut running = 0;
    for (&tag, &seconds) in &bar.tags {
        running += seconds;
        // Measured off the running total, so rounding leaves no gap at the top.
        let top = (base - pixels(running)).max(0);
        if top < bottom {
            segments.push(Segment { tag, top, bottom });
            bottom = top;
            if bottom <= 0 {
                break;
            }
        }
    }
    segments
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::tests::date;

    fn days(entries: &[(&str, usize, u64)]) -> BTreeMap<Date, TagSeconds> {
        let mut days = BTreeMap::new();
        for &(on, tag, seconds) in entries {
            *days
                .entry(date(on))
                .or_insert_with(TagSeconds::new)
                .entry(tag)
                .or_default() += seconds;
        }
        days
    }

    #[test]
    fn periods_start_on_mondays_firsts_and_new_years() {
        // 2026-12-03 is a Thursday.
        let thursday = date("2026-12-03");
        assert_eq!(Period::Day.start(thursday), thursday);
        assert_eq!(Period::Week.start(thursday), date("2026-11-30"));
        assert_eq!(Period::Week.start(date("2026-11-30")), date("2026-11-30"));
        assert_eq!(Period::Week.start(date("2026-12-06")), date("2026-11-30"));
        assert_eq!(Period::Month.start(thursday), date("2026-12-01"));
        assert_eq!(Period::Year.start(thursday), date("2026-01-01"));
        assert_eq!(Period::Week.label(thursday), "Week of 2026-11-30");
        assert_eq!(Period::Month.label(thursday), "2026-12");
        assert_eq!(Period::Year.label(thursday), "2026");
        assert_eq!(Period::Day.label(thursday), "2026-12-3");
        assert_eq!(Period::Week.start(Date::MIN), Date::MIN);
    }

    #[test]
    fn bars_group_days_with_time_by_period() {
        let days = days(&[
            ("2026-11-29", 0, 100), // Sunday
            ("2026-11-30", 1, 200), // Monday
            ("2026-12-02", 0, 300),
            ("2026-12-02", 2, 50),
            ("2026-12-09", 0, 0),
        ]);
        let daily = bars(&days, Period::Day);
        assert_eq!(daily.len(), 3, "a day without time gets no bar");
        let weekly = bars(&days, Period::Week);
        assert_eq!(weekly.len(), 2);
        assert_eq!(
            (weekly[1].first, weekly[1].last, weekly[1].total),
            (date("2026-11-30"), date("2026-12-02"), 550)
        );
        assert_eq!(weekly[1].tags_by_time(), [(0, 300), (1, 200), (2, 50)]);
        assert!(weekly[1].contains(date("2026-12-01")));
        let monthly = bars(&days, Period::Month);
        assert_eq!(monthly.len(), 2);
        assert_eq!(bars(&days, Period::Year).len(), 1);
    }

    #[test]
    fn gaps_use_calendar_positions_and_keep_tracked_weekends() {
        let samples = days(&[
            ("2026-12-04", 0, 10),
            ("2026-12-06", 0, 20), // Sunday with tracked time
            ("2026-12-08", 0, 30),
        ]);
        let daily = bars(&samples, Period::Day);
        let all = Slots::new(&daily, Period::Day, Spacing::Calendar);
        let weekdays = Slots::new(&daily, Period::Day, Spacing::Weekdays);
        assert_eq!(all.0, [0, 2, 4]);
        assert_eq!(weekdays.0, [0, 1, 3]);
        let layout = layout(&daily, &all, Period::Day, 100, MIN_BAR_WIDTH);
        assert_eq!(hit(&all, &layout, 20, 0), None);
        assert_eq!(hit(&all, &layout, 10, 30), Some(1));
        let weekly = bars(&samples, Period::Week);
        assert_eq!(
            Slots::new(&weekly, Period::Week, Spacing::Calendar).0,
            [0, 1]
        );
    }

    #[test]
    fn bounds_cover_the_period_inside_the_range() {
        let all = (Date::MIN, Date::MAX);
        let day = date("2024-02-12"); // Monday
        let bounds = |period: Period| period.bounds(day, all);
        assert_eq!(bounds(Period::Day), (day, day));
        assert_eq!(bounds(Period::Week), (day, date("2024-02-18")));
        assert_eq!(
            bounds(Period::Month),
            (date("2024-02-01"), date("2024-02-29"))
        );
        assert_eq!(
            bounds(Period::Year),
            (date("2024-01-01"), date("2024-12-31"))
        );
        assert_eq!(
            Period::Month.bounds(date("2024-12-31"), all),
            (date("2024-12-01"), date("2024-12-31"))
        );
        assert_eq!(
            Period::Year.bounds(Date::MAX, all),
            (date("9999-01-01"), Date::MAX)
        );
        assert_eq!(Period::Week.bounds(Date::MIN, all).0, Date::MIN);

        let within = (date("2024-02-05"), date("2024-02-20"));
        assert_eq!(Period::Month.bounds(day, within), within);
        assert_eq!(
            Period::Week.bounds(day, within),
            (day, date("2024-02-18")),
            "a range around the whole period changes nothing"
        );
        assert_eq!(Period::Year.bounds(day, (day, day)), (day, day));
    }

    #[test]
    fn scrolling_to_a_bar_moves_no_further_than_needed() {
        let days = days(&[("2026-12-01", 0, 60), ("2026-12-11", 0, 60)]);
        let bars = bars(&days, Period::Day);
        let slots = Slots::new(&bars, Period::Day, Spacing::Calendar);
        let layout = layout(&bars, &slots, Period::Day, 100, MIN_BAR_WIDTH);
        // The bars are at 0 to 20 and 200 to 220.
        let to = |bar, scroll, width| scroll_to_bar(&slots, &layout, bar, scroll, width);
        assert_eq!(to(0, 120, 100), 0);
        assert_eq!(to(1, 0, 100), 120);
        assert_eq!(to(1, 150, 100), 150, "it already shows");
        assert_eq!(to(1, 0, 10), 200, "narrower than the bar");
    }

    #[test]
    fn layout_scrolls_past_the_minimum_width_and_caps_the_scale() {
        let days = days(&[
            ("2026-12-01", 0, 3600),
            ("2026-12-02", 0, 200_000), // more than a day can hold
        ]);
        let bars = bars(&days, Period::Day);
        let slots = Slots::new(&bars, Period::Day, Spacing::Compact);
        let layout = layout(&bars, &slots, Period::Day, 300, MIN_BAR_WIDTH);
        assert_eq!((layout.bar_width, layout.total_width), (150, 300));
        assert_eq!(layout.scale, 86_400);
        assert_eq!(hit(&slots, &layout, 10, 0), Some(0));
        assert_eq!(hit(&slots, &layout, 160, 0), Some(1));
        assert_eq!(hit(&slots, &layout, 299, 10), None);
        assert_eq!(hit(&slots, &layout, -1, 0), None);
        let narrow = super::layout(&bars, &slots, Period::Day, 30, MIN_BAR_WIDTH);
        assert_eq!((narrow.bar_width, narrow.total_width), (20, 40));
        assert_eq!(
            super::layout(&[], &Slots::default(), Period::Day, 300, MIN_BAR_WIDTH).bar_width,
            0
        );
    }

    #[test]
    fn segments_stack_tags_and_hang_centred() {
        let days = days(&[
            ("2026-12-01", 0, 300),
            ("2026-12-01", 3, 100),
            ("2026-12-02", 0, 800),
        ]);
        let bars = bars(&days, Period::Day);
        let layout = layout(
            &bars,
            &Slots::new(&bars, Period::Day, Spacing::Compact),
            Period::Day,
            200,
            MIN_BAR_WIDTH,
        );
        // The first bar is half the scale: 50 of 100 pixels, hanging from 75 to 25.
        let first = segments(&bars[0], &layout, Period::Day, false, 100);
        assert_eq!(
            first,
            [
                Segment {
                    tag: 0,
                    top: 38,
                    bottom: 75
                },
                Segment {
                    tag: 3,
                    top: 25,
                    bottom: 38
                }
            ]
        );
        let full = segments(&bars[1], &layout, Period::Day, false, 100);
        assert_eq!(
            full,
            [Segment {
                tag: 0,
                top: 0,
                bottom: 100
            }]
        );
        let normalized = segments(&bars[0], &layout, Period::Day, true, 100);
        assert_eq!(
            normalized,
            [
                Segment {
                    tag: 0,
                    top: 25,
                    bottom: 100
                },
                Segment {
                    tag: 3,
                    top: 0,
                    bottom: 25
                }
            ]
        );
        // A bar over the cap is cut off at the top.
        let days = super::tests::days(&[("2026-12-01", 0, 100_000), ("2026-12-01", 1, 50)]);
        let bars = super::bars(&days, Period::Day);
        let layout = super::layout(
            &bars,
            &Slots::new(&bars, Period::Day, Spacing::Compact),
            Period::Day,
            100,
            MIN_BAR_WIDTH,
        );
        let over = segments(&bars[0], &layout, Period::Day, false, 100);
        assert_eq!(
            over,
            [Segment {
                tag: 0,
                top: 0,
                bottom: 100
            }]
        );
    }
}
