//! Daily limits on nodes and tags: how much of each is used, and when one is reached.
//!
//! A limit is kept on what it is for ([`Node::daily_limit`](crate::Node::daily_limit)
//! and [`Tag::daily_limit`](crate::Tag::daily_limit)), in minutes per tracking day.

use std::collections::HashMap;

use crate::stats::{Accumulation, format_duration};
use crate::{Database, Date, NodeId};

/// The highest limit: a whole day.
pub const MAX_DAILY_LIMIT: u16 = 24 * 60;

/// What a limit is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    /// All time that counts for the tag in this slot, also where nodes inherit it.
    Tag(usize),
    /// The node's own time and that of everything below it.
    Node(NodeId),
}

/// A limit and how much of it a day has used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    pub target: Target,
    pub minutes: u16,
    pub used_seconds: u64,
}

impl Limit {
    fn seconds(self) -> u64 {
        u64::from(self.minutes) * 60
    }
}

/// All limits, those on tags first, with what `day` has used of them. Hidden nodes
/// count too.
pub fn limits(db: &Database, day: Date) -> Vec<Limit> {
    let tree = &db.tree;
    let tags = &db.settings.tags;
    let mut of_tags = vec![0u64; tags.len()];
    // Each with the place of the closest limit above it, whose time includes its own.
    let mut nodes: Vec<(Limit, Option<usize>)> = Vec::new();
    let mut stack = vec![(tree.root(), 0, None)];
    while let Some((id, inherited, mut closest)) = stack.pop() {
        let node = tree.node(id);
        let tag = if node.tag() == 0 {
            inherited
        } else {
            node.tag()
        };
        if node.daily_limit() > 0 {
            let limit = Limit {
                target: Target::Node(id),
                minutes: node.daily_limit(),
                used_seconds: 0,
            };
            nodes.push((limit, closest));
            closest = Some(nodes.len() - 1);
        }
        if let Some(day) = node.day(day) {
            let seconds = u64::from(day.active_seconds);
            if let Some(used) = of_tags.get_mut(tag) {
                *used += seconds;
            }
            if let Some(i) = closest {
                nodes[i].0.used_seconds += seconds;
            }
        }
        let children = node.children().iter().rev();
        stack.extend(children.map(|&child| (child, tag, closest)));
    }
    // A node comes after everything it is in, so this passes each time all the way up.
    for i in (0..nodes.len()).rev() {
        let (limit, above) = nodes[i];
        if let Some(above) = above {
            nodes[above].0.used_seconds += limit.used_seconds;
        }
    }
    let of_tags = tags.iter().zip(of_tags).enumerate();
    of_tags
        .filter(|(_, (tag, _))| tag.daily_limit > 0)
        .map(|(slot, (tag, used_seconds))| Limit {
            target: Target::Tag(slot),
            minutes: tag.daily_limit,
            used_seconds,
        })
        .chain(nodes.into_iter().map(|(limit, _)| limit))
        .collect()
}

/// How many limits are on what an export of a view holds: on the tags, which all come
/// along, and on the nodes that [`view_tree`](crate::stats::export::view_tree) keeps.
pub fn count_in_view(db: &Database, view: &Accumulation) -> usize {
    let tags = db.settings.tags.iter().filter(|tag| tag.daily_limit > 0);
    let nodes = db.tree.ids().filter(|&id| {
        let kept = id == db.tree.root() || view.seconds(id) > 0;
        kept && db.tree.node(id).daily_limit() > 0
    });
    tags.count() + nodes.count()
}

/// What a limit is called: the tag's name, or the node's path. Empty for a node that is
/// gone.
pub fn name(db: &Database, target: Target) -> String {
    match target {
        Target::Tag(slot) => {
            let tag = db.settings.tags.get(slot);
            format!("Tag {}", tag.map_or("", |tag| &tag.name))
        }
        Target::Node(id) if id == db.tree.root() => "Everything".to_owned(),
        Target::Node(id) if db.tree.get(id).is_none() => String::new(),
        Target::Node(id) => db.tree.path(id).join(" - "),
    }
}

/// The target again after other edits, by the [`name`] it had: removing a tag moves the
/// ones after it to other slots. `None` if it is gone.
pub fn find(db: &Database, target: Target, name: &str) -> Option<Target> {
    match target {
        Target::Node(id) => db.tree.get(id).map(|_| target),
        Target::Tag(slot) => {
            let slots = 0..db.settings.tags.len();
            std::iter::once(slot)
                .filter(|slot| slots.contains(slot))
                .chain(slots.clone())
                .map(Target::Tag)
                .find(|&tag| self::name(db, tag) == name)
        }
    }
}

/// The [`name`], cut to `max` characters.
pub fn short_name(db: &Database, target: Target, max: usize) -> String {
    let mut name = name(db, target);
    if let Some((end, _)) = name.char_indices().nth(max) {
        name.truncate(end);
        name.push('…');
    }
    name
}

/// The limit on `target` in minutes, or 0 without one.
pub fn minutes(db: &Database, target: Target) -> u16 {
    match target {
        Target::Tag(slot) => db.settings.tags.get(slot).map_or(0, |tag| tag.daily_limit),
        Target::Node(id) => db.tree.get(id).map_or(0, |node| node.daily_limit()),
    }
}

/// Sets a limit in minutes; 0 removes it. Returns whether that changed anything.
pub fn set(db: &mut Database, target: Target, minutes: u16) -> bool {
    let before = self::minutes(db, target);
    let limit = minutes.min(MAX_DAILY_LIMIT);
    match target {
        Target::Tag(slot) => {
            if let Some(tag) = db.settings.tags.get_mut(slot) {
                tag.daily_limit = limit;
            }
        }
        Target::Node(id) => {
            if db.tree.get(id).is_some() {
                db.tree.set_daily_limit(id, limit);
            }
        }
    }
    self::minutes(db, target) != before
}

/// Reads a limit as typed: minutes such as `90`, or hours and minutes such as `1:30`.
/// `None` if it is neither, or more than a day.
pub fn parse_minutes(text: &str) -> Option<u16> {
    let number = |text: &str| {
        let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| text.parse::<u16>().ok()).flatten()
    };
    let minutes = match text.trim().split_once(':') {
        Some((hours, minutes)) => {
            let minutes = number(minutes).filter(|&minutes| minutes < 60)?;
            number(hours)?.checked_mul(60)?.checked_add(minutes)?
        }
        None => number(text.trim())?,
    };
    (minutes <= MAX_DAILY_LIMIT).then_some(minutes)
}

/// The longest name in a notification, in characters.
const MAX_NAME: usize = 80;
/// The most text Windows shows in a notification, in UTF-16 units.
const MAX_ANNOUNCEMENT: usize = 255;

/// The notification about limits that were just reached: a line for each, or for as many
/// as fit.
pub fn announcement(db: &Database, reached: &[Limit]) -> String {
    let line = |limit: &Limit| {
        let name = short_name(db, limit.target, MAX_NAME);
        format!("{name}: {} today", format_duration(limit.used_seconds, 2))
    };
    let lines: Vec<String> = reached.iter().map(line).collect();
    let mut text = lines.join("\n");
    let mut shown = lines.len();
    while shown > 0 && text.encode_utf16().count() > MAX_ANNOUNCEMENT {
        shown -= 1;
        let rest = format!("and {} more", lines.len() - shown);
        text = [&lines[..shown], &[rest]].concat().join("\n");
    }
    text
}

/// Notices when recorded time reaches a limit, once per limit and day.
#[derive(Debug)]
pub struct Watch {
    day: Date,
    /// The limits already reached on that day, by their minutes.
    reached: HashMap<Target, u16>,
    /// How much more time no limit can be reached in. Until then there is no need to
    /// go through the tree.
    spare_seconds: u64,
}

impl Watch {
    /// Starts watching on `day`. The limits it has reached by now are old news: another
    /// run of the app announced them.
    pub fn new(db: &Database, day: Date) -> Watch {
        let mut watch = Watch {
            day,
            reached: HashMap::new(),
            spare_seconds: 0,
        };
        watch.check(db);
        watch
    }

    /// To be called when something other than recorded time may have changed: a limit,
    /// tags, or time that was edited.
    pub fn changed(&mut self) {
        self.spare_seconds = 0;
    }

    /// To be called after the tag in this slot was removed, which moves those after it.
    pub fn tag_removed(&mut self, slot: usize) {
        let reached = self.reached.drain();
        self.reached = reached
            .filter_map(|(target, minutes)| match target {
                Target::Tag(i) if i == slot => None,
                Target::Tag(i) if i > slot => Some((Target::Tag(i - 1), minutes)),
                _ => Some((target, minutes)),
            })
            .collect();
        self.changed();
    }

    /// To be called before time is recorded on `day`. That can be a day from before: the
    /// clock or the day start setting may have changed, or a sample from before midnight
    /// was held back. The limits it has reached by then are old news.
    pub fn start_day(&mut self, db: &Database, day: Date) {
        if self.day != day {
            *self = Watch::new(db, day);
        }
    }

    /// Returns the limits that `seconds` just recorded on the watched day reached.
    pub fn recorded(&mut self, db: &Database, seconds: u32) -> Vec<Limit> {
        self.spare_seconds = self.spare_seconds.saturating_sub(seconds.into());
        if self.spare_seconds > 0 {
            return Vec::new();
        }
        self.check(db)
    }

    fn check(&mut self, db: &Database) -> Vec<Limit> {
        let mut limits = limits(db, self.day);
        self.reached
            .retain(|target, _| limits.iter().any(|limit| limit.target == *target));
        self.spare_seconds = u64::MAX;
        limits.retain(
            |limit| match limit.seconds().checked_sub(limit.used_seconds) {
                None | Some(0) => {
                    self.reached.insert(limit.target, limit.minutes) != Some(limit.minutes)
                }
                Some(left) => {
                    self.spare_seconds = self.spare_seconds.min(left);
                    self.reached.remove(&limit.target);
                    false
                }
            },
        );
        limits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::tests::{date, day, everything};
    use crate::stats::{Filter, accumulate};

    const TODAY: &str = "2026-12-22";

    /// chrome (surfing) - docs (work), chrome - video, editor; 10 minutes each today and
    /// more on the day before.
    fn sample() -> (Database, [NodeId; 4]) {
        let mut db = Database::default();
        let docs = db.tree.insert_path(&["chrome", "docs"]);
        let video = db.tree.insert_path(&["chrome", "video"]);
        let editor = db.tree.insert_path(&["editor"]);
        let chrome = db.tree.find_path(&["chrome"]).unwrap();
        db.tree.set_tag(chrome, 3);
        db.tree.set_tag(docs, 1);
        for id in [docs, video, editor] {
            db.tree.add_day(id, day("2026-12-21", 0, 9000));
            db.tree.add_day(id, day(TODAY, 0, 600));
        }
        (db, [chrome, docs, video, editor])
    }

    #[test]
    fn a_view_has_the_limits_on_its_tags_and_nodes() {
        let (mut db, [chrome, docs, video, editor]) = sample();
        let root = db.tree.root();
        for id in [root, chrome, docs, video, editor] {
            set(&mut db, Target::Node(id), 60);
        }
        set(&mut db, Target::Tag(5), 60);
        let count = |text: &str| {
            let filter = Filter {
                text: text.into(),
                ..everything()
            };
            count_in_view(&db, &accumulate(&db.tree, &filter))
        };
        assert_eq!(count(""), 6);
        // docs, chrome above it, the root and the tag.
        assert_eq!(count("docs"), 4);
        assert_eq!(count("nothing has this name"), 2);
    }

    /// Records time the way the app does, and returns what it reached.
    fn record(
        watch: &mut Watch,
        db: &mut Database,
        id: NodeId,
        on: &str,
        seconds: u32,
    ) -> Vec<Target> {
        watch.start_day(db, date(on));
        db.tree.add_day(id, day(on, 0, seconds));
        let reached = watch.recorded(db, seconds);
        reached.iter().map(|l| l.target).collect()
    }

    #[test]
    fn limits_add_up_branches_and_effective_tags_of_one_day() {
        let (mut db, [chrome, docs, ..]) = sample();
        assert!(limits(&db, date(TODAY)).is_empty());
        let root = db.tree.root();
        for (target, minutes) in [
            (Target::Node(docs), 5),
            (Target::Node(chrome), 60),
            (Target::Node(root), 120),
            (Target::Tag(3), 30),
            (Target::Tag(0), 45),
        ] {
            assert!(set(&mut db, target, minutes));
            assert!(!set(&mut db, target, minutes));
        }
        let used = |day: &str| {
            let limits = limits(&db, date(day));
            let used = limits.iter().map(|l| (l.target, l.minutes, l.used_seconds));
            used.collect::<Vec<_>>()
        };
        assert_eq!(
            used(TODAY),
            [
                (Target::Tag(0), 45, 600),
                (Target::Tag(3), 30, 600),
                (Target::Node(root), 120, 1800),
                (Target::Node(chrome), 60, 1200),
                (Target::Node(docs), 5, 600),
            ]
        );
        assert!(used("2026-12-20").iter().all(|&(_, _, used)| used == 0));
        assert_eq!(name(&db, Target::Node(docs)), "chrome - docs");
        assert_eq!(name(&db, Target::Node(root)), "Everything");
        assert_eq!(name(&db, Target::Tag(3)), "Tag surfing");
        // Nothing to set on what is gone.
        db.tree.remove(docs);
        assert!(!set(&mut db, Target::Node(docs), 9));
        assert!(!set(&mut db, Target::Tag(99), 9));
    }

    #[test]
    fn a_limit_is_announced_once_a_day_when_time_reaches_it() {
        let (mut db, [chrome, _, video, editor]) = sample();
        set(&mut db, Target::Node(editor), 10);
        set(&mut db, Target::Node(chrome), 21);
        let mut watch = Watch::new(&db, date(TODAY));
        // The editor's was reached before this run started.
        assert!(record(&mut watch, &mut db, editor, TODAY, 5).is_empty());
        assert!(record(&mut watch, &mut db, video, TODAY, 54).is_empty());
        assert_eq!(watch.spare_seconds, 1);
        assert_eq!(
            record(&mut watch, &mut db, video, TODAY, 6),
            [Target::Node(chrome)]
        );
        assert!(record(&mut watch, &mut db, video, TODAY, 600).is_empty());

        // A higher limit is a new one.
        set(&mut db, Target::Node(chrome), 32);
        watch.changed();
        assert!(record(&mut watch, &mut db, video, TODAY, 5).is_empty());
        assert_eq!(
            record(&mut watch, &mut db, video, TODAY, 60),
            [Target::Node(chrome)]
        );
        // So is one set below what is already used.
        set(&mut db, Target::Tag(3), 1);
        watch.changed();
        assert_eq!(
            record(&mut watch, &mut db, editor, TODAY, 5),
            [Target::Tag(3)]
        );
        // The next day starts over.
        assert_eq!(
            record(&mut watch, &mut db, editor, "2026-12-23", 600),
            [Target::Node(editor)]
        );
        // Without limits there is nothing to look for.
        for target in [Target::Node(chrome), Target::Node(editor), Target::Tag(3)] {
            set(&mut db, target, 0);
        }
        watch.changed();
        assert!(record(&mut watch, &mut db, editor, "2026-12-23", 600).is_empty());
        assert_eq!(watch.spare_seconds, u64::MAX);
        assert!(watch.reached.is_empty());
    }

    #[test]
    fn going_back_to_a_day_does_not_announce_its_limits_again() {
        let (mut db, [_, _, video, editor]) = sample();
        set(&mut db, Target::Node(editor), 11);
        set(&mut db, Target::Node(video), 12);
        let mut watch = Watch::new(&db, date(TODAY));
        assert_eq!(
            record(&mut watch, &mut db, editor, TODAY, 60),
            [Target::Node(editor)]
        );
        assert!(record(&mut watch, &mut db, editor, "2026-12-23", 5).is_empty());
        // The day start moved, or the clock did.
        assert!(record(&mut watch, &mut db, editor, TODAY, 5).is_empty());
        // What that day hadn't reached still counts.
        assert_eq!(
            record(&mut watch, &mut db, video, TODAY, 120),
            [Target::Node(video)]
        );
    }

    #[test]
    fn removing_a_tag_keeps_what_was_announced_and_what_was_not() {
        // docs is work (1), the rest of chrome is surfing (3); 10 minutes each.
        let (mut db, [_, docs, _, editor]) = sample();
        db.tree.set_tag(editor, 5);
        set(&mut db, Target::Tag(5), 11);
        set(&mut db, Target::Tag(3), 20);
        let mut watch = Watch::new(&db, date(TODAY));
        assert_eq!(
            record(&mut watch, &mut db, editor, TODAY, 60),
            [Target::Tag(5)]
        );
        // Without its own tag docs counts as surfing too, which makes that 20 minutes.
        assert!(db.remove_tag(1));
        watch.tag_removed(1);
        assert_eq!(db.tree.effective_tag(docs), 2);
        assert_eq!(
            record(&mut watch, &mut db, editor, TODAY, 5),
            [Target::Tag(2)]
        );
        assert!(record(&mut watch, &mut db, editor, TODAY, 5).is_empty());
        // The limit of a removed tag isn't mistaken for that of the tag after it.
        set(&mut db, Target::Tag(5), 11);
        assert!(db.remove_tag(4));
        watch.tag_removed(4);
        db.tree.set_tag(editor, 4);
        assert_eq!(
            record(&mut watch, &mut db, editor, TODAY, 5),
            [Target::Tag(4)]
        );
    }

    #[test]
    fn limits_follow_their_nodes() {
        let (mut db, [chrome, docs, video, editor]) = sample();
        db.tree.set_daily_limit(docs, 5);
        db.tree.set_daily_limit(video, 7);
        db.tree.set_daily_limit(chrome, 9);
        // Too short to keep, but for its limit.
        assert_eq!(db.tree.cull(100_000).nodes_removed, 1);
        assert_eq!(
            db.tree.node(docs).day(date(TODAY)).unwrap().active_seconds,
            600
        );
        assert!(db.tree.get(editor).is_none());
        // The target of a merge keeps its own, or gets the other one's.
        let old = db.tree.insert_path(&["old"]);
        db.tree.clear_changes();
        db.tree.merge_into(video, docs).unwrap();
        assert_eq!(db.tree.node(docs).daily_limit(), 5);
        db.tree.merge_into(docs, old).unwrap();
        assert_eq!(db.tree.node(old).daily_limit(), 5);
        assert!(db.tree.changes().nodes().any(|id| id == old));

        // Another database's limits stay there.
        let mut ours = Database::default();
        db.settings.tags[2].name = "theirs".into();
        db.settings.tags[2].daily_limit = 30;
        ours.merge_in(&db);
        assert!(limits(&ours, date(TODAY)).is_empty());
        assert!(ours.settings.tags.iter().any(|tag| tag.name == "theirs"));
    }

    #[test]
    fn targets_are_found_again_after_edits() {
        let (mut db, [_, docs, ..]) = sample();
        let surfing = name(&db, Target::Tag(3));
        let path = name(&db, Target::Node(docs));
        let find = |db: &Database, target, name: &str| super::find(db, target, name);
        assert_eq!(find(&db, Target::Tag(3), &surfing), Some(Target::Tag(3)));
        assert_eq!(
            find(&db, Target::Node(docs), &path),
            Some(Target::Node(docs))
        );
        assert!(db.remove_tag(1));
        assert_eq!(find(&db, Target::Tag(3), &surfing), Some(Target::Tag(2)));
        assert!(db.remove_tag(2));
        assert_eq!(find(&db, Target::Tag(3), &surfing), None);
        db.tree.remove(docs);
        assert_eq!(find(&db, Target::Node(docs), &path), None);
        // Asking for the name of what is gone is no reason to stop the app.
        assert_eq!(name(&db, Target::Node(docs)), "");
    }

    #[test]
    fn an_announcement_says_how_many_limits_did_not_fit() {
        let mut db = Database::default();
        let reached: Vec<Limit> = (0..6)
            .map(|i| Limit {
                target: Target::Node(db.tree.insert_path(&[format!("{i}{}", "𝄞".repeat(90))])),
                minutes: 5,
                used_seconds: 300,
            })
            .collect();
        let units = |text: &str| text.encode_utf16().count();
        for count in 1..=reached.len() {
            let text = announcement(&db, &reached[..count]);
            assert!(units(&text) <= MAX_ANNOUNCEMENT, "{count}");
            let last = text.lines().last().unwrap();
            assert_eq!(text.lines().count(), count.min(2));
            if count > 1 {
                assert_eq!(last, format!("and {} more", count - 1));
            }
        }
    }

    #[test]
    fn minutes_and_announcements_read_naturally() {
        assert_eq!(parse_minutes(" 90 "), Some(90));
        assert_eq!(parse_minutes("1:05"), Some(65));
        assert_eq!(parse_minutes("24:00"), Some(1440));
        assert_eq!(parse_minutes("0"), Some(0));
        for bad in [
            "", "-5", "+5", "1441", "24:01", "1:60", "1:", "x", "99999", "2000:00",
        ] {
            assert_eq!(parse_minutes(bad), None, "{bad}");
        }

        let (mut db, [_, docs, ..]) = sample();
        let long = db.tree.insert_path(&["é".repeat(100)]);
        let reached = [Target::Node(docs), Target::Node(long)].map(|target| Limit {
            target,
            minutes: 5,
            used_seconds: 303,
        });
        assert_eq!(
            announcement(&db, &reached),
            format!(
                "chrome - docs: 0:05:03 today\n{}…: 0:05:03 today",
                "é".repeat(MAX_NAME)
            )
        );
    }
}
