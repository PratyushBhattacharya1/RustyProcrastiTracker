//! The tray menu's two "(view)" exports, which take what the statistics window last
//! showed: the statistics as an HTML report (C++ `exporthtml`), and the database cut
//! down to the view (C++ `save(true, ...)`).
//!
//! Differences from the C++ app, all deliberate:
//!
//! * Names are escaped, so a window title with `<` or `&` in it can't break the report
//!   or put markup in it.
//! * Hidden nodes leave no trace in the report. The C++ app prints a hidden child's
//!   time with an empty name beside it.
//! * A node whose only child has no time in the view still gets its numbers. The C++
//!   app prints just its name.
//! * The report is built without recursion, so no tree is too deep for it.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::{
    Accumulation, Filter, counted, days_in_view, format_duration, format_stats, stats_parent,
};
use crate::{Interval, NodeId, Tree};

/// The statistics in `acc` as an HTML page: each node's name and numbers, with a table
/// of its children by time below it. A chain of nodes with one child each is one line.
pub fn html(tree: &Tree, acc: &Accumulation) -> String {
    enum Step {
        Node(NodeId),
        Text(String),
    }
    let mut out = String::from(
        "<!DOCTYPE html><HTML><HEAD><meta charset=\"utf-8\"/>\
         <TITLE>Procrastitracker export</TITLE></HEAD><BODY>",
    );
    let mut steps = vec![Step::Node(tree.root())];
    while let Some(step) = steps.pop() {
        let id = match step {
            Step::Text(text) => {
                out.push_str(&text);
                continue;
            }
            Step::Node(id) => id,
        };
        let node = tree.node(id);
        if node.is_hidden() {
            continue;
        }
        escape_into(&mut out, node.name());
        let mut shown: Vec<NodeId> = node
            .children()
            .iter()
            .copied()
            .filter(|&c| !tree.node(c).is_hidden() && acc.seconds(c) > 0)
            .collect();
        if let ([only], 1) = (shown.as_slice(), node.children().len()) {
            out.push_str(" - ");
            steps.push(Step::Node(*only));
            continue;
        }
        let parent = acc.seconds(stats_parent(tree, id));
        let _ = write!(
            out,
            "<font size=-2> - {}</font>",
            format_stats(&acc.totals(id), parent)
        );
        if shown.is_empty() {
            continue;
        }
        // Stable, so equal times stay in name order.
        shown.sort_by_key(|&c| std::cmp::Reverse(acc.seconds(c)));
        out.push_str("<table border=0 cellspacing=0 cellpadding=3>\n");
        steps.push(Step::Text("</table>\n".into()));
        for &child in shown.iter().rev() {
            steps.push(Step::Text("</td></tr>\n".into()));
            steps.push(Step::Node(child));
            steps.push(Step::Text(format!(
                "<tr><td align=right valign=top><strong>{}</strong></td><td>",
                format_duration(acc.seconds(child), 0)
            )));
        }
    }
    out.push_str("</BODY></HTML>");
    out
}

fn escape_into(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

/// A copy of the tree holding only what the view counts: the nodes with time in `acc`
/// (and the root), each with the day records the filter counts for it. Tags and hidden
/// flags come along, as in the C++ app, which also keeps a node that has time only
/// below it, without days of its own.
///
/// `intervals` are the tree's in the filter's dates (or more). Those of the day records
/// that were kept come along too.
///
/// `acc` must be the accumulation of `filter` over `tree`.
pub fn view_tree(tree: &Tree, filter: &Filter, acc: &Accumulation, intervals: &[Interval]) -> Tree {
    let counts = counted(tree, filter).counts;
    let mut view = Tree::new();
    let root = tree.root();
    view.set_tag(view.root(), tree.node(root).tag());
    view.set_hidden(view.root(), tree.node(root).is_hidden());
    let mut kept = HashMap::new();
    let mut pairs = vec![(root, view.root())];
    while let Some((theirs, ours)) = pairs.pop() {
        let node = tree.node(theirs);
        if counts[theirs.index()] {
            kept.insert(theirs, ours);
            for &day in days_in_view(tree, theirs, filter).iter() {
                view.add_day(ours, day);
            }
        }
        for &child in node.children() {
            if acc.seconds(child) == 0 {
                continue;
            }
            let c = tree.node(child);
            let mine = view.child_or_insert(ours, c.name());
            view.set_tag(mine, c.tag());
            view.set_hidden(mine, c.is_hidden());
            pairs.push((child, mine));
        }
    }
    let dates = filter.first..=filter.last;
    for interval in intervals.iter().filter(|i| dates.contains(&i.day)) {
        let Some(&node) = kept.get(&interval.node) else {
            continue;
        };
        if view.node(node).day(interval.day).is_some() {
            for span in filter.parts(interval.span) {
                view.add_interval(Interval {
                    node,
                    span,
                    ..*interval
                });
            }
        }
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::accumulate;
    use crate::stats::tests::{date, day, everything};

    /// chrome (tagged 3) > github.com > PR, news; code > main.rs (hidden); idle.
    fn sample() -> (Tree, [NodeId; 6]) {
        let mut tree = Tree::new();
        let chrome = tree.insert_path(&["chrome"]);
        let github = tree.insert_path(&["chrome", "github.com"]);
        let pr = tree.insert_path(&["chrome", "github.com", "PR <1> & co"]);
        let news = tree.insert_path(&["chrome", "news"]);
        let main = tree.insert_path(&["code", "main.rs"]);
        let idle = tree.insert_path(&["idle"]);
        tree.set_tag(chrome, 3);
        tree.set_hidden(main, true);
        tree.add_day(pr, day("2026-12-01", 600, 3600));
        tree.add_day(pr, day("2026-12-03", 610, 400));
        tree.add_day(news, day("2026-12-02", 620, 500));
        tree.add_day(github, day("2026-12-02", 630, 100));
        tree.add_day(main, day("2026-12-01", 540, 7200));
        tree.add_day(idle, day("2026-12-03", 700, 50));
        (tree, [chrome, github, pr, news, main, idle])
    }

    #[test]
    fn the_report_nests_children_by_time_and_escapes_names() {
        let (tree, _) = sample();
        let acc = accumulate(&tree, &everything());
        let page = html(&tree, &acc);
        assert!(page.starts_with("<!DOCTYPE html><HTML><HEAD><meta charset=\"utf-8\"/>"));
        assert!(page.ends_with("</BODY></HTML>"));
        // The root has no name, then its numbers and its children, longest first: code
        // (all of it hidden below it), chrome with github.com and news, then idle.
        let rows: Vec<&str> = page
            .match_indices("<strong>")
            .map(|(i, _)| &page[i..])
            .collect();
        let times: Vec<&str> = rows
            .iter()
            .map(|r| &r["<strong>".len()..r.find("</strong>").unwrap()])
            .collect();
        assert_eq!(times, ["2:00:00", "1:16:40", "1:08:20", "08:20", "50"]);
        assert!(page.contains("<td>code<font size=-2> - 60% of parent"));
        // code's only child is hidden, so its chain stops there and main.rs is nowhere.
        assert!(!page.contains("main.rs"));
        // github.com has one child: they share a line, with the child's numbers.
        assert!(page.contains("<td>github.com - PR &lt;1&gt; &amp; co<font size=-2> - "));
        assert!(!page.contains("PR <1>"));
    }

    #[test]
    fn the_report_follows_the_filter() {
        let (tree, _) = sample();
        let filter = Filter {
            first: date("2026-12-03"),
            last: date("2026-12-03"),
            ..everything()
        };
        let acc = accumulate(&tree, &filter);
        let page = html(&tree, &acc);
        assert!(!page.contains("news"));
        assert!(!page.contains("code"));
        // chrome still has two children, so it keeps a table of its own.
        assert!(page.contains("<strong>06:40</strong></td><td>chrome<font size=-2> - "));
        assert!(page.contains("<strong>06:40</strong></td><td>github.com - PR &lt;1&gt;"));
        assert!(page.contains("<strong>50</strong></td><td>idle"));
    }

    #[test]
    fn the_view_keeps_only_counted_days_and_nodes_with_time() {
        let (tree, [_, _, pr, news, main, idle]) = sample();
        let filter = Filter {
            first: date("2026-12-01"),
            last: date("2026-12-02"),
            tags: crate::stats::TagFilter {
                include: [3].into(),
                ..Default::default()
            },
            ..Filter::default()
        };
        let acc = accumulate(&tree, &filter);
        // Only what belongs to a day record the view keeps comes along.
        let interval = |node, day| Interval {
            node,
            day: date(day),
            span: crate::Span {
                start: 1,
                seconds: 2,
            },
        };
        let intervals = [
            interval(pr, "2026-12-01"),
            interval(pr, "2026-12-03"),
            interval(main, "2026-12-01"),
        ];
        let view = view_tree(&tree, &filter, &acc, &intervals);
        let path = |id| tree.path(id);
        let kept: Vec<_> = view.changes().intervals().collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(view.path(kept[0].node), path(pr));
        assert_eq!(kept[0].day, date("2026-12-01"));
        let pr2 = view.find_path(&path(pr)).unwrap();
        assert_eq!(view.node(pr2).days().len(), 1);
        assert_eq!(view.node(pr2).days()[0].date, date("2026-12-01"));
        assert!(view.find_path(&path(news)).is_some());
        let chrome = view.find_path(&["chrome"]).unwrap();
        assert_eq!(view.node(chrome).tag(), 3);
        let github = view.find_path(&["chrome", "github.com"]).unwrap();
        assert_eq!(view.node(github).days().len(), 1);
        // Untagged, so nothing of theirs is counted.
        assert!(view.find_path(&path(main)).is_none());
        assert!(view.find_path(&path(idle)).is_none());
        assert!(view.find_path(&["code"]).is_none());
        assert_eq!(view.node_count(), 5);

        // Hidden nodes come along, flag and all, as long as they have time.
        let acc = accumulate(&tree, &everything());
        let view = view_tree(&tree, &everything(), &acc, &[]);
        let main2 = view.find_path(&path(main)).unwrap();
        assert!(view.node(main2).is_hidden());
        assert_eq!(view.node_count(), tree.node_count());
    }

    #[test]
    fn a_text_filter_counts_whole_subtrees_and_keeps_their_ancestors() {
        let (tree, [_, _, pr, news, ..]) = sample();
        let filter = Filter {
            text: "GITHUB".into(),
            ..everything()
        };
        let acc = accumulate(&tree, &filter);
        let view = view_tree(&tree, &filter, &acc, &[]);
        let chrome = view.find_path(&["chrome"]).unwrap();
        // chrome has no days of its own and doesn't match, but its child does.
        assert!(view.node(chrome).days().is_empty());
        assert_eq!(
            view.node(view.find_path(&tree.path(pr)).unwrap())
                .days()
                .len(),
            2
        );
        assert!(view.find_path(&tree.path(news)).is_none());
    }
}
