//! What the statistics make of [`Interval`]s: one day in order, and the time-of-day
//! filter. Both only know about time that was recorded with its start, which isn't
//! every day's (see [`crate::intervals`]).

use std::collections::HashMap;
use std::ops::RangeInclusive;

use crate::intervals::WallSeconds;
use crate::track::LocalTime;
use crate::{Date, Interval, NodeId, Span, Tree};

use super::{Counted, Filter, counted};

const MINUTES_PER_DAY: u16 = 24 * 60;
const SECONDS_PER_DAY: i64 = 24 * 60 * 60;
const SECONDS_PER_HOUR: i64 = 60 * 60;

/// The part of a span that lies within another, if any.
fn overlap(span: Span, start: WallSeconds, end: WallSeconds) -> Option<Span> {
    let (start, end) = (span.start.max(start), span.end().min(end));
    let seconds = u32::try_from(end.saturating_sub(start)).ok()?;
    (seconds > 0).then_some(Span { start, seconds })
}

/// A part of the day by the clock, the same one every day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hours {
    from: u16,
    to: u16,
}

impl Hours {
    /// Between two times in minutes after midnight, the last one up to 24:00. A range
    /// that ends before it starts goes on past midnight. `None` if it covers the whole
    /// day, which needs no filter, or if a time isn't one.
    pub fn new(from: u16, to: u16) -> Option<Hours> {
        let times = from < MINUTES_PER_DAY && (1..=MINUTES_PER_DAY).contains(&to);
        (times && from != to && to - from.min(to) != MINUTES_PER_DAY).then_some(Hours { from, to })
    }

    pub fn from_minute(self) -> u16 {
        self.from
    }

    pub fn to_minute(self) -> u16 {
        self.to
    }

    /// The parts of `span` within these hours, in order.
    pub fn parts(self, span: Span) -> impl Iterator<Item = Span> {
        let from = i64::from(self.from) * 60;
        let mut to = i64::from(self.to) * 60;
        if to < from {
            to += SECONDS_PER_DAY;
        }
        let day = |at: WallSeconds| at.div_euclid(SECONDS_PER_DAY);
        // The hours of the day before can reach past midnight into the span.
        (day(span.start) - 1..=day(span.end())).filter_map(move |day| {
            // Only a damaged file has times so far off that this doesn't fit.
            let midnight = day.checked_mul(SECONDS_PER_DAY)?;
            overlap(
                span,
                midnight.saturating_add(from),
                midnight.saturating_add(to),
            )
        })
    }
}

/// How much of each day record's time lies within some [`Hours`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeInHours {
    hours: Hours,
    seconds: HashMap<(NodeId, Date), u32>,
    /// The days it covers, and the tree's [revision](crate::Changes::revision) then.
    covers: Option<(RangeInclusive<Date>, u64)>,
}

impl TimeInHours {
    /// Works it out from the intervals of the days to look at.
    ///
    /// A day record whose time was scaled down, or that has overlapping intervals, holds
    /// less time than its intervals. Those then count for less too, so that no part of a
    /// day exceeds the whole.
    pub fn new(hours: Hours, tree: &Tree, intervals: &[Interval]) -> TimeInHours {
        #[derive(Default)]
        struct Sum {
            all: u64,
            within: u64,
        }
        let mut sums: HashMap<(NodeId, Date), Sum> = HashMap::new();
        for interval in intervals {
            let sum = sums.entry((interval.node, interval.day)).or_default();
            sum.all += u64::from(interval.span.seconds);
            let within = hours.parts(interval.span).map(|s| u64::from(s.seconds));
            sum.within += within.sum::<u64>();
        }
        let seconds = sums.into_iter().filter_map(|((node, day), sum)| {
            let recorded = u64::from(tree.get(node)?.day(day)?.active_seconds);
            let within = if sum.all > recorded {
                (u128::from(sum.within) * u128::from(recorded) / u128::from(sum.all)) as u64
            } else {
                sum.within
            };
            (within > 0).then_some(((node, day), u32::try_from(within).unwrap_or(u32::MAX)))
        });
        TimeInHours {
            hours,
            seconds: seconds.collect(),
            covers: None,
        }
    }

    /// Notes that it was worked out from all intervals of `days`, for
    /// [`is_current`](Self::is_current).
    pub fn covering(mut self, days: RangeInclusive<Date>, tree: &Tree) -> TimeInHours {
        self.covers = Some((days, tree.changes().revision()));
        self
    }

    /// Whether it holds for `days` as the tree is now, so that the intervals, which can
    /// be many, needn't be read again.
    pub fn is_current(&self, days: &RangeInclusive<Date>, tree: &Tree) -> bool {
        self.covers.as_ref().is_some_and(|(covered, revision)| {
            *revision == tree.changes().revision()
                && covered.start() <= days.start()
                && days.end() <= covered.end()
        })
    }

    /// The hours without any time in them yet, to choose them before it is worked out.
    pub fn unknown(hours: Hours) -> TimeInHours {
        TimeInHours {
            hours,
            seconds: HashMap::new(),
            covers: None,
        }
    }

    pub fn hours(&self) -> Hours {
        self.hours
    }

    /// How much of the node's own time on that day counts.
    pub fn seconds(&self, node: NodeId, day: Date) -> u32 {
        self.seconds.get(&(node, day)).copied().unwrap_or(0)
    }
}

impl Filter {
    /// The parts of an interval's span within the filter's hours.
    pub fn parts(&self, span: Span) -> Vec<Span> {
        match &self.hours {
            Some(hours) => hours.hours().parts(span).collect(),
            None => vec![span],
        }
    }
}

/// What a day's timeline tells apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    Programs,
    Windows,
    Tags,
}

impl Detail {
    /// Every choice with its name.
    pub const OPTIONS: [(Detail, &'static str); 3] = [
        (Detail::Programs, "By program"),
        (Detail::Windows, "By window"),
        (Detail::Tags, "By tag"),
    ];
}

/// A stretch of one activity on a day's timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub span: Span,
    /// The time recorded in it: less than its length if it has breaks.
    pub seconds: u32,
    pub tag: usize,
    /// The node to name it after. `None` for a tag's block, or if the node is hidden all
    /// the way up.
    pub node: Option<NodeId>,
}

/// The longest break that doesn't end a block. A look at something else for a moment
/// doesn't cut the work around it in two; it gets a block of its own on top.
const MAX_BREAK_SECONDS: i64 = 60;

/// The clock times that count as `day`: 24 hours from the day start setting on.
pub fn day_span(day: Date, day_start_hour: u32) -> Span {
    Span {
        start: i64::from(day.days_since_epoch()) * SECONDS_PER_DAY
            + i64::from(day_start_hour.min(23)) * SECONDS_PER_HOUR,
        seconds: SECONDS_PER_DAY as u32,
    }
}

/// The days whose intervals can lie within the clock times of `day`. Nearly all are its
/// own, but the day start setting may have been a later one when they were recorded, and
/// time away counts for the day it ended on, which can be a week later.
pub fn days_to_read(day: Date) -> RangeInclusive<Date> {
    day.add_days(-1).unwrap_or(day)..=day.add_days(7).unwrap_or(Date::MAX)
}

/// The day to open the timeline on: the last one of a range, or the one being tracked if
/// that is earlier. It can be the day before the calendar's, going by the day start setting.
pub fn opening_day(last: Date, now: LocalTime, day_start_hour: u32) -> Date {
    last.min(now.in_day_starting_at(day_start_hour).date)
}

/// The activities within a span, in order of their start, from intervals in that order.
/// They follow the filter except for its dates. A hidden node goes by the name of what
/// it is hidden in, as it does in the tree.
pub fn blocks(
    tree: &Tree,
    filter: &Filter,
    intervals: &[Interval],
    within: Span,
    detail: Detail,
) -> Vec<Block> {
    let Counted { tag, counts, .. } = counted(tree, filter);
    let mut blocks: Vec<Block> = Vec::new();
    let mut latest: HashMap<(Option<NodeId>, usize), usize> = HashMap::new();
    for interval in intervals {
        let i = interval.node.index();
        if !counts.get(i).is_some_and(|&counts| counts) {
            continue;
        }
        let Some(span) = overlap(interval.span, within.start, within.end()) else {
            continue;
        };
        let node = match detail {
            Detail::Tags => None,
            _ => shown_as(tree, interval.node, detail == Detail::Programs),
        };
        for part in filter.parts(span) {
            let last = latest.get(&(node, tag[i])).map(|&b| &mut blocks[b]);
            if let Some(block) = last
                && part.start - block.span.end() <= MAX_BREAK_SECONDS
            {
                let end = block.span.end().max(part.end());
                block.span.seconds = (end - block.span.start) as u32;
                block.seconds = block.seconds.saturating_add(part.seconds);
                continue;
            }
            latest.insert((node, tag[i]), blocks.len());
            blocks.push(Block {
                span: part,
                seconds: part.seconds,
                tag: tag[i],
                node,
            });
        }
    }
    blocks
}

/// The node that `id` goes by: itself or its program, or else what the topmost hidden
/// node above it is in. `None` if that is the root.
fn shown_as(tree: &Tree, id: NodeId, program: bool) -> Option<NodeId> {
    let mut shown = Some(id);
    let mut at = id;
    while let Some(parent) = tree.node(at).parent() {
        if tree.node(at).is_hidden() {
            shown = Some(parent);
        } else if program && parent == tree.root() {
            shown = Some(at);
        }
        at = parent;
    }
    shown.filter(|&node| node != tree.root())
}

/// The full hours around the blocks, for the timeline to show, or all of `within`
/// without any.
pub fn hours_around(blocks: &[Block], within: Span) -> Span {
    let start = blocks.iter().map(|b| b.span.start).min();
    let end = blocks.iter().map(|b| b.span.end()).max();
    let Some((start, end)) = start.zip(end) else {
        return within;
    };
    let start = start.div_euclid(SECONDS_PER_HOUR) * SECONDS_PER_HOUR;
    let end = -(-end).div_euclid(SECONDS_PER_HOUR) * SECONDS_PER_HOUR;
    Span {
        start,
        seconds: (end - start) as u32,
    }
}

/// Where a moment is on a timeline that shows `shown` on `width` pixels.
fn pixel(at: WallSeconds, shown: Span, width: i32) -> i32 {
    let offset = i128::from(at - shown.start) * i128::from(width);
    (offset / i128::from(shown.seconds.max(1))) as i32
}

/// The first pixel of a span and the one after its last. Even the shortest has one.
pub fn pixels(span: Span, shown: Span, width: i32) -> (i32, i32) {
    let left = pixel(span.start, shown, width);
    (left, pixel(span.end(), shown, width).max(left + 1))
}

/// The block at a pixel: of several, the one on top, which starts last.
pub fn hit(blocks: &[Block], shown: Span, width: i32, x: i32) -> Option<usize> {
    blocks.iter().rposition(|b| {
        let (left, right) = pixels(b.span, shown, width);
        (left..right).contains(&x)
    })
}

/// The hours to mark on the timeline, each with its pixel, at least `gap` pixels apart.
pub fn hour_marks(shown: Span, width: i32, gap: i32) -> Vec<(i32, u32)> {
    let step = [1, 2, 3, 4, 6, 12]
        .into_iter()
        .find(|step| pixel(shown.start + step * SECONDS_PER_HOUR, shown, width) >= gap)
        .unwrap_or(24)
        * SECONDS_PER_HOUR;
    let first = -(-shown.start).div_euclid(step) * step;
    (first..shown.end())
        .step_by(step as usize)
        .map(|at| {
            let hour = at.rem_euclid(SECONDS_PER_DAY) / SECONDS_PER_HOUR;
            (pixel(at, shown, width), hour as u32)
        })
        .collect()
}

/// The clock time as `h:mm:ss`.
pub fn clock(at: WallSeconds) -> String {
    let second = at.rem_euclid(SECONDS_PER_DAY);
    format!(
        "{}:{:02}:{:02}",
        second / 3600,
        second / 60 % 60,
        second % 60
    )
}

/// The date and the time as `yyyy-mm-dd hh:mm:ss`, which spreadsheets and SQL read.
pub fn date_time(at: WallSeconds) -> String {
    let day = i32::try_from(at.div_euclid(SECONDS_PER_DAY)).ok();
    let nearest = if at < 0 { Date::MIN } else { Date::MAX };
    let date = day.and_then(Date::from_days_since_epoch).unwrap_or(nearest);
    format!("{date} {:0>8}", clock(at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::tests::{date, day, everything};

    const HOUR: i64 = 3600;

    /// `hour` o'clock on a day, in wall-clock seconds.
    fn at(on: &str, hour: i64) -> WallSeconds {
        i64::from(date(on).days_since_epoch()) * SECONDS_PER_DAY + hour * HOUR
    }

    fn span(start: WallSeconds, seconds: u32) -> Span {
        Span { start, seconds }
    }

    fn hours(from: u16, to: u16) -> Hours {
        Hours::new(from * 60, to * 60).unwrap()
    }

    #[test]
    fn hours_cut_spans_and_wrap_past_midnight() {
        assert_eq!(Hours::new(0, 1440), None);
        assert_eq!(Hours::new(540, 540), None);
        assert_eq!(Hours::new(1440, 60), None);
        assert_eq!(Hours::new(540, 0), None);

        let monday = at("2026-12-21", 0);
        let parts = |hours: Hours, span: Span| hours.parts(span).collect::<Vec<_>>();
        let office = hours(9, 17);
        assert_eq!(
            parts(office, span(monday + 8 * HOUR, 7200)),
            [span(monday + 9 * HOUR, 3600)]
        );
        assert!(parts(office, span(monday + 17 * HOUR, 7200)).is_empty());
        // Two days of it.
        assert_eq!(
            parts(office, span(monday + 16 * HOUR, 20 * 3600)),
            [
                span(monday + 16 * HOUR, 3600),
                span(monday + 33 * HOUR, 3 * 3600)
            ]
        );
        let night = hours(22, 6);
        assert_eq!(
            parts(night, span(monday + 5 * HOUR, 18 * 3600)),
            [
                span(monday + 5 * HOUR, 3600),
                span(monday + 22 * HOUR, 3600)
            ]
        );
        assert_eq!(
            parts(night, span(monday + 23 * HOUR, 7200)),
            [span(monday + 23 * HOUR, 7200)]
        );
        // Before 1970, where days divide the other way.
        assert_eq!(parts(night, span(-HOUR, 1800)), [span(-HOUR, 1800)]);
    }

    #[test]
    fn times_from_a_damaged_file_do_no_harm() {
        let (tree, [docs, ..]) = sample();
        let intervals = [
            interval(docs, i64::MIN, u32::MAX),
            interval(docs, i64::MAX - 5, u32::MAX),
        ];
        let night = hours(22, 6);
        for i in &intervals {
            for part in night.parts(i.span) {
                assert!(part.start >= i.span.start && part.end() <= i.span.end());
            }
        }
        let time = TimeInHours::new(night, &tree, &intervals);
        assert!(time.seconds(docs, date("2026-12-21")) <= 3600);
        let day = day_span(date("2026-12-21"), 0);
        assert!(blocks(&tree, &everything(), &intervals, day, Detail::Windows).is_empty());
        assert_eq!(date_time(i64::MIN)[..11], *"0001-01-01 ");
        assert_eq!(date_time(i64::MAX)[..11], *"9999-12-31 ");
    }

    /// chrome (tag 3) - docs, chrome - mail (hidden), editor (tag 1)
    fn sample() -> (Tree, [NodeId; 3]) {
        let mut tree = Tree::new();
        let docs = tree.insert_path(&["chrome", "docs"]);
        let mail = tree.insert_path(&["chrome", "mail"]);
        let editor = tree.insert_path(&["editor"]);
        let chrome = tree.find_path(&["chrome"]).unwrap();
        tree.set_tag(chrome, 3);
        tree.set_tag(editor, 1);
        tree.set_hidden(mail, true);
        for id in [docs, mail, editor] {
            tree.add_day(id, day("2026-12-21", 600, 3600));
        }
        (tree, [docs, mail, editor])
    }

    fn interval(node: NodeId, start: WallSeconds, seconds: u32) -> Interval {
        Interval {
            node,
            day: date("2026-12-21"),
            span: span(start, seconds),
        }
    }

    #[test]
    fn time_in_hours_never_exceeds_the_day_record() {
        let (mut tree, [docs, mail, editor]) = sample();
        let nine = at("2026-12-21", 9);
        let intervals = [
            interval(docs, nine - 1800, 3600),
            interval(mail, nine, 1200),
            interval(editor, nine - 3600, 7200),
        ];
        let time = TimeInHours::new(hours(9, 17), &tree, &intervals);
        let monday = date("2026-12-21");
        assert_eq!(time.seconds(docs, monday), 1800);
        // The rest of its hour was tracked before intervals were.
        assert_eq!(time.seconds(mail, monday), 1200);
        // Twice the time that the day record says.
        assert_eq!(time.seconds(editor, monday), 1800);
        assert_eq!(time.seconds(docs, date("2026-12-22")), 0);
        tree.update_days(docs, |d| d.active_seconds /= 2);
        let time = TimeInHours::new(hours(9, 17), &tree, &intervals);
        assert_eq!(time.seconds(docs, monday), 900);
    }

    #[test]
    fn time_in_hours_holds_until_the_tree_or_the_days_change() {
        let mut tree = Tree::new();
        let node = tree.insert_path(&["app"]);
        tree.add_day(node, day("2026-12-02", 0, 60));
        let days = |first, last| date(first)..=date(last);
        let work_out = |tree: &Tree| {
            let time = TimeInHours::new(hours(9, 17), tree, &[]);
            assert!(!time.is_current(&days("2026-12-02", "2026-12-02"), tree));
            time.covering(days("2026-12-01", "2026-12-03"), tree)
        };
        let time = work_out(&tree);
        assert!(time.is_current(&days("2026-12-01", "2026-12-03"), &tree));
        assert!(time.is_current(&days("2026-12-02", "2026-12-02"), &tree));
        assert!(!time.is_current(&days("2026-11-30", "2026-12-03"), &tree));
        assert!(!time.is_current(&days("2026-12-01", "2026-12-04"), &tree));
        assert!(
            !TimeInHours::unknown(hours(9, 17))
                .is_current(&days("2026-12-02", "2026-12-02"), &tree)
        );
        tree.clear_changes();
        assert!(
            time.is_current(&days("2026-12-01", "2026-12-03"), &tree),
            "saving changes nothing"
        );

        // Also while everything counts as changed, when single changes aren't listed.
        for everything in [false, true] {
            if everything {
                tree.mark_everything_changed();
            }
            let edits: [fn(&mut Tree, NodeId); 3] = [
                |tree, node| tree.add_day(node, day("2026-12-02", 0, 60)),
                |tree, _| {
                    tree.insert_path(&["app", "page"]);
                },
                |tree, _| {
                    tree.cull(61);
                },
            ];
            for edit in edits {
                let time = work_out(&tree);
                edit(&mut tree, node);
                assert!(!time.is_current(&days("2026-12-02", "2026-12-02"), &tree));
            }
        }
    }

    #[test]
    fn the_filter_counts_only_time_within_its_hours() {
        let (tree, [docs, _, editor]) = sample();
        let nine = at("2026-12-21", 9);
        let intervals = [
            interval(docs, nine - 1800, 3600),
            interval(editor, nine - 3600, 3600),
        ];
        let filter = Filter {
            hours: Some(TimeInHours::new(hours(9, 17), &tree, &intervals).into()),
            ..everything()
        };
        let acc = super::super::accumulate(&tree, &filter);
        assert_eq!(acc.seconds(tree.root()), 1800);
        assert_eq!(acc.totals(docs).seconds, 1800);
        // When the keys were pressed isn't known, and the day record started earlier.
        assert_eq!(acc.totals(docs).keys, 0);
        assert_eq!(acc.totals(docs).start, None);
        assert_eq!(acc.seconds(editor), 0);
        assert_eq!(acc.days()[&date("2026-12-21")], [(3, 1800)].into());
        let view = crate::stats::export::view_tree(&tree, &filter, &acc, &intervals);
        assert_eq!(view.shape().active_seconds, 1800);
        assert!(view.find_path(&["editor"]).is_none());
        let kept: Vec<Span> = view.changes().intervals().map(|i| i.span).collect();
        assert_eq!(kept, [span(nine, 1800)]);
    }

    #[test]
    fn blocks_bridge_short_breaks_and_leave_hidden_names_out() {
        let (tree, [docs, mail, editor]) = sample();
        let chrome = tree.find_path(&["chrome"]);
        let nine = at("2026-12-21", 9);
        let intervals = [
            interval(docs, nine, 300),
            interval(editor, nine + 300, 20),
            interval(docs, nine + 320, 100),
            interval(mail, nine + 420, 80),
            interval(editor, nine + 500, 100),
            // Cut off where the day ends.
            interval(docs, nine + 19 * HOUR - 60, 120),
        ];
        let day = day_span(date("2026-12-21"), 4);
        assert_eq!(day, span(at("2026-12-21", 4), 86_400));
        let blocks = |detail, filter: &Filter| {
            blocks(&tree, filter, &intervals, day, detail)
                .iter()
                .map(|b| {
                    (
                        b.span.start - nine,
                        b.span.seconds,
                        b.seconds,
                        b.tag,
                        b.node,
                    )
                })
                .collect::<Vec<_>>()
        };
        let late = 19 * HOUR - 60;
        assert_eq!(
            blocks(Detail::Programs, &everything()),
            [
                (0, 500, 480, 3, chrome),
                (300, 20, 20, 1, Some(editor)),
                (500, 100, 100, 1, Some(editor)),
                (late, 60, 60, 3, chrome),
            ]
        );
        assert_eq!(
            blocks(Detail::Windows, &everything())[..3],
            [
                (0, 420, 400, 3, Some(docs)),
                (300, 20, 20, 1, Some(editor)),
                // The hidden node goes by its parent's name.
                (420, 80, 80, 3, chrome),
            ]
        );
        let only_editor = Filter {
            text: "editor".into(),
            ..everything()
        };
        assert_eq!(
            blocks(Detail::Tags, &only_editor),
            [(300, 20, 20, 1, None), (500, 100, 100, 1, None)]
        );
        let evening = Filter {
            hours: Some(TimeInHours::new(hours(20, 24), &tree, &intervals).into()),
            ..everything()
        };
        assert!(blocks(Detail::Programs, &evening).is_empty());
    }

    #[test]
    fn a_program_hidden_at_the_top_has_no_name() {
        let (mut tree, [docs, _, editor]) = sample();
        let chrome = tree.find_path(&["chrome"]).unwrap();
        tree.set_hidden(chrome, true);
        for program in [false, true] {
            assert_eq!(shown_as(&tree, docs, program), None);
            assert_eq!(shown_as(&tree, editor, program), Some(editor));
        }
    }

    #[test]
    fn the_strip_shows_full_hours_with_room_for_their_labels() {
        let nine = at("2026-12-21", 9);
        let block = |start, seconds| Block {
            span: span(start, seconds),
            seconds,
            tag: 0,
            node: None,
        };
        let day = day_span(date("2026-12-21"), 0);
        let list = [block(nine + 60, 3600), block(nine + 1800, 5)];
        let shown = hours_around(&list, day);
        assert_eq!(shown, span(nine, 7200));
        assert_eq!(hours_around(&[], day), day);
        assert_eq!(hours_around(&[block(nine, 3600)], day), span(nine, 3600));

        assert_eq!(pixels(list[0].span, shown, 720), (6, 366));
        assert_eq!(pixels(list[1].span, shown, 720), (180, 181));
        assert_eq!(hit(&list, shown, 720, 180), Some(1));
        assert_eq!(hit(&list, shown, 720, 181), Some(0));
        assert_eq!(hit(&list, shown, 720, 5), None);

        assert_eq!(hour_marks(shown, 720, 40), [(0, 9), (360, 10)]);
        // 30 pixels an hour is too close for 40, so every other hour.
        let marks = hour_marks(day, 720, 40);
        assert_eq!(marks.len(), 12);
        assert_eq!(marks[1], (60, 2));
        // The first mark is a round hour, not the start.
        let from_four = day_span(date("2026-12-21"), 4);
        assert_eq!(hour_marks(from_four, 200, 40)[0], (16, 6));
    }

    #[test]
    fn the_timeline_opens_on_the_day_being_tracked() {
        let tuesday = date("2026-12-22");
        let at = |hour| LocalTime::new(tuesday, hour, 30).unwrap();
        // At 1:30 with days that start at 4:00, it is still Monday.
        assert_eq!(opening_day(tuesday, at(1), 4), date("2026-12-21"));
        assert_eq!(opening_day(tuesday, at(4), 4), tuesday);
        assert_eq!(opening_day(tuesday, at(1), 0), tuesday);
        // A range of earlier days ends where it ends.
        assert_eq!(
            opening_day(date("2026-12-01"), at(12), 4),
            date("2026-12-01")
        );
    }

    #[test]
    fn a_day_reads_the_time_away_that_ended_days_later() {
        let saturday = date("2026-12-19");
        let days = days_to_read(saturday);
        assert!(days.contains(&date("2026-12-18")));
        // The longest time away that is recorded can start on this day.
        let (_, minutes) = crate::Settings::range("away_dialog_minutes").unwrap();
        let end = day_span(saturday, 0).end() + i64::from(minutes) * 60;
        let ended = Date::from_days_since_epoch(((end - 1) / SECONDS_PER_DAY) as i32).unwrap();
        assert!(days.contains(&ended), "{ended}");
        assert_eq!(
            days_to_read(Date::MAX),
            Date::MAX.add_days(-1).unwrap()..=Date::MAX
        );
    }

    #[test]
    fn times_read_like_a_clock() {
        let nine = at("2026-12-21", 9);
        assert_eq!(clock(nine + 65), "9:01:05");
        assert_eq!(date_time(nine + 65), "2026-12-21 09:01:05");
        assert_eq!(date_time(-1), "1969-12-31 23:59:59");
    }
}
