//! The tree change the C++ app makes every time it loads a database.

use std::mem;

use crate::{Day, Node};

/// Folds short leaf days into their parents, exactly as the C++ `node::load()` does
/// while it reads a file:
///
/// * Children are handled before their parent, in order.
/// * A node left without children (a leaf) moves each day with fewer than `threshold`
///   active seconds to its parent: into the parent's first record for the same day,
///   or onto the end of the parent's day list if it has none.
/// * A leaf left without any days is deleted. Its parent may become a leaf through
///   that and gets the same treatment in the same pass.
/// * The root is never culled.
///
/// `threshold` is the [`crate::pref::CULL`] preference. The C++ code compares it with
/// an unsigned day total, so a negative value culls every leaf day; this does the same.
///
/// Culling keeps every second and counter, only moving them up the tree, and running
/// it twice changes nothing the second time.
pub fn apply_load_culling(root: &mut Node, threshold: i32) {
    let threshold = threshold as u32;

    struct Frame {
        node: Node,
        pending: std::vec::IntoIter<Node>,
        kept: Vec<Node>,
    }
    let frame = |mut node: Node| {
        let children = mem::take(&mut node.children);
        let kept = Vec::with_capacity(children.len());
        Frame {
            node,
            pending: children.into_iter(),
            kept,
        }
    };

    let mut stack = vec![frame(mem::take(root))];
    loop {
        let top = stack.last_mut().expect("the stack holds at least the root");
        if let Some(child) = top.pending.next() {
            stack.push(frame(child));
            continue;
        }
        let Frame { mut node, kept, .. } = stack.pop().expect("checked above");
        node.children = kept;
        let Some(parent) = stack.last_mut() else {
            *root = node;
            return;
        };
        if node.children.is_empty() {
            let (short, long): (Vec<Day>, Vec<Day>) =
                node.days.iter().partition(|d| d.active_seconds < threshold);
            for day in &short {
                match parent.node.days.iter_mut().find(|p| p.day == day.day) {
                    Some(same_day) => same_day.accumulate(day),
                    None => parent.node.days.push(*day),
                }
            }
            node.days = long;
            if node.days.is_empty() {
                continue;
            }
        }
        parent.kept.push(node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DayStamp, TreeStats};

    fn day(stamp: u16, secs: u32) -> Day {
        Day {
            day: DayStamp(stamp),
            active_seconds: secs,
            keys: secs as i32,
            ..Day::default()
        }
    }

    fn node(name: &str, days: Vec<Day>, children: Vec<Node>) -> Node {
        Node {
            days,
            children,
            ..Node::new(name)
        }
    }

    #[test]
    fn moves_short_leaf_days_up_and_merges_same_days() {
        let mut root = node(
            "root",
            vec![],
            vec![node(
                "app",
                vec![day(1, 50)],
                vec![
                    node("a", vec![day(1, 100), day(2, 400)], vec![]),
                    node("b", vec![day(3, 10)], vec![]),
                ],
            )],
        );
        apply_load_culling(&mut root, 300);
        let app = &root.children[0];
        // Day 1 merged into the existing record, day 3 appended; "b" lost all its days.
        assert_eq!(app.days, vec![day(1, 150), day(3, 10)]);
        assert_eq!(app.children.len(), 1);
        assert_eq!(app.children[0].days, vec![day(2, 400)]);
    }

    #[test]
    fn cascades_up_through_parents_left_without_children() {
        // site -> title -> suffix: once the suffix is gone, the title is a leaf, and so on.
        let mut root = node(
            "root",
            vec![],
            vec![node(
                "browser",
                vec![],
                vec![
                    node(
                        "site",
                        vec![],
                        vec![node(
                            "title",
                            vec![],
                            vec![node("suffix", vec![day(7, 60)], vec![])],
                        )],
                    ),
                    node("other", vec![day(7, 900)], vec![]),
                ],
            )],
        );
        apply_load_culling(&mut root, 300);
        let browser = &root.children[0];
        assert_eq!(browser.days, vec![day(7, 60)]);
        assert_eq!(browser.children.len(), 1);
        assert_eq!(browser.children[0].name, b"other");
    }

    #[test]
    fn a_parent_that_collects_enough_time_survives() {
        let mut root = node(
            "root",
            vec![],
            vec![node(
                "app",
                vec![],
                vec![node(
                    "title",
                    vec![day(5, 250)],
                    vec![node("leaf", vec![day(5, 100)], vec![])],
                )],
            )],
        );
        apply_load_culling(&mut root, 300);
        let title = &root.children[0].children[0];
        assert!(title.children.is_empty());
        assert_eq!(title.days, vec![day(5, 350)]);
    }

    #[test]
    fn never_culls_the_root_and_drops_empty_leaves() {
        let mut root = node(
            "root",
            vec![],
            vec![
                node("empty", vec![], vec![]),
                node("short", vec![day(1, 1)], vec![]),
            ],
        );
        apply_load_culling(&mut root, 300);
        assert!(root.children.is_empty());
        assert_eq!(root.days, vec![day(1, 1)]);

        let mut lone_root = node("root", vec![day(1, 1)], vec![]);
        apply_load_culling(&mut lone_root, 300);
        assert_eq!(lone_root.days, vec![day(1, 1)]);
    }

    #[test]
    fn negative_threshold_culls_every_leaf_day_like_the_unsigned_compare() {
        let mut root = node(
            "root",
            vec![],
            vec![node("big", vec![day(1, 100_000)], vec![])],
        );
        apply_load_culling(&mut root, -1);
        assert!(root.children.is_empty());
        assert_eq!(root.days, vec![day(1, 100_000)]);
    }

    #[test]
    fn keeps_totals_and_is_idempotent() {
        let mut root = node(
            "root",
            vec![],
            (0..20)
                .map(|i| {
                    node(
                        &format!("app{i}"),
                        vec![day(1, i * 7)],
                        (0..5)
                            .map(|j| {
                                node(
                                    &format!("t{j}"),
                                    vec![day(j as u16, i * 40 + j * 3)],
                                    vec![],
                                )
                            })
                            .collect(),
                    )
                })
                .collect(),
        );
        let before = TreeStats::of(&root);
        apply_load_culling(&mut root, 300);
        let after = TreeStats::of(&root);
        assert_eq!(before.total_active_seconds, after.total_active_seconds);
        assert!(after.nodes < before.nodes);
        let once = root.clone();
        apply_load_culling(&mut root, 300);
        assert_eq!(root, once);
    }
}
