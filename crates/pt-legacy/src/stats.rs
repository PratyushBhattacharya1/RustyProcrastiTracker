use std::collections::HashSet;

use crate::Node;

/// Size and shape of a tree, comparable with the C++ app's `collectstats()` and with
/// the "3 year stats" in upstream's TODO list (`docs/TODO.txt`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeStats {
    pub nodes: usize,
    /// Nodes without children.
    pub leaves: usize,
    /// Nodes with exactly one child (the C++ app's `onechild`).
    pub one_child: usize,
    /// Nodes with several children (the C++ app keeps these in a hash table).
    pub multi_child: usize,
    /// Day records across all nodes.
    pub days: usize,
    /// Levels in the deepest branch, counting the root as 1.
    pub max_depth: usize,
    /// Distinct names (the C++ app interns names in a string pool).
    pub unique_names: usize,
    pub total_active_seconds: u64,
}

impl TreeStats {
    pub fn of(root: &Node) -> TreeStats {
        let mut s = TreeStats::default();
        let mut names = HashSet::new();
        let mut stack = vec![(root, 1usize)];
        while let Some((node, depth)) = stack.pop() {
            s.nodes += 1;
            s.days += node.days.len();
            s.max_depth = s.max_depth.max(depth);
            s.total_active_seconds += node
                .days
                .iter()
                .map(|d| u64::from(d.active_seconds))
                .sum::<u64>();
            match node.children.len() {
                0 => s.leaves += 1,
                1 => s.one_child += 1,
                _ => s.multi_child += 1,
            }
            names.insert(node.name.as_slice());
            stack.extend(node.children.iter().map(|c| (c, depth + 1)));
        }
        s.unique_names = names.len();
        s
    }
}
