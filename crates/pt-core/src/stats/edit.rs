//! What the statistics window's Edit menu does to the tree. Each operation takes the
//! nodes the selected rows stand for (see [`super::Row::node`]) and records its changes
//! in the tree, so the next save writes them.

use super::{Filter, counted};
use std::collections::HashSet;

use crate::{Date, NodeId, Tree};

/// Gives each node `tag`. Returns whether any node changed.
pub fn apply_tag(tree: &mut Tree, nodes: &[NodeId], tag: usize) -> bool {
    let mut changed = false;
    for &id in nodes {
        if tree.node(id).tag() != tag {
            tree.set_tag(id, tag);
            changed = true;
        }
    }
    changed
}

/// The most Manual Override scales time by, in percent.
pub const MAX_SCALE_PERCENT: u32 = 10_000;

/// Whether any of the nodes has time of its own, which is all Manual Override scales.
pub fn has_own_time(tree: &Tree, nodes: &[NodeId]) -> bool {
    nodes.iter().any(|&id| !tree.node(id).days().is_empty())
}

/// What Manual Override makes of the text typed into it: a whole percentage from 0 to
/// [`MAX_SCALE_PERCENT`].
///
/// The C++ app reads the text with `atoi`, so anything that isn't a number scales the
/// time down to nothing; here it scales nothing.
pub fn parse_scale_percent(text: &str) -> Option<u32> {
    text.trim().parse().ok().filter(|&p| p <= MAX_SCALE_PERCENT)
}

/// Scales the active seconds on each node's own day records by `percent`, rounding down,
/// as the C++ `node::changetime` does. Nothing below the nodes changes, and neither do
/// semi-idle seconds or input counts.
pub fn scale_time(tree: &mut Tree, nodes: &[NodeId], percent: u32) -> bool {
    if percent > MAX_SCALE_PERCENT {
        return false;
    }
    let factor = f64::from(percent) / 100.0;
    let mut changed = false;
    for &id in nodes {
        if tree.node(id).days().is_empty() {
            continue;
        }
        // Float to int casts saturate, so 100 times a big count stays at the maximum.
        tree.update_days(id, |day| {
            day.active_seconds = (f64::from(day.active_seconds) * factor) as u32;
        });
        changed = true;
    }
    changed
}

/// Scales active seconds in the selected branches in the view, on inclusive dates. Does
/// nothing if the view only shows some hours: a day record holds a whole day.
pub fn scale_time_in_range(
    tree: &mut Tree,
    nodes: &[NodeId],
    filter: &Filter,
    percent: u32,
) -> bool {
    if percent > MAX_SCALE_PERCENT || percent == 100 || !whole_days(filter) {
        return false;
    }
    let range = filter.first..=filter.last;
    let mut changed = false;
    for id in selected_branches(tree, nodes, filter) {
        changed |= tree.scale_days(id, &range, percent);
    }
    changed
}

/// Removes day records in the selected branches in the view, on inclusive dates. Does
/// nothing if the view only shows some hours.
pub fn delete_time_in_range(tree: &mut Tree, nodes: &[NodeId], filter: &Filter) -> bool {
    if !whole_days(filter) {
        return false;
    }
    let range = filter.first..=filter.last;
    let mut changed = false;
    for id in selected_branches(tree, nodes, filter) {
        changed |= tree.remove_days(id, &range);
    }
    changed
}

/// Whether the filter shows any days, and all of each.
fn whole_days(filter: &Filter) -> bool {
    filter.first <= filter.last && filter.hours.is_none()
}

/// Visit overlapping selections once. Keep only nodes whose days counted in the view.
fn selected_branches(tree: &Tree, nodes: &[NodeId], filter: &Filter) -> HashSet<NodeId> {
    let mut picked = HashSet::new();
    let mut pending = nodes.to_vec();
    while let Some(id) = pending.pop() {
        if let Some(node) = tree.get(id).filter(|_| picked.insert(id)) {
            pending.extend_from_slice(node.children());
        }
    }
    let matches = counted(tree, filter).counts;
    picked.retain(|id| matches[id.index()]);
    picked
}

/// Hides each node but the root.
pub fn hide(tree: &mut Tree, nodes: &[NodeId]) -> bool {
    let root = tree.root();
    let mut changed = false;
    for &id in nodes {
        if id != root && !tree.node(id).is_hidden() {
            tree.set_hidden(id, true);
            changed = true;
        }
    }
    changed
}

/// Shows each node again, and everything hidden below it.
pub fn unhide(tree: &mut Tree, nodes: &[NodeId]) -> bool {
    let mut hidden = Vec::new();
    for &id in nodes {
        hidden.extend(tree.descendants(id).filter(|&n| tree.node(n).is_hidden()));
    }
    let changed = !hidden.is_empty();
    for id in hidden {
        tree.set_hidden(id, false);
    }
    changed
}

/// The top of the chain of only children that `id` is at the end of: the node whose
/// parent has other children (or the root), as the C++ `node::firstinchain` finds it.
/// Merging works on whole chains.
pub fn chain_head(tree: &Tree, id: NodeId) -> NodeId {
    let mut n = id;
    while let Some(p) = tree.node(n).parent() {
        if tree.node(p).children().len() != 1 {
            break;
        }
        n = p;
    }
    n
}

/// Like [`chain_head`], but stopping below a parent with time of its own, which gets a
/// row of its own (`node::firstinviewchain`). This is where the row `id` is on starts.
pub fn row_head(tree: &Tree, id: NodeId) -> NodeId {
    let mut n = id;
    while let Some(p) = tree.node(n).parent() {
        let parent = tree.node(p);
        if parent.children().len() != 1 || !parent.days().is_empty() {
            break;
        }
        n = p;
    }
    n
}

/// Merges the siblings whose name contains this node's name into it, after going up to
/// the head of its chain like the C++ app does. Names are compared case-sensitively.
/// Returns how many siblings were merged.
pub fn merge_substring_siblings(tree: &mut Tree, id: NodeId) -> usize {
    let head = chain_head(tree, id);
    let Some(parent) = tree.node(head).parent() else {
        return 0;
    };
    let name = tree.node(head).name();
    let siblings: Vec<NodeId> = tree
        .node(parent)
        .children()
        .iter()
        .copied()
        .filter(|&s| s != head && tree.node(s).name().contains(name))
        .collect();
    siblings
        .into_iter()
        .filter(|&s| tree.merge_into(s, head).is_ok())
        .count()
}

/// The day and minute of the most recent thing recorded on the node or anything below
/// it.
pub fn last_activity(tree: &Tree, id: NodeId) -> Option<(Date, u16)> {
    tree.descendants(id)
        .flat_map(|n| tree.node(n).days().iter().map(|d| (d.date, d.first_minute)))
        .max()
}

/// What [`merge_nodes`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Merged {
    /// The node the others went into.
    pub target: NodeId,
    pub merged: usize,
}

/// Merges the chains the nodes are on into the one most recently added to, which is the
/// name the app or site goes under now (C++ `mergeselection`). The root never takes
/// part, nor does a node above the target, and a node inside another one being merged
/// comes along with it. Returns `None`, changing nothing, unless there are at least two
/// chains.
pub fn merge_nodes(tree: &mut Tree, nodes: &[NodeId]) -> Option<Merged> {
    let mut heads: Vec<NodeId> = Vec::new();
    for &id in nodes {
        let head = chain_head(tree, id);
        if tree.node(head).parent().is_some() && !heads.contains(&head) {
            heads.push(head);
        }
    }
    if heads.len() < 2 {
        return None;
    }
    // The first of equally recent ones wins.
    let mut target = heads[0];
    let mut recent = last_activity(tree, target);
    for &head in &heads[1..] {
        let t = last_activity(tree, head);
        if t > recent {
            (target, recent) = (head, t);
        }
    }
    let mergeable = |o: NodeId| o != target && !tree.is_within(target, o);
    let picked: Vec<NodeId> = heads
        .iter()
        .copied()
        .filter(|&o| mergeable(o))
        .filter(|&o| {
            !heads
                .iter()
                .any(|&other| other != o && mergeable(other) && tree.is_within(o, other))
        })
        .collect();
    let merged = picked
        .into_iter()
        .filter(|&o| tree.merge_into(o, target).is_ok())
        .count();
    Some(Merged { target, merged })
}

/// The nodes deleting the rows `nodes` are on takes out: where each row starts, leaving
/// out the root and anything below another one (`getselectedviewchains`).
pub fn deletion(tree: &Tree, nodes: &[NodeId]) -> Vec<NodeId> {
    let mut heads: Vec<NodeId> = Vec::new();
    for &id in nodes {
        let head = row_head(tree, id);
        if tree.node(head).parent().is_some() && !heads.contains(&head) {
            heads.push(head);
        }
    }
    heads
        .iter()
        .copied()
        .filter(|&h| {
            !heads
                .iter()
                .any(|&other| other != h && tree.is_within(h, other))
        })
        .collect()
}

/// Removes each node and everything below it, with all its time, on every date.
pub fn delete(tree: &mut Tree, nodes: &[NodeId]) -> usize {
    nodes.iter().filter(|&&id| tree.remove(id)).count()
}

/// What Delete Nodes asks before it deletes `count` nodes.
pub fn deletion_question(count: usize) -> String {
    let (s, them) = if count == 1 {
        ("", "it")
    } else {
        ("s", "them")
    };
    format!(
        "Delete {count} selected node{s}, everything below {them}, and all the time recorded \
         on any of it?\r\n\r\nThis covers every date rather than just the range in view, and \
         cannot be undone."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::tests::{date, day};

    #[test]
    fn tags_and_hiding_record_their_changes() {
        let mut tree = Tree::new();
        let a = tree.insert_path(&["a", "x"]);
        let b = tree.insert_path(&["b"]);
        tree.clear_changes();
        assert!(apply_tag(&mut tree, &[a, b], 4));
        assert!(!apply_tag(&mut tree, &[a, b], 4));
        assert_eq!(tree.changes().nodes().len(), 2);
        let root = tree.root();
        assert!(hide(&mut tree, &[root, a]));
        assert!(!tree.node(root).is_hidden());
        assert!(tree.node(a).is_hidden());
        let parent = tree.find_path(&["a"]).unwrap();
        tree.set_hidden(parent, true);
        assert!(unhide(&mut tree, &[root]));
        assert!(!tree.node(a).is_hidden() && !tree.node(parent).is_hidden());
        assert!(!unhide(&mut tree, &[root]));
    }

    #[test]
    fn scaling_changes_only_active_seconds_on_the_nodes_own_days() {
        let mut tree = Tree::new();
        let leaf = tree.insert_path(&["a", "x"]);
        let parent = tree.find_path(&["a"]).unwrap();
        tree.add_day(leaf, day("2026-12-01", 0, 1000));
        tree.add_day(leaf, day("2026-12-02", 0, 333));
        tree.clear_changes();
        assert!(!has_own_time(&tree, &[parent]));
        assert!(!scale_time(&mut tree, &[parent], 50));
        assert!(has_own_time(&tree, &[parent, leaf]));
        assert!(scale_time(&mut tree, &[leaf], 50));
        let days = tree.node(leaf).days();
        assert_eq!((days[0].active_seconds, days[1].active_seconds), (500, 166));
        assert_eq!(days[0].semi_idle_seconds, 100, "semi-idle stays");
        assert_eq!(tree.changes().days().len(), 2);
        assert!(!scale_time(&mut tree, &[leaf], 10_001));
        assert!(scale_time(&mut tree, &[leaf], 0));
        assert_eq!(tree.node(leaf).days()[0].active_seconds, 0);

        assert_eq!(parse_scale_percent(" 250 "), Some(250));
        assert_eq!(parse_scale_percent("10000"), Some(10_000));
        assert_eq!(parse_scale_percent("10001"), None);
        assert_eq!(parse_scale_percent("abc"), None);
        assert_eq!(parse_scale_percent("-5"), None);
    }

    #[test]
    fn date_edits_apply_once_to_overlapping_branches_and_keep_other_days() {
        let mut tree = Tree::new();
        let parent = tree.insert_path(&["a"]);
        let leaf = tree.insert_path(&["a", "x"]);
        let other = tree.insert_path(&["b"]);
        let before = date("2026-12-01");
        let first = date("2026-12-02");
        let last = date("2026-12-03");
        let after = date("2026-12-04");
        for id in [parent, leaf, other] {
            for d in [before, first, last, after] {
                tree.add_day(id, day(&d.to_string(), 0, 600));
            }
        }
        tree.set_tag(leaf, 8);
        tree.clear_changes();
        let selected = [leaf, parent, leaf];
        let filter = Filter {
            first,
            last,
            ..Filter::default()
        };
        assert!(!scale_time_in_range(&mut tree, &selected, &filter, 100));
        assert!(scale_time_in_range(&mut tree, &selected, &filter, 50));
        assert_eq!(tree.changes().days().len(), 4);
        for id in [parent, leaf] {
            assert_eq!(tree.node(id).day(first).unwrap().active_seconds, 300);
            assert_eq!(tree.node(id).day(last).unwrap().active_seconds, 300);
            assert_eq!(tree.node(id).day(first).unwrap().semi_idle_seconds, 60);
        }
        let inverted = Filter {
            first: last,
            last: first,
            ..Filter::default()
        };
        assert!(!delete_time_in_range(&mut tree, &selected, &inverted));
        // Records hold whole days, so a view of some hours can't change them.
        let morning = crate::stats::timeline::Hours::new(0, 720).unwrap();
        let some_hours = Filter {
            hours: Some(crate::stats::timeline::TimeInHours::unknown(morning).into()),
            ..filter.clone()
        };
        assert!(!scale_time_in_range(&mut tree, &selected, &some_hours, 50));
        assert!(!delete_time_in_range(&mut tree, &selected, &some_hours));
        assert!(delete_time_in_range(&mut tree, &selected, &filter));
        assert_eq!(tree.changes().days().len(), 0);
        assert_eq!(tree.changes().removed_days().len(), 4);
        for id in [parent, leaf] {
            let days = tree.node(id).days();
            assert_eq!(days.len(), 2);
            assert_eq!((days[0].date, days[0].active_seconds), (before, 600));
            assert_eq!((days[1].date, days[1].active_seconds), (after, 600));
        }
        assert_eq!(tree.node(leaf).tag(), 8);
        assert_eq!(tree.node(other).days().len(), 4);
    }

    #[test]
    fn date_edits_respect_the_view_filters_even_with_root_selected() {
        let mut tree = Tree::new();
        let root = tree.root();
        let program = tree.insert_path(&["a"]);
        let visible = tree.insert_path(&["a", "visible"]);
        let hidden = tree.insert_path(&["a", "hidden"]);
        let other = tree.insert_path(&["b"]);
        let today = date("2026-12-01");
        for id in [visible, hidden, other] {
            tree.add_day(id, day("2026-12-01", 0, 90));
        }
        tree.set_hidden(hidden, true);
        let filter = Filter {
            program: Some(program),
            exclude_hidden: true,
            ..Filter::default()
        };
        assert!(scale_time_in_range(&mut tree, &[root], &filter, 70));
        assert_eq!(tree.node(visible).day(today).unwrap().active_seconds, 63);
        assert!(delete_time_in_range(&mut tree, &[root], &filter));
        assert!(tree.node(visible).day(today).is_none());
        for id in [hidden, other] {
            assert_eq!(tree.node(id).day(today).unwrap().active_seconds, 90);
        }
    }

    #[test]
    fn chains_and_rows_start_where_the_cpp_app_says() {
        let mut tree = Tree::new();
        let pr = tree.insert_path(&["chrome", "github.com", "PR"]);
        tree.insert_path(&["chrome", "news"]);
        let github = tree.find_path(&["chrome", "github.com"]).unwrap();
        let chrome = tree.find_path(&["chrome"]).unwrap();
        assert_eq!(chain_head(&tree, pr), github);
        assert_eq!(row_head(&tree, pr), github);
        // The root has chrome as its only child, so the chain goes all the way up.
        assert_eq!(chain_head(&tree, chrome), tree.root());
        assert_eq!(row_head(&tree, chrome), tree.root());
        // github.com with time of its own gets a row of its own; PR's starts below it.
        tree.add_day(github, day("2026-12-01", 0, 10));
        assert_eq!(chain_head(&tree, pr), github);
        assert_eq!(row_head(&tree, pr), pr);
    }

    #[test]
    fn substring_siblings_merge_into_the_chain_head() {
        let mut tree = Tree::new();
        let leaf = tree.insert_path(&["app", "Doc", "x"]);
        let longer = tree.insert_path(&["app", "Doc (2)"]);
        let other = tree.insert_path(&["app", "doc lower"]);
        tree.add_day(longer, day("2026-12-01", 0, 60));
        let doc = tree.find_path(&["app", "Doc"]).unwrap();
        assert_eq!(merge_substring_siblings(&mut tree, leaf), 1);
        assert!(tree.get(longer).is_none());
        assert!(tree.get(other).is_some(), "the match is case-sensitive");
        assert_eq!(tree.node(doc).days()[0].active_seconds, 60);
        let root = tree.root();
        assert_eq!(merge_substring_siblings(&mut tree, root), 0);
    }

    #[test]
    fn nodes_merge_into_the_most_recently_used() {
        let mut tree = Tree::new();
        let old = tree.insert_path(&["Old Name", "a"]);
        let new = tree.insert_path(&["New Name", "a"]);
        let third = tree.insert_path(&["Third"]);
        tree.add_day(old, day("2026-12-01", 600, 100));
        tree.add_day(new, day("2026-12-03", 10, 50));
        tree.add_day(third, day("2026-12-03", 5, 25));
        let old_head = tree.find_path(&["Old Name"]).unwrap();
        let new_head = tree.find_path(&["New Name"]).unwrap();
        assert_eq!(
            last_activity(&tree, old_head),
            Some((date("2026-12-01"), 600))
        );
        assert_eq!(merge_nodes(&mut tree, &[old]), None);
        let root = tree.root();
        assert_eq!(merge_nodes(&mut tree, &[old, root]), None);
        let merged = merge_nodes(&mut tree, &[old, new, third]).unwrap();
        assert_eq!(
            merged,
            Merged {
                target: new_head,
                merged: 2
            }
        );
        let a = tree.find_path(&["New Name", "a"]).unwrap();
        assert_eq!(tree.node(a).days().len(), 2);
        assert_eq!(tree.node(new_head).days()[0].active_seconds, 25);
        assert!(tree.get(old_head).is_none() && tree.get(third).is_none());
    }

    #[test]
    fn merging_skips_ancestors_of_the_target_and_brings_descendants_along() {
        let mut tree = Tree::new();
        let inner = tree.insert_path(&["p", "inner"]);
        tree.insert_path(&["p", "other"]);
        let sibling = tree.insert_path(&["q"]);
        tree.insert_path(&["r"]);
        let p = tree.find_path(&["p"]).unwrap();
        tree.add_day(inner, day("2026-12-05", 0, 10));
        tree.add_day(sibling, day("2026-12-01", 0, 10));
        // inner and p are equally recent, and inner comes first, so it is the target and
        // p above it stays where it is.
        let merged = merge_nodes(&mut tree, &[inner, p, sibling]).unwrap();
        assert_eq!(
            merged,
            Merged {
                target: inner,
                merged: 1
            }
        );
        assert!(tree.get(p).is_some());

        let mut tree = Tree::new();
        let target = tree.insert_path(&["t"]);
        let x = tree.insert_path(&["x", "y"]);
        tree.insert_path(&["x", "z"]);
        tree.add_day(target, day("2026-12-05", 0, 10));
        let parent = tree.find_path(&["x"]).unwrap();
        let merged = merge_nodes(&mut tree, &[target, parent, x]).unwrap();
        assert_eq!(merged.merged, 1, "y comes along inside x");
        assert!(tree.find_path(&["t", "y"]).is_some());
    }

    #[test]
    fn deletion_takes_rows_and_drops_covered_ones() {
        let mut tree = Tree::new();
        let pr = tree.insert_path(&["chrome", "github.com", "PR"]);
        let news = tree.insert_path(&["chrome", "news"]);
        let code = tree.insert_path(&["code"]);
        let chrome = tree.find_path(&["chrome"]).unwrap();
        let github = tree.find_path(&["chrome", "github.com"]).unwrap();
        let root = tree.root();
        assert_eq!(deletion(&tree, &[pr, pr, root]), [github]);
        assert_eq!(deletion(&tree, &[pr, chrome, news, code]), [chrome, code]);
        let doomed = deletion(&tree, &[pr, code]);
        tree.clear_changes();
        assert_eq!(delete(&mut tree, &doomed), 2);
        assert!(tree.get(pr).is_none() && tree.get(github).is_none());
        assert_eq!(tree.changes().removed_nodes().len(), 3);
        assert_eq!(tree.node(chrome).children(), [news]);
        assert!(deletion_question(1).starts_with("Delete 1 selected node, everything below it,"));
        assert!(
            deletion_question(3).starts_with("Delete 3 selected nodes, everything below them,")
        );
    }
}
