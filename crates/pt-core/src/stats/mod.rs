//! The numbers behind the statistics window: time per node over a date range, the rows
//! its tree shows, and how they are worded. This is the accumulation and display half
//! of `src/node.h` and `src/statview.h` in the C++ app, without the controls. The time
//! graph is in [`graph`], and the Edit menu's operations are in [`edit`].
//!
//! Differences from the C++ app, all deliberate:
//!
//! * Folding goes by the number of children: a node with exactly one child and no time
//!   of its own shares a row with that child. The C++ app stops folding a node for good
//!   once it has had a second child, even if that one was deleted since.
//! * A row's bar shows its time split by the tags it really came from. The C++ app
//!   draws a node whose time all came from one other tag in its own tag's colour.
//! * Totals are 64-bit, so the percentages of long ranges don't wrap around.
//! * A start time of exactly midnight is shown; the C++ app took a zero minute for none.

pub mod edit;
pub mod export;
pub mod graph;
pub mod reports;
pub mod timeline;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use caseless::{Caseless, default_case_fold_str};

use crate::{Date, Day, NodeId, Tree};

/// Seconds per tag, storing only tags with time.
pub type TagSeconds = BTreeMap<usize, u64>;

/// What a node holds within the range: its own day records and everything below it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub seconds: u64,
    pub semi_idle_seconds: u64,
    pub keys: u64,
    pub left_clicks: u64,
    pub right_clicks: u64,
    pub scroll_wheel: u64,
    /// For a node with at most one child, the most recent day in range and the minute
    /// it started at (the node's own, or else its child's). `None` for a node with
    /// several children, as in the C++ app, and if the filter counts only some hours.
    pub start: Option<(Date, u16)>,
}

/// What the statistics count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    /// The first and the last day counted.
    pub first: Date,
    pub last: Date,
    pub tags: TagFilter,
    /// Limit the view to this top-level program and its descendants.
    pub program: Option<NodeId>,
    /// An additional subtree restriction, used by Time View.
    pub subtree: Option<NodeId>,
    /// Whether to omit hidden subtrees from totals and the graph.
    pub exclude_hidden: bool,
    /// Count only the time spent within some hours of the day. Input counts have no
    /// time of day, so none of them count then. Whoever sets this has to work it out
    /// again when the tree or the dates change.
    pub hours: Option<Arc<timeline::TimeInHours>>,
    /// Only nodes whose name, or an ancestor's, contains this after Unicode case folding.
    pub text: String,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            first: Date::MIN,
            last: Date::MAX,
            tags: TagFilter::default(),
            program: None,
            subtree: None,
            exclude_hidden: false,
            hours: None,
            text: String::new(),
        }
    }
}

/// Tag rules on effective tags, including inherited tags. An empty include set
/// includes all tags. Exclusion wins when the same tag appears in both sets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagFilter {
    pub include: BTreeSet<usize>,
    pub exclude: BTreeSet<usize>,
}

impl TagFilter {
    fn counts(&self, tag: usize) -> bool {
        (self.include.is_empty() || self.include.contains(&tag)) && !self.exclude.contains(&tag)
    }

    /// Renumbers selections along with the tag catalog after a deletion.
    pub fn remove_slot(&mut self, deleted: usize) {
        for tags in [&mut self.include, &mut self.exclude] {
            *tags = tags
                .iter()
                .filter_map(|&tag| match tag.cmp(&deleted) {
                    std::cmp::Ordering::Less => Some(tag),
                    std::cmp::Ordering::Equal => None,
                    std::cmp::Ordering::Greater => Some(tag - 1),
                })
                .collect();
        }
    }
}

/// How a node's time splits up by tag, kept compact: most nodes have one tag.
#[derive(Clone, Copy, Debug)]
enum TagMix {
    Nothing,
    One(usize),
    /// Index into [`Accumulation::mixes`].
    Many(u32),
}

/// The totals of every node for one [`Filter`].
pub struct Accumulation {
    totals: Vec<Totals>,
    mix: Vec<TagMix>,
    mixes: Vec<TagSeconds>,
    days: BTreeMap<Date, TagSeconds>,
}

impl Accumulation {
    /// The node's totals: zero for a node added after accumulating.
    pub fn totals(&self, id: NodeId) -> Totals {
        self.totals.get(id.index()).copied().unwrap_or_default()
    }

    pub fn seconds(&self, id: NodeId) -> u64 {
        self.totals.get(id.index()).map_or(0, |t| t.seconds)
    }

    /// The node's nonzero tag totals, in tag order.
    pub fn tags(&self, id: NodeId) -> impl Iterator<Item = (usize, u64)> + '_ {
        let (one, many) = match self.mix.get(id.index()) {
            Some(&TagMix::One(tag)) => (Some((tag, self.seconds(id))), None),
            Some(&TagMix::Many(i)) => (None, Some(&self.mixes[i as usize])),
            Some(TagMix::Nothing) | None => (None, None),
        };
        one.into_iter().chain(
            many.into_iter()
                .flatten()
                .map(|(&tag, &seconds)| (tag, seconds)),
        )
    }

    /// Seconds per tag on each day in range that has any time counted.
    pub fn days(&self) -> &BTreeMap<Date, TagSeconds> {
        &self.days
    }

    /// Adds `child`'s tag split to `parent`'s, given what `parent` held before.
    fn add_mix(&mut self, parent: usize, parent_seconds: u64, child: usize) {
        let child_seconds = self.totals[child].seconds;
        if child_seconds == 0 {
            return;
        }
        let new = match (self.mix[parent], self.mix[child]) {
            (_, TagMix::Nothing) => return,
            (TagMix::Nothing, TagMix::One(tag)) => TagMix::One(tag),
            (TagMix::One(a), TagMix::One(b)) if a == b => TagMix::One(a),
            (TagMix::Many(i), TagMix::One(tag)) => {
                *self.mixes[i as usize].entry(tag).or_default() += child_seconds;
                return;
            }
            (TagMix::Many(to), TagMix::Many(from)) => {
                // Each mixed node owns its own map.
                let [to, from] = self
                    .mixes
                    .get_disjoint_mut([to as usize, from as usize])
                    .expect("different nodes have distinct tag totals");
                for (&tag, &seconds) in from.iter() {
                    *to.entry(tag).or_default() += seconds;
                }
                return;
            }
            (mine, theirs) => {
                let mut split = match theirs {
                    TagMix::One(tag) => BTreeMap::from([(tag, child_seconds)]),
                    TagMix::Many(i) => self.mixes[i as usize].clone(),
                    TagMix::Nothing => unreachable!(),
                };
                if let TagMix::One(tag) = mine {
                    *split.entry(tag).or_default() += parent_seconds;
                }
                self.mixes.push(split);
                TagMix::Many(u32::try_from(self.mixes.len() - 1).expect("fewer than 2^32 nodes"))
            }
        };
        self.mix[parent] = new;
    }
}

/// Which nodes have their own days counted by a [`Filter`], worked out from the root
/// down.
struct Counted {
    /// Every node, parents before their children.
    order: Vec<NodeId>,
    /// By node index: the effective tag, inherited from the nearest tagged ancestor.
    tag: Vec<usize>,
    /// By node index: whether the node's own days count, going by the tag and whether
    /// its name or an ancestor's contains the text (C++ `node_is_in_filter`).
    counts: Vec<bool>,
}

fn counted(tree: &Tree, filter: &Filter) -> Counted {
    #[derive(Clone, Copy, Default)]
    struct PathMatch {
        text: bool,
        program: bool,
        subtree: bool,
        hidden: bool,
    }

    let bound = tree.id_bound();
    let order: Vec<NodeId> = tree.descendants(tree.root()).collect();
    let mut tag = vec![0; bound];
    let mut matches = vec![PathMatch::default(); bound];
    let mut counts = vec![false; bound];
    let needle = default_case_fold_str(&filter.text);
    let mut folded_name = String::new();
    for &id in &order {
        let node = tree.node(id);
        let (parent_tag, parent_matches) = match node.parent() {
            Some(p) => (tag[p.index()], matches[p.index()]),
            None => (0, PathMatch::default()),
        };
        let i = id.index();
        tag[i] = if node.tag() != 0 {
            node.tag()
        } else {
            parent_tag
        };
        let text = parent_matches.text
            || needle.is_empty()
            || if node.name().is_ascii() {
                contains_ignore_ascii_case(node.name(), &needle)
            } else {
                folded_name.clear();
                folded_name.extend(node.name().chars().default_case_fold());
                folded_name.contains(&needle)
            };
        let path = PathMatch {
            text,
            program: parent_matches.program || filter.program.is_none_or(|program| program == id),
            subtree: parent_matches.subtree || filter.subtree.is_none_or(|subtree| subtree == id),
            hidden: parent_matches.hidden || node.is_hidden(),
        };
        matches[i] = path;
        counts[i] = path.text
            && path.program
            && path.subtree
            && !(filter.exclude_hidden && path.hidden)
            && filter.tags.counts(tag[i]);
    }
    Counted { order, tag, counts }
}

/// The day records within the filter's dates. A range that ends before it starts (the
/// date pickers allow one) holds nothing, as in the C++ app.
fn in_range<'a>(days: &'a [Day], filter: &Filter) -> &'a [Day] {
    let from = days.partition_point(|d| d.date < filter.first);
    let to = days.partition_point(|d| d.date <= filter.last).max(from);
    &days[from..to]
}

/// The node's day records as the filter's dates and hours leave them.
fn days_in_view<'a>(tree: &'a Tree, id: NodeId, filter: &Filter) -> Cow<'a, [Day]> {
    let days = in_range(tree.node(id).days(), filter);
    let Some(hours) = &filter.hours else {
        return Cow::Borrowed(days);
    };
    let within = days.iter().filter_map(|day| {
        let active_seconds = hours.seconds(id, day.date);
        (active_seconds > 0).then(|| Day {
            first_minute: day.first_minute,
            active_seconds,
            ..Day::new(day.date)
        })
    });
    Cow::Owned(within.collect())
}

/// Adds up every node's day records within the filter, like the C++ `node::accumulate`:
/// a node counts its own days if it passes the filter, and everything below it.
pub fn accumulate(tree: &Tree, filter: &Filter) -> Accumulation {
    let bound = tree.id_bound();
    let mut acc = Accumulation {
        totals: vec![Totals::default(); bound],
        mix: vec![TagMix::Nothing; bound],
        mixes: Vec::new(),
        days: BTreeMap::new(),
    };
    let Counted { order, tag, counts } = counted(tree, filter);
    for &id in &order {
        let i = id.index();
        if !counts[i] {
            continue;
        }
        let node = tree.node(id);
        let days = days_in_view(tree, id, filter);
        let totals = &mut acc.totals[i];
        for day in days.iter() {
            totals.seconds += u64::from(day.active_seconds);
            totals.semi_idle_seconds += u64::from(day.semi_idle_seconds);
            totals.keys += u64::from(day.keys);
            totals.left_clicks += u64::from(day.left_clicks);
            totals.right_clicks += u64::from(day.right_clicks);
            totals.scroll_wheel += u64::from(day.scroll_wheel);
            if day.active_seconds > 0 {
                *acc.days
                    .entry(day.date)
                    .or_default()
                    .entry(tag[i])
                    .or_default() += u64::from(day.active_seconds);
            }
        }
        // A day record's start can lie outside the filter's hours.
        if node.children().len() <= 1 && filter.hours.is_none() {
            totals.start = days.last().map(|d| (d.date, d.first_minute));
        }
        if totals.seconds > 0 {
            acc.mix[i] = TagMix::One(tag[i]);
        }
    }
    // Children come after their parents in `order`, so going backwards adds each node
    // into its parent once it is complete.
    for &id in order.iter().rev() {
        let Some(parent) = tree.node(id).parent() else {
            continue;
        };
        let (c, p) = (id.index(), parent.index());
        let child = acc.totals[c];
        let before = acc.totals[p].seconds;
        let totals = &mut acc.totals[p];
        totals.seconds += child.seconds;
        totals.semi_idle_seconds += child.semi_idle_seconds;
        totals.keys += child.keys;
        totals.left_clicks += child.left_clicks;
        totals.right_clicks += child.right_clicks;
        totals.scroll_wheel += child.scroll_wheel;
        if totals.start.is_none() && tree.node(parent).children().len() == 1 {
            totals.start = child.start;
        }
        acc.add_mix(p, before, c);
    }
    acc
}

/// Whether `haystack` contains `needle`, ignoring ASCII case, like the C++ `stristr`.
pub fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    n.is_empty() || h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// The oldest day with anything recorded, which "All Time" starts at.
pub fn first_day(tree: &Tree) -> Option<Date> {
    tree.ids()
        .filter_map(|id| tree.node(id).days().first().map(|d| d.date))
        .min()
}

/// The date ranges the statistics window offers to set in one go.
pub const QUICK_RANGES: [&str; 11] = [
    "Today",
    "Yesterday",
    "Since Monday Morning",
    "Last 7 Days",
    "Last 14 Days",
    "Month To Date",
    "30 Days",
    "90 Days",
    "Year To Date",
    "Since A Year Ago",
    "All Time",
];

/// The first and last day of [`QUICK_RANGES`]`[index]`, counting from `today` (a calendar
/// date, as the C++ app uses here, not one shifted by the day start hour). "All Time"
/// starts at `first_day`, the oldest day with anything recorded.
pub fn quick_range(index: usize, today: Date, first_day: Option<Date>) -> Option<(Date, Date)> {
    let back = |days: u32| today.add_days(-(days as i32)).unwrap_or(Date::MIN);
    let (y, m, d) = today.ymd();
    let first = match index {
        0 => today,
        1 => return Some((back(1), back(1))),
        // On a Monday this goes back a whole week, as in the C++ app.
        2 => back(if today.weekday() == 0 {
            7
        } else {
            today.weekday()
        }),
        3 => back(6),
        4 => back(13),
        5 => back(d - 1),
        6 => back(30),
        7 => back(90),
        8 => Date::from_ymd(y, 1, 1).unwrap_or(Date::MIN),
        // A year before February 29 is March 1, where the C++ app's 29th sorts.
        9 => Date::from_ymd(y - 1, m, d)
            .or_else(|| Date::from_ymd(y - 1, 3, 1))
            .unwrap_or(Date::MIN),
        10 => first_day.map_or(today, |f| f.min(today)),
        _ => return None,
    };
    Some((first, today))
}

/// How the tree shows an accumulation.
pub struct View<'a> {
    /// Rows with less time than this many minutes are left out.
    pub min_filter_minutes: u32,
    /// Rows with several children down to this depth start expanded.
    pub fold_level: u32,
    /// Nodes the user expanded, which stay expanded.
    pub expanded: &'a HashSet<NodeId>,
}

/// One row of the statistics tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The node the row stands for: the last of a chain of nodes that share the row.
    pub node: NodeId,
    /// Its time, then the names of the nodes that share the row.
    pub label: String,
    /// How many rows up the tree it has above it.
    pub depth: u32,
    pub expanded: bool,
    /// Whether any row would show under it.
    pub has_children: bool,
}

/// The row at the top of the tree, or `None` if nothing is in range.
pub fn top_row(tree: &Tree, acc: &Accumulation, view: &View) -> Option<Row> {
    top_row_from(tree, acc, view, tree.root())
}

/// Starts the rows at a specific branch, omitting its ancestors.
pub fn top_row_from(tree: &Tree, acc: &Accumulation, view: &View, node: NodeId) -> Option<Row> {
    tree.get(node)?;
    row(tree, acc, view, node, 0, 0, String::new())
}

/// The rows under `parent`, most time first, as the C++ `node::treeview` lists them.
pub fn child_rows(tree: &Tree, acc: &Accumulation, view: &View, parent: &Row) -> Vec<Row> {
    let depth = parent.depth + 1;
    match tree.node(parent.node).children() {
        &[only] => row(tree, acc, view, only, depth, 0, String::new())
            .into_iter()
            .collect(),
        children => {
            let mut sorted = children.to_vec();
            // Stable, so ties stay in name order.
            sorted.sort_by_key(|&c| std::cmp::Reverse(acc.seconds(c)));
            let level = time_level(sorted.first().map_or(0, |&c| acc.seconds(c)));
            sorted
                .into_iter()
                .filter_map(|c| row(tree, acc, view, c, depth, level, String::new()))
                .collect()
        }
    }
}

/// A row of [`open_rows`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRow {
    /// The position in the list of the row it goes under, or `None` for the first ones.
    pub parent: Option<usize>,
    pub row: Row,
}

/// `rows`, and the rows under those that start out expanded, parents before children.
/// Rows under a collapsed one are left out until someone opens it.
pub fn open_rows(tree: &Tree, acc: &Accumulation, view: &View, rows: Vec<Row>) -> Vec<OpenRow> {
    let mut open: Vec<OpenRow> = Vec::new();
    let mut stack: Vec<_> = rows.into_iter().rev().map(|row| (None, row)).collect();
    while let Some((parent, row)) = stack.pop() {
        if row.expanded {
            let index = Some(open.len());
            let children = child_rows(tree, acc, view, &row);
            stack.extend(children.into_iter().rev().map(|child| (index, child)));
        }
        open.push(OpenRow { parent, row });
    }
    open
}

/// Every row there is, expanded or not, parents before children.
pub fn all_rows(tree: &Tree, acc: &Accumulation, view: &View) -> Vec<NodeId> {
    let mut order = Vec::new();
    let mut stack: Vec<Row> = top_row(tree, acc, view).into_iter().collect();
    while let Some(row) = stack.pop() {
        order.push(row.node);
        stack.extend(child_rows(tree, acc, view, &row).into_iter().rev());
    }
    order
}

/// The time a full-width bar stands for: the biggest row under the top one, so that it
/// fills the width, as in the C++ app.
pub fn bar_scale(tree: &Tree, acc: &Accumulation, top: &Row) -> u64 {
    let children = tree.node(top.node).children();
    let biggest = if children.len() > 1 {
        children.iter().map(|&c| acc.seconds(c)).max().unwrap_or(0)
    } else {
        acc.seconds(top.node)
    };
    biggest.max(1)
}

fn row(
    tree: &Tree,
    acc: &Accumulation,
    view: &View,
    mut id: NodeId,
    depth: u32,
    level: u32,
    mut names: String,
) -> Option<Row> {
    loop {
        if !shown(tree, acc, view, id) {
            return None;
        }
        let node = tree.node(id);
        if !names.is_empty() {
            names.push_str(" - ");
        }
        names.push_str(match node.name() {
            // A new database's root has no name; the C++ app calls it this.
            "" if node.parent().is_none() => "(root)",
            name => name,
        });
        match node.children() {
            &[only] if node.days().is_empty() => id = only,
            _ => break,
        }
    }
    let node = tree.node(id);
    Some(Row {
        node: id,
        label: format!("{} - {names}", format_duration(acc.seconds(id), level)),
        depth,
        expanded: (depth < view.fold_level && node.children().len() > 1)
            || view.expanded.contains(&id),
        has_children: node.children().iter().any(|&c| has_row(tree, acc, view, c)),
    })
}

/// Whether the node is neither hidden nor filtered out.
fn shown(tree: &Tree, acc: &Accumulation, view: &View, id: NodeId) -> bool {
    let seconds = acc.seconds(id);
    !tree.node(id).is_hidden() && seconds > 0 && seconds / 60 >= u64::from(view.min_filter_minutes)
}

/// Whether [`row`] would give the node a row.
fn has_row(tree: &Tree, acc: &Accumulation, view: &View, mut id: NodeId) -> bool {
    loop {
        if !shown(tree, acc, view, id) {
            return false;
        }
        let node = tree.node(id);
        match node.children() {
            &[only] if node.days().is_empty() => id = only,
            _ => return true,
        }
    }
}

/// How much of `h:mm:ss` rows show, decided by the biggest of them: minutes from a
/// minute up, hours from an hour up.
fn time_level(biggest: u64) -> u32 {
    u32::from(biggest > 60) + u32::from(biggest > 60 * 60)
}

/// `seconds` as the C++ `daydata::format` writes them: `ss`, `mm:ss` or `h:mm:ss`, with
/// at least as many parts as `level` asks for (0 to 2).
pub fn format_duration(seconds: u64, level: u32) -> String {
    let (hours, minutes, secs) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let mut s = String::new();
    if hours > 0 || level > 1 {
        let _ = write!(s, "{hours}:");
    }
    if hours > 0 || minutes > 0 || level > 0 {
        let _ = write!(s, "{minutes:02}:");
    }
    let _ = write!(s, "{secs:02}");
    s
}

/// The row's tooltip, as the C++ `daydata::formatstats` writes it.
pub fn format_stats(totals: &Totals, parent_seconds: u64) -> String {
    let percent = |part: u64, whole: u64| (part * 100).checked_div(whole).unwrap_or(0);
    let mut s = format!("{}% of parent", percent(totals.seconds, parent_seconds));
    if totals.semi_idle_seconds > 0 && totals.seconds > 0 {
        let _ = write!(
            s,
            ", {}% semiidle",
            percent(totals.semi_idle_seconds, totals.seconds)
        );
    }
    for (count, what) in [
        (totals.keys, "keys"),
        (totals.left_clicks, "lmb"),
        (totals.right_clicks, "rmb"),
        (totals.scroll_wheel, "scrollwheel"),
    ] {
        if count > 0 {
            let _ = write!(s, ", {count} {what}");
        }
    }
    if let Some((date, minute)) = totals.start {
        let (y, m, d) = date.ymd();
        let _ = write!(
            s,
            ", {}:{:02} start on {y}-{m}-{d}",
            minute / 60,
            minute % 60
        );
    }
    s
}

/// The node a row's "% of parent" is of: the nearest ancestor with other children than
/// the one on the way down, or the node itself if there is none.
pub fn stats_parent(tree: &Tree, id: NodeId) -> NodeId {
    let mut up = tree.node(id).parent();
    while let Some(p) = up {
        if tree.node(p).children().len() != 1 {
            return p;
        }
        up = tree.node(p).parent();
    }
    id
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn date(s: &str) -> Date {
        s.parse().unwrap()
    }

    pub(crate) fn day(on: &str, minute: u16, seconds: u32) -> Day {
        Day {
            first_minute: minute,
            active_seconds: seconds,
            semi_idle_seconds: seconds / 10,
            keys: 1,
            ..Day::new(date(on))
        }
    }

    pub(crate) fn everything() -> Filter {
        Filter::default()
    }

    /// chrome (tag 3) - github.com - PR, chrome - news; code - main.rs; idle (no children)
    fn sample() -> (Tree, [NodeId; 6]) {
        let mut tree = Tree::new();
        let pr = tree.insert_path(&["chrome", "github.com", "PR"]);
        let news = tree.insert_path(&["chrome", "news"]);
        let main = tree.insert_path(&["code", "main.rs"]);
        let idle = tree.insert_path(&["idle"]);
        let chrome = tree.find_path(&["chrome"]).unwrap();
        let code = tree.find_path(&["code"]).unwrap();
        tree.set_tag(chrome, 3);
        tree.add_day(pr, day("2026-12-01", 600, 3000));
        tree.add_day(pr, day("2026-12-03", 610, 1000));
        tree.add_day(news, day("2026-12-02", 620, 500));
        tree.add_day(main, day("2026-12-02", 630, 7200));
        tree.add_day(idle, day("2026-11-01", 640, 50));
        (tree, [chrome, pr, news, code, main, idle])
    }

    #[test]
    fn totals_add_up_within_the_range() {
        let (tree, [chrome, pr, news, code, main, idle]) = sample();
        let acc = accumulate(&tree, &everything());
        assert_eq!(acc.seconds(tree.root()), 11750);
        assert_eq!(acc.seconds(chrome), 4500);
        assert_eq!(acc.totals(chrome).keys, 3);
        assert_eq!(acc.totals(chrome).semi_idle_seconds, 450);

        let december = Filter {
            first: date("2026-12-02"),
            last: date("2026-12-02"),
            ..everything()
        };
        let acc = accumulate(&tree, &december);
        assert_eq!(acc.seconds(pr), 0);
        assert_eq!(acc.seconds(news), 500);
        assert_eq!(acc.seconds(code), 7200);
        assert_eq!(acc.seconds(main), 7200);
        assert_eq!(acc.seconds(idle), 0);
        assert_eq!(acc.seconds(tree.root()), 7700);
        let only = acc.days().get(&date("2026-12-02")).unwrap();
        assert_eq!((only[&3], only[&0]), (500, 7200));
        assert_eq!(acc.days().len(), 1);
    }

    #[test]
    fn filters_go_by_inherited_tag_and_ancestor_names() {
        let (tree, [chrome, pr, _, code, _, _]) = sample();
        let tagged = accumulate(
            &tree,
            &Filter {
                tags: TagFilter {
                    include: BTreeSet::from([3]),
                    ..TagFilter::default()
                },
                ..everything()
            },
        );
        assert_eq!(tagged.seconds(pr), 4000);
        assert_eq!(tagged.seconds(code), 0);
        assert_eq!(tagged.seconds(tree.root()), 4500);

        let text = accumulate(
            &tree,
            &Filter {
                text: "GITHUB".into(),
                ..everything()
            },
        );
        // The match is on github.com, so PR below it counts too, and chrome above it
        // only for what is below.
        assert_eq!(text.seconds(pr), 4000);
        assert_eq!(text.seconds(chrome), 4000);
        assert_eq!(text.seconds(code), 0);
        assert!(contains_ignore_ascii_case("Main.RS", "main.rs"));
        assert!(contains_ignore_ascii_case("anything", ""));
        assert!(!contains_ignore_ascii_case("rs", "main.rs"));
    }

    #[test]
    fn tag_include_and_exclude_rules_use_inherited_tags() {
        let (mut tree, [_, pr, news, code, main, idle]) = sample();
        tree.set_tag(news, 5);
        tree.set_tag(code, 2);
        let mut filter = Filter {
            tags: TagFilter {
                include: [2, 3, 5].into(),
                exclude: [2].into(),
            },
            ..Filter::default()
        };
        let acc = accumulate(&tree, &filter);
        assert_eq!(acc.seconds(pr), 4000);
        assert_eq!(acc.seconds(news), 500);
        assert_eq!(acc.seconds(main), 0);
        assert_eq!(acc.seconds(idle), 0);
        filter.tags.include.clear();
        let acc = accumulate(&tree, &filter);
        assert_eq!(acc.seconds(main), 0);
        assert_eq!(acc.seconds(idle), 50);
    }

    #[test]
    fn program_node_and_hidden_filters_intersect_in_totals_and_graph() {
        let (mut tree, [chrome, pr, news, code, ..]) = sample();
        let github = tree.find_path(&["chrome", "github.com"]).unwrap();
        tree.set_hidden(github, true);
        let mut filter = Filter {
            program: Some(chrome),
            ..Filter::default()
        };
        let acc = accumulate(&tree, &filter);
        assert_eq!(acc.seconds(tree.root()), 4500);
        assert_eq!(acc.days().len(), 3);
        filter.exclude_hidden = true;
        let acc = accumulate(&tree, &filter);
        assert_eq!(acc.seconds(tree.root()), 500);
        assert_eq!(acc.seconds(pr), 0);
        assert_eq!(
            acc.days().keys().copied().collect::<Vec<_>>(),
            [date("2026-12-02")]
        );
        filter.subtree = Some(news);
        let acc = accumulate(&tree, &filter);
        assert_eq!(acc.seconds(news), 500);
        filter.subtree = Some(code);
        assert!(accumulate(&tree, &filter).days().is_empty());
        filter.program = None;
        assert_eq!(accumulate(&tree, &filter).seconds(tree.root()), 7200);
    }

    #[test]
    fn tag_filter_slots_follow_catalog_removals() {
        let mut tags = TagFilter {
            include: [1, 2, 300].into(),
            exclude: [0, 3].into(),
        };
        tags.remove_slot(2);
        assert_eq!(tags.include, [1, 299].into());
        assert_eq!(tags.exclude, [0, 2].into());
    }

    #[test]
    fn text_filter_uses_unicode_case_folding() {
        for (name, needle, matches) in [
            ("Не в СЕБЕ", "себе", true),
            ("Berliner Straße", "STRASSE", true),
            ("ΠΡΩΤΟΣ", "πρωτος", true), // Final sigma and normal sigma fold together.
            ("Main.rs", "MAIN.Rſ", true), // The Unicode needle can fold to ASCII.
            ("CAFÉ", "cafe", false),
        ] {
            let mut tree = Tree::new();
            let leaf = tree.insert_path(&[name, "entry"]);
            let other = tree.insert_path(&["unrelated"]);
            tree.add_day(leaf, day("2026-12-01", 600, 300));
            tree.add_day(other, day("2026-12-01", 600, 60));

            let acc = accumulate(
                &tree,
                &Filter {
                    text: needle.into(),
                    ..everything()
                },
            );
            let expected = if matches { 300 } else { 0 };
            assert_eq!(
                acc.seconds(leaf),
                expected,
                "{name:?} with filter {needle:?}"
            );
            assert_eq!(acc.seconds(tree.root()), expected);
            assert_eq!(acc.seconds(other), 0);
        }
    }

    #[test]
    fn start_comes_from_the_newest_day_of_leaves_and_chains() {
        let (tree, [chrome, pr, _, code, main, _]) = sample();
        let acc = accumulate(&tree, &everything());
        assert_eq!(acc.totals(pr).start, Some((date("2026-12-03"), 610)));
        // github.com has one child and no days: it takes PR's.
        let github = tree.find_path(&["chrome", "github.com"]).unwrap();
        assert_eq!(acc.totals(github).start, Some((date("2026-12-03"), 610)));
        assert_eq!(acc.totals(code).start, acc.totals(main).start);
        assert_eq!(acc.totals(chrome).start, None);
    }

    #[test]
    fn tag_splits_follow_where_the_time_came_from() {
        let (mut tree, [chrome, pr, news, _, _, _]) = sample();
        tree.set_tag(news, 5);
        let acc = accumulate(&tree, &everything());
        let split: TagSeconds = acc.tags(chrome).collect();
        assert_eq!(
            (split[&3], split[&5], split.values().sum::<u64>()),
            (4000, 500, 4500)
        );
        assert_eq!(acc.tags(pr).collect::<Vec<_>>(), [(3, 4000)]);
        let root: TagSeconds = acc.tags(tree.root()).collect();
        assert_eq!((root[&0], root[&3], root[&5]), (7250, 4000, 500));
        // A node whose time all comes from a child with another tag shows that tag.
        let github = tree.find_path(&["chrome", "github.com"]).unwrap();
        tree.set_tag(github, 0);
        tree.set_tag(pr, 7);
        let acc = accumulate(&tree, &everything());
        assert_eq!(acc.tags(github).collect::<Vec<_>>(), [(7, 4000)]);
    }

    #[test]
    fn rows_fold_chains_filter_and_sort() {
        let (mut tree, [chrome, pr, news, code, main, idle]) = sample();
        let expanded = HashSet::new();
        let view = View {
            min_filter_minutes: 0,
            fold_level: 1,
            expanded: &expanded,
        };
        let acc = accumulate(&tree, &everything());
        let top = top_row(&tree, &acc, &view).unwrap();
        assert_eq!(top.label, "3:15:50 - (root)");
        assert!(top.expanded && top.has_children);
        let rows = child_rows(&tree, &acc, &view, &top);
        let labels: Vec<_> = rows.iter().map(|r| r.label.as_str()).collect();
        // code has no time of its own, so it shares a row with its only child.
        assert_eq!(
            labels,
            [
                "2:00:00 - code - main.rs",
                "1:15:00 - chrome",
                "0:00:50 - idle"
            ]
        );
        assert_eq!(rows[0].node, main);
        assert!(!rows[1].expanded, "fold level 1 only expands the top row");
        let chrome_rows = child_rows(&tree, &acc, &view, &rows[1]);
        let labels: Vec<_> = chrome_rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["1:06:40 - github.com - PR", "0:08:20 - news"]);
        assert_eq!(chrome_rows[0].node, pr);
        assert_eq!(rows[1].node, chrome);
        assert_eq!(
            all_rows(&tree, &acc, &view),
            [tree.root(), main, chrome, pr, news, idle]
        );
        assert_eq!(bar_scale(&tree, &acc, &top), 7200);

        // The tree starts with the open rows, and opening one adds what is under it.
        let list = |rows, view: &View| -> Vec<_> {
            let rows = open_rows(&tree, &acc, view, rows);
            rows.into_iter().map(|r| (r.parent, r.row.node)).collect()
        };
        let root = tree.root();
        assert_eq!(
            list(vec![top.clone()], &view),
            [
                (None, root),
                (Some(0), main),
                (Some(0), chrome),
                (Some(0), idle)
            ]
        );
        assert_eq!(list(chrome_rows, &view), [(None, pr), (None, news)]);
        let deeper = View {
            fold_level: 2,
            ..view
        };
        assert_eq!(
            list(vec![top], &deeper),
            [
                (None, root),
                (Some(0), main),
                (Some(0), chrome),
                (Some(2), pr),
                (Some(2), news),
                (Some(0), idle)
            ]
        );

        // Time of its own stops the folding.
        tree.add_day(code, day("2026-12-02", 0, 60));
        let acc = accumulate(&tree, &everything());
        let rows = child_rows(&tree, &acc, &view, &top_row(&tree, &acc, &view).unwrap());
        assert_eq!(rows[0].label, "2:01:00 - code");
        assert_eq!(rows[0].node, code);

        // Hidden nodes and ones under the minimum go, and so does a parent left empty.
        tree.set_hidden(news, true);
        let view = View {
            min_filter_minutes: 2,
            ..view
        };
        let top = top_row(&tree, &acc, &view).unwrap();
        let rows = child_rows(&tree, &acc, &view, &top);
        assert_eq!(rows.len(), 2, "idle is under two minutes");
        assert!(!rows.iter().any(|r| r.node == idle));
        let chrome_row = rows.iter().find(|r| r.node == chrome).unwrap();
        assert_eq!(child_rows(&tree, &acc, &view, chrome_row).len(), 1);
    }

    #[test]
    fn expanded_nodes_and_fold_level_decide_what_starts_open() {
        let (tree, [chrome, ..]) = sample();
        let acc = accumulate(&tree, &everything());
        let mut expanded = HashSet::new();
        expanded.insert(chrome);
        let view = View {
            min_filter_minutes: 0,
            fold_level: 1,
            expanded: &expanded,
        };
        let top = top_row(&tree, &acc, &view).unwrap();
        let rows = child_rows(&tree, &acc, &view, &top);
        assert!(rows.iter().find(|r| r.node == chrome).unwrap().expanded);
        let view = View {
            fold_level: 0,
            expanded: &HashSet::new(),
            ..view
        };
        assert!(!top_row(&tree, &acc, &view).unwrap().expanded);
    }

    #[test]
    fn nothing_in_range_means_no_rows() {
        let (tree, _) = sample();
        let acc = accumulate(
            &tree,
            &Filter {
                first: date("2027-01-01"),
                last: date("2027-01-31"),
                ..everything()
            },
        );
        let expanded = HashSet::new();
        let view = View {
            min_filter_minutes: 0,
            fold_level: 1,
            expanded: &expanded,
        };
        assert_eq!(top_row(&tree, &acc, &view), None);
        assert!(all_rows(&tree, &acc, &view).is_empty());
        assert_eq!(first_day(&tree), Some(date("2026-11-01")));
    }

    #[test]
    fn a_range_that_ends_before_it_starts_holds_nothing() {
        let (tree, [chrome, pr, ..]) = sample();
        // PR has days on the 1st and the 3rd, and news on the 2nd, between the two ends.
        let backwards = Filter {
            first: date("2026-12-03"),
            last: date("2026-12-01"),
            ..everything()
        };
        let acc = accumulate(&tree, &backwards);
        assert_eq!(acc.seconds(tree.root()), 0);
        assert_eq!(acc.seconds(chrome), 0);
        assert_eq!(acc.totals(pr), Totals::default());
        assert!(acc.days().is_empty());
    }

    #[test]
    fn durations_and_stats_read_like_the_cpp_app() {
        assert_eq!(format_duration(45, 0), "45");
        assert_eq!(format_duration(45, 1), "00:45");
        assert_eq!(format_duration(45, 2), "0:00:45");
        assert_eq!(format_duration(125, 0), "02:05");
        assert_eq!(format_duration(3725, 0), "1:02:05");
        assert_eq!(format_duration(100 * 3600, 0), "100:00:00");

        let totals = Totals {
            seconds: 600,
            semi_idle_seconds: 150,
            keys: 12,
            left_clicks: 0,
            right_clicks: 2,
            scroll_wheel: 3,
            start: Some((date("2026-12-03"), 9 * 60 + 5)),
        };
        assert_eq!(
            format_stats(&totals, 2400),
            "25% of parent, 25% semiidle, 12 keys, 2 rmb, 3 scrollwheel, 9:05 start on 2026-12-3"
        );
        assert_eq!(format_stats(&Totals::default(), 0), "0% of parent");
    }

    #[test]
    fn quick_ranges_count_back_from_today() {
        let thursday = date("2026-12-03");
        let range = |i| quick_range(i, thursday, Some(date("2024-05-06"))).unwrap();
        assert_eq!(range(0), (thursday, thursday));
        assert_eq!(range(1), (date("2026-12-02"), date("2026-12-02")));
        assert_eq!(range(2), (date("2026-11-30"), thursday));
        assert_eq!(range(3).0, date("2026-11-27"));
        assert_eq!(range(4).0, date("2026-11-20"));
        assert_eq!(range(5).0, date("2026-12-01"));
        assert_eq!(range(6).0, date("2026-11-03"));
        assert_eq!(range(7).0, date("2026-09-04"));
        assert_eq!(range(8).0, date("2026-01-01"));
        assert_eq!(range(9).0, date("2025-12-03"));
        assert_eq!(range(10).0, date("2024-05-06"));
        assert_eq!(quick_range(11, thursday, None), None);
        let monday = date("2026-11-30");
        assert_eq!(quick_range(2, monday, None).unwrap().0, date("2026-11-23"));
        assert_eq!(quick_range(10, monday, None).unwrap().0, monday);
        let leap = date("2028-02-29");
        assert_eq!(quick_range(9, leap, None).unwrap().0, date("2027-03-01"));
    }

    #[test]
    fn quick_ranges_cross_the_month_and_year_boundaries() {
        for (today, index, first) in [
            // #62: rolling ranges can begin before the first day of the month.
            ("2021-03-03", 3, "2021-02-25"),
            ("2021-03-03", 4, "2021-02-18"),
            ("2021-03-03", 6, "2021-02-01"),
            ("2021-03-03", 7, "2020-12-03"),
            // #72: on January 8, Last 7 Days stays in January, but longer ranges cross over.
            ("2021-01-08", 3, "2021-01-02"),
            ("2021-01-08", 4, "2020-12-26"),
            ("2021-01-08", 6, "2020-12-09"),
            ("2021-01-08", 7, "2020-10-10"),
            // #76: April 1, 2021 was a Thursday, and that week's Monday was in March.
            ("2021-04-01", 2, "2021-03-29"),
        ] {
            assert_eq!(
                quick_range(index, date(today), None),
                Some((date(first), date(today))),
                "{} on {today}",
                QUICK_RANGES[index],
            );
        }
    }

    #[test]
    fn yesterday_on_new_years_day_counts_only_december_31() {
        // #101: yesterday crosses into the previous year, with both ends on December 31.
        let today = date("2023-01-01");
        let (first, last) = quick_range(1, today, None).unwrap();
        assert_eq!((first, last), (date("2022-12-31"), date("2022-12-31")));

        let mut tree = Tree::new();
        let node = tree.insert_path(&["editor"]);
        tree.add_day(node, day("2022-12-30", 600, 100));
        tree.add_day(node, day("2022-12-31", 600, 200));
        tree.add_day(node, day("2023-01-01", 600, 300));
        let acc = accumulate(
            &tree,
            &Filter {
                first,
                last,
                ..everything()
            },
        );
        assert_eq!(acc.seconds(node), 200);
        assert_eq!(acc.days().keys().copied().collect::<Vec<_>>(), [first]);
    }

    #[test]
    fn the_stats_parent_skips_chains() {
        let (tree, [chrome, pr, _, code, main, _]) = sample();
        assert_eq!(stats_parent(&tree, pr), chrome);
        assert_eq!(stats_parent(&tree, main), tree.root());
        assert_eq!(stats_parent(&tree, code), tree.root());
        assert_eq!(stats_parent(&tree, tree.root()), tree.root());
    }
}
