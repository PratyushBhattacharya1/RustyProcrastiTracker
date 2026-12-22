//! When time was spent, next to how much: each stretch a node was in front for is an
//! [`Interval`].
//!
//! Day records stay what everything adds up. An interval belongs to one of them, by its
//! node and [`Interval::day`], and goes where that record goes: merging, culling and
//! deleting move or drop both. Scaling a record's time leaves its intervals as they are,
//! since they say when the node was in front, not how much of that should count.
//!
//! A long history has many intervals, so the tree doesn't hold them. It keeps those not
//! saved yet, and the edits that saved ones still need, in its [`Changes`]; storage
//! applies both and reads back the days someone asks for ([`Changes::current_intervals`]).

use std::collections::{BTreeMap, HashMap};
use std::ops::RangeInclusive;

use crate::{Changes, Date, NodeId, Tree};

/// Seconds since 1970-01-01 00:00 on the local wall clock, with no regard for time zones:
/// the clock time is what a day's timeline shows. When clocks go back, the hour that
/// repeats has two intervals for the same time.
pub type WallSeconds = i64;

/// A stretch of time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    pub start: WallSeconds,
    pub seconds: u32,
}

impl Span {
    /// The first second after it.
    pub fn end(self) -> WallSeconds {
        self.start.saturating_add(i64::from(self.seconds))
    }
}

/// A stretch of time spent on one node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub node: NodeId,
    /// The date of the node's day record that the time counted towards. Days can start
    /// after midnight, and away time can reach back into the day before, so the span may
    /// lie partly or wholly on another calendar date.
    pub day: Date,
    pub span: Span,
}

/// Something done to a node's intervals of one day that storage has yet to do to the
/// ones it holds. Nodes are named by key, since a merged or deleted one is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntervalEdit {
    pub day: Date,
    pub node: u32,
    /// The key of the node they moved to, or `None` if they were deleted.
    pub to: Option<u32>,
}

/// Puts `span` among a node's spans of one day, replacing one with the same start.
fn put(spans: &mut Vec<Span>, span: Span) {
    // The span that grows is nearly always the last one.
    match spans.iter_mut().rev().find(|s| s.start == span.start) {
        Some(same) => *same = span,
        None => spans.push(span),
    }
}

impl Changes {
    /// Intervals that are new or got longer, by day.
    pub fn intervals(&self) -> impl Iterator<Item = Interval> + '_ {
        self.intervals.iter().flat_map(|(&(day, node), spans)| {
            spans.iter().map(move |&span| Interval { node, day, span })
        })
    }

    /// What the saved intervals still need, in the order it happened. Storage applies
    /// these before it adds [`Changes::intervals`], which are already where they belong.
    pub fn interval_edits(&self) -> &[IntervalEdit] {
        &self.interval_edits
    }

    /// The intervals of `days` as they are now: the saved ones, given by node key, with
    /// the edits and additions storage doesn't have yet. In order of their start. Saved
    /// ones without a day record in `tree`, which only a damaged or hand-edited file has,
    /// are left out: no edit of a day record would reach them.
    pub fn current_intervals(
        &self,
        tree: &Tree,
        saved: impl IntoIterator<Item = (u32, Date, Span)>,
        days: &RangeInclusive<Date>,
    ) -> Vec<Interval> {
        let mut by_key: HashMap<(Date, u32), Vec<Span>> = HashMap::new();
        for (key, day, span) in saved {
            by_key.entry((day, key)).or_default().push(span);
        }
        for edit in &self.interval_edits {
            if let Some(spans) = by_key.remove(&(edit.day, edit.node))
                && let Some(to) = edit.to
            {
                let there = by_key.entry((edit.day, to)).or_default();
                spans.into_iter().for_each(|span| put(there, span));
            }
        }
        let nodes: HashMap<u32, NodeId> = tree.ids().map(|id| (tree.node(id).key(), id)).collect();
        let mut current: BTreeMap<(Date, NodeId), Vec<Span>> = by_key
            .into_iter()
            .filter_map(|((day, key), spans)| {
                let id = *nodes.get(&key)?;
                tree.node(id).day(day)?;
                Some(((day, id), spans))
            })
            .collect();
        for unsaved in self.intervals().filter(|i| days.contains(&i.day)) {
            let spans = current.entry((unsaved.day, unsaved.node)).or_default();
            put(spans, unsaved.span);
        }
        let mut all: Vec<Interval> = current
            .into_iter()
            .flat_map(|((day, node), spans)| {
                spans
                    .into_iter()
                    .map(move |span| Interval { node, day, span })
            })
            .collect();
        all.sort_by_key(|i| (i.span.start, i.node));
        all
    }

    pub(crate) fn interval(&mut self, interval: Interval) {
        self.revision += 1;
        let spans = self.intervals.entry((interval.day, interval.node));
        put(spans.or_default(), interval.span);
    }

    /// Notes that `from`'s intervals of `day` now belong to `to`, or are gone.
    pub(crate) fn intervals_moved(
        &mut self,
        day: Date,
        from: (NodeId, u32),
        to: Option<(NodeId, u32)>,
    ) {
        self.revision += 1;
        if let Some(spans) = self.intervals.remove(&(day, from.0))
            && let Some((to, _)) = to
        {
            let there = self.intervals.entry((day, to)).or_default();
            spans.into_iter().for_each(|span| put(there, span));
        }
        self.interval_edits.push(IntervalEdit {
            day,
            node: from.1,
            to: to.map(|(_, key)| key),
        });
    }
}

impl Tree {
    /// Adds an interval that is complete, such as time away or one from another database.
    /// Its node must have a record for its day.
    pub fn add_interval(&mut self, interval: Interval) {
        self.changes.interval(interval);
    }

    /// Notes that a sample found `id` in front at `at`, which counts for the `seconds`
    /// that follow, towards `day`.
    ///
    /// Samples of one node that come one after the other make one interval, which grows.
    /// Timers aren't exact, so it may skip or repeat a moment of up to one sample (and at
    /// least two seconds). A longer gap, such as going idle or pausing, starts a new
    /// interval, and so does another node or day. The interval before that ends where the
    /// new one starts, so the two don't overlap.
    pub fn extend_interval(&mut self, id: NodeId, day: Date, at: WallSeconds, seconds: u32) {
        let seconds = seconds.max(1);
        let mut span = Span { start: at, seconds };
        let follows = |run: &Interval| {
            (at.saturating_sub(run.span.end())).unsigned_abs() <= u64::from(seconds.max(2))
        };
        if let Some(mut run) = self.run.take().filter(follows) {
            if run.node == id && run.day == day {
                let end = span.end().max(run.span.end());
                span = Span {
                    start: run.span.start,
                    seconds: u32::try_from(end - run.span.start).unwrap_or(u32::MAX),
                };
            } else if (run.span.start + 1..run.span.end()).contains(&at) {
                run.span.seconds = (at - run.span.start) as u32;
                self.changes.interval(run);
            }
        }
        let run = Interval {
            node: id,
            day,
            span,
        };
        self.changes.interval(run);
        self.run = Some(run);
    }

    /// Ends the interval that samples are adding to: the next one starts another.
    pub fn end_interval(&mut self) {
        self.run = None;
    }

    /// Moves `from`'s intervals of `day` to `to`, along with the day record.
    pub(crate) fn move_intervals(&mut self, day: Date, from: NodeId, to: NodeId) {
        let keys = (self.node(from).key(), self.node(to).key());
        self.changes
            .intervals_moved(day, (from, keys.0), Some((to, keys.1)));
        if let Some(run) = &mut self.run
            && run.node == from
            && run.day == day
        {
            run.node = to;
        }
    }

    /// Drops the intervals of `day` of a node with this id and key, along with the day
    /// record. The node may be gone already.
    pub(crate) fn drop_intervals(&mut self, day: Date, id: NodeId, key: u32) {
        self.changes.intervals_moved(day, (id, key), None);
        if self.run.is_some_and(|run| run.node == id && run.day == day) {
            self.run = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Day;

    const TODAY: &str = "2026-12-22";

    fn date(s: &str) -> Date {
        s.parse().unwrap()
    }

    fn spans(tree: &Tree) -> Vec<(NodeId, i64, u32)> {
        tree.changes()
            .intervals()
            .map(|i| (i.node, i.span.start, i.span.seconds))
            .collect()
    }

    /// A tree with nodes "a", "a - x" and "b", each with a record for today.
    fn tree() -> (Tree, [NodeId; 3]) {
        let mut tree = Tree::new();
        let ids = [
            tree.insert_path(&["a"]),
            tree.insert_path(&["a", "x"]),
            tree.insert_path(&["b"]),
        ];
        for id in ids {
            let mut day = Day::new(date(TODAY));
            day.active_seconds = 60;
            tree.add_day(id, day);
        }
        tree.clear_changes();
        (tree, ids)
    }

    #[test]
    fn samples_in_a_row_make_one_interval() {
        let (mut tree, [a, _, b]) = tree();
        let day = date(TODAY);
        // The timer runs late, then early, then misses a tick.
        for at in [100, 106, 110, 120] {
            tree.extend_interval(a, day, at, 5);
        }
        assert_eq!(spans(&tree), [(a, 100, 25)]);
        // Another node takes over a second before the last sample's time was up.
        tree.extend_interval(b, day, 124, 5);
        assert_eq!(spans(&tree), [(a, 100, 24), (b, 124, 5)]);
        // Coming back is a new interval, and so is a gap, another day or a clock change.
        tree.extend_interval(a, day, 129, 5);
        tree.extend_interval(a, day, 140, 5);
        tree.extend_interval(a, date("2026-12-23"), 145, 5);
        tree.extend_interval(a, date("2026-12-23"), 50, 5);
        assert_eq!(
            spans(&tree),
            [
                (a, 100, 24),
                (a, 129, 5),
                (a, 140, 5),
                (b, 124, 5),
                (a, 145, 5),
                (a, 50, 5)
            ]
        );
    }

    #[test]
    fn an_interval_keeps_growing_after_a_save() {
        let (mut tree, [a, ..]) = tree();
        let day = date(TODAY);
        tree.extend_interval(a, day, 100, 5);
        tree.clear_changes();
        assert!(tree.changes().is_empty());
        tree.extend_interval(a, day, 105, 5);
        assert_eq!(spans(&tree), [(a, 100, 10)]);
        assert!(!tree.changes().is_empty());
        tree.end_interval();
        tree.extend_interval(a, day, 110, 5);
        assert_eq!(spans(&tree), [(a, 100, 10), (a, 110, 5)]);
    }

    #[test]
    fn intervals_follow_their_day_records() {
        let (mut tree, [a, x, b]) = tree();
        let day = date(TODAY);
        tree.extend_interval(x, day, 100, 5);
        let (key_a, key_x, key_b) = (tree.node(a).key(), tree.node(x).key(), tree.node(b).key());
        // Culling moves the short record of the leaf "x" to "a", and then that of "a",
        // which is a leaf by now, to the root.
        tree.cull(200);
        let root = tree.root();
        assert_eq!(spans(&tree), [(root, 100, 5)]);
        let edit = |node, to| IntervalEdit { day, node, to };
        assert_eq!(
            tree.changes().interval_edits(),
            [
                edit(key_x, Some(key_a)),
                edit(key_a, Some(1)),
                edit(key_b, Some(1))
            ]
        );
        // The interval still grows where it went.
        tree.extend_interval(root, day, 105, 5);
        assert_eq!(spans(&tree), [(root, 100, 10)]);
    }

    #[test]
    fn merging_moves_intervals_and_deleting_drops_them() {
        let (mut tree, [a, x, b]) = tree();
        let day = date(TODAY);
        tree.extend_interval(b, day, 100, 5);
        tree.extend_interval(x, day, 105, 5);
        tree.merge_into(b, a).unwrap();
        assert_eq!(spans(&tree), [(a, 100, 5), (x, 105, 5)]);
        assert!(tree.remove(a));
        assert_eq!(spans(&tree), []);
        assert_eq!(tree.changes().interval_edits().len(), 3);
        // The interval that was growing went with its node.
        let again = tree.insert_path(&["a", "x"]);
        tree.extend_interval(again, day, 110, 5);
        assert_eq!(spans(&tree), [(again, 110, 5)]);
    }

    #[test]
    fn saved_intervals_are_read_through_the_unsaved_changes() {
        let (mut tree, [a, x, b]) = tree();
        let (day, other) = (date(TODAY), date("2026-12-21"));
        let key = |tree: &Tree, id| tree.node(id).key();
        let span = |start, seconds| Span { start, seconds };
        let saved = [
            (key(&tree, a), day, span(100, 5)),
            (key(&tree, b), day, span(105, 5)),
            (key(&tree, x), day, span(110, 5)),
            // A node that no longer exists.
            (9999, day, span(1, 1)),
        ];
        tree.remove_day(x, day);
        tree.add_interval(Interval {
            node: a,
            day: other,
            span: span(1, 1),
        });
        tree.merge_into(b, a).unwrap();
        tree.add_interval(Interval {
            node: a,
            day,
            span: span(100, 5),
        });
        tree.add_interval(Interval {
            node: a,
            day,
            span: span(50, 9),
        });
        let read = tree.changes().current_intervals(&tree, saved, &(day..=day));
        let read: Vec<_> = read
            .iter()
            .map(|i| (i.node, i.span.start, i.span.seconds))
            .collect();
        assert_eq!(read, [(a, 50, 9), (a, 100, 5), (a, 105, 5)]);
    }
}
