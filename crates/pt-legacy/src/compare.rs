//! Semantic comparison of two databases, for checking what another program did to a file.

use std::collections::HashMap;

use crate::{Database, Day, DayStamp, Node};

/// What to leave out of a comparison.
#[derive(Clone, Copy, Debug, Default)]
pub struct CompareOptions {
    /// Ignore day records on or after this day on both sides. A tracker that ran while
    /// the file was open adds records for the current day; this keeps them out.
    pub ignore_days_from: Option<DayStamp>,
}

/// The differences between an expected and an actual database. Child order and day
/// record order don't count, since the C++ app keeps neither.
#[derive(Clone, Debug, Default)]
pub struct Comparison {
    /// Header fields (tags, settings, preferences) that differ.
    pub header: Vec<String>,
    /// Paths of nodes with recorded time that only the expected database has.
    pub missing: Vec<String>,
    /// Paths of nodes with recorded time that only the actual database has.
    pub added: Vec<String>,
    /// Nodes on both sides whose tag, hidden flag or day records differ.
    pub changed: Vec<String>,
    /// Nodes that matched.
    pub matched: usize,
}

impl Comparison {
    pub fn is_identical(&self) -> bool {
        self.header.is_empty()
            && self.missing.is_empty()
            && self.added.is_empty()
            && self.changed.is_empty()
    }

    /// A short report, listing at most `limit` paths per kind of difference.
    pub fn summary(&self, limit: usize) -> String {
        let mut out = format!(
            "{} nodes matched, {} header differences, {} missing, {} added, {} changed\n",
            self.matched,
            self.header.len(),
            self.missing.len(),
            self.added.len(),
            self.changed.len()
        );
        for (label, items) in [
            ("header", &self.header),
            ("missing", &self.missing),
            ("added", &self.added),
            ("changed", &self.changed),
        ] {
            for item in items.iter().take(limit) {
                out.push_str(&format!("  {label}: {item}\n"));
            }
            if items.len() > limit {
                out.push_str(&format!(
                    "  {label}: ... and {} more\n",
                    items.len() - limit
                ));
            }
        }
        out
    }
}

pub fn compare(expected: &Database, actual: &Database, options: CompareOptions) -> Comparison {
    let mut c = Comparison::default();
    compare_header(expected, actual, &mut c);

    let keep = |d: &&Day| options.ignore_days_from.is_none_or(|from| d.day < from);
    let flat_expected = flatten(&expected.root);
    let flat_actual = flatten(&actual.root);
    for (path, e) in &flat_expected {
        let e_days = sorted_days(e.days.iter().filter(keep));
        match flat_actual.get(path) {
            None if e_days.is_empty() => {}
            None => c.missing.push(display(path)),
            Some(a) => {
                let a_days = sorted_days(a.days.iter().filter(keep));
                let mut what = Vec::new();
                if e.tag != a.tag {
                    what.push(format!("tag {} -> {}", e.tag, a.tag));
                }
                if e.hidden != a.hidden {
                    what.push(format!("hidden {} -> {}", e.hidden, a.hidden));
                }
                if e_days != a_days {
                    what.push(format!("{} day records -> {}", e_days.len(), a_days.len()));
                }
                if what.is_empty() {
                    c.matched += 1;
                } else {
                    c.changed
                        .push(format!("{}: {}", display(path), what.join(", ")));
                }
            }
        }
    }
    for (path, a) in &flat_actual {
        if !flat_expected.contains_key(path) && a.days.iter().any(|d| keep(&d)) {
            c.added.push(display(path));
        }
    }
    c.missing.sort();
    c.added.sort();
    c.changed.sort();
    c
}

fn compare_header(e: &Database, a: &Database, c: &mut Comparison) {
    if e.tags != a.tags {
        c.header.push(format!(
            "tags differ ({} vs {})",
            e.tags.len(),
            a.tags.len()
        ));
    }
    if e.min_filter_seconds != a.min_filter_seconds {
        c.header.push(format!(
            "min filter {} -> {}",
            e.min_filter_seconds, a.min_filter_seconds
        ));
    }
    if e.fold_level != a.fold_level {
        c.header
            .push(format!("fold level {} -> {}", e.fold_level, a.fold_level));
    }
    if e.prefs != a.prefs {
        c.header
            .push(format!("prefs {:?} -> {:?}", e.prefs, a.prefs));
    }
}

/// Every node keyed by the names on the way down to it (the root's own name left out).
/// Sibling names are unique in anything the C++ app writes; if not, the last one wins.
fn flatten(root: &Node) -> HashMap<Vec<&[u8]>, &Node> {
    let mut out = HashMap::new();
    let mut stack = vec![(Vec::new(), root)];
    while let Some((path, node)) = stack.pop() {
        for child in &node.children {
            let mut child_path = path.clone();
            child_path.push(child.name.as_slice());
            stack.push((child_path, child));
        }
        out.insert(path, node);
    }
    out
}

fn sorted_days<'a>(days: impl Iterator<Item = &'a Day>) -> Vec<Day> {
    let mut v: Vec<Day> = days.copied().collect();
    v.sort_by_key(|d| {
        (
            d.day,
            d.first_minute,
            d.active_seconds,
            d.semi_idle_seconds,
            d.keys,
            d.left_clicks,
            d.right_clicks,
            d.scroll_wheel,
        )
    });
    v
}

fn display(path: &[&[u8]]) -> String {
    if path.is_empty() {
        return "(root)".to_string();
    }
    path.iter()
        .map(|p| String::from_utf8_lossy(p))
        .collect::<Vec<_>>()
        .join(" / ")
}
