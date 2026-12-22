//! Putting a tree together from stored rows.

use std::collections::{HashMap, VecDeque};
use std::mem;

use crate::tree::{Changes, Node, NodeId, ROOT, Tree};
use crate::{Date, Day};

/// The highest node key a [`TreeBuilder`] keeps. Bigger ones, which only damaged files
/// hold, get new keys, so there is always room for new nodes after a load.
pub const MAX_KEY: u32 = i32::MAX as u32;

/// What [`TreeBuilder::build`] had to repair. Storage written by this crate never needs
/// repairs; damaged files or old `.PT` databases can.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BuildReport {
    /// Nodes given a key another node already had. They were left out.
    pub duplicate_keys: usize,
    /// Nodes with a key above [`MAX_KEY`], and a root that was missing, given new keys.
    /// The whole tree then counts as changed, so storage rewrites it.
    pub rekeyed: usize,
    /// Nodes whose parent didn't exist, or that formed a loop with their ancestors.
    /// They now hang off the root.
    pub orphans: usize,
    /// Siblings with the same name, merged into one.
    pub merged_siblings: usize,
    /// Day records for a date their node already had a record for, added into it.
    pub merged_days: usize,
    /// Day records for a key no node had. They were left out.
    pub stray_days: usize,
}

impl BuildReport {
    /// Nothing needed repairing.
    pub fn is_clean(&self) -> bool {
        *self == BuildReport::default()
    }
}

/// Builds a [`Tree`] from nodes and day records given in any order, each node naming
/// its parent by key. Whatever doesn't fit a tree gets repaired and counted in the
/// [`BuildReport`].
pub struct TreeBuilder {
    tree: Tree,
    /// Parent key of each arena slot; the root's is `None`.
    parents: Vec<Option<u32>>,
    keys: HashMap<u32, NodeId>,
    last_day_key: Option<(u32, NodeId)>,
    /// The highest key kept so far (0 if none).
    max_key: u32,
    /// Nodes that get new keys once all keys are known.
    rekey: Vec<NodeId>,
    report: BuildReport,
}

impl TreeBuilder {
    /// Starts a tree whose root has the given key and name.
    ///
    /// With `new_tree`, the finished tree counts everything as changed, as for an
    /// import. Otherwise it counts as already saved, except for its repairs.
    pub fn new(root_key: u32, root_name: &str, new_tree: bool) -> TreeBuilder {
        let mut builder = TreeBuilder::start(root_key, root_name, new_tree);
        builder.keys.insert(root_key, ROOT);
        builder.keep_key(ROOT, root_key);
        builder
    }

    /// Starts a tree for stored rows whose root is missing: the root gets an empty name
    /// and a new key, the nodes that pointed at the old one end up below it as orphans,
    /// and the finished tree counts everything as changed.
    pub fn without_root() -> TreeBuilder {
        let mut builder = TreeBuilder::start(0, "", false);
        builder.rekey.push(ROOT);
        builder
    }

    fn start(root_key: u32, root_name: &str, new_tree: bool) -> TreeBuilder {
        let changes = if new_tree {
            let mut c = Changes::default();
            c.set_everything();
            c
        } else {
            Changes::default()
        };
        TreeBuilder {
            tree: Tree {
                nodes: vec![Some(Node::new(root_name.into(), root_key, None))],
                live: 1,
                next_key: 0,
                changes,
                run: None,
            },
            parents: vec![None],
            keys: HashMap::new(),
            last_day_key: None,
            max_key: 0,
            rekey: Vec::new(),
            report: BuildReport::default(),
        }
    }

    /// Notes a node's key, or that it is too big to keep.
    fn keep_key(&mut self, id: NodeId, key: u32) {
        if key > MAX_KEY {
            self.rekey.push(id);
        } else {
            self.max_key = self.max_key.max(key);
        }
    }

    /// Sets the root's tag and hidden flag.
    pub fn root_flags(&mut self, tag: usize, hidden: bool) {
        let root = self.tree.nodes[0].as_mut().expect("the root is there");
        root.tag = tag;
        root.hidden = hidden;
    }

    /// Adds a node. A `parent` of `None`, or one that never shows up, makes it an
    /// orphan, which ends up below the root. A key above [`MAX_KEY`] still links the
    /// node to its children and day records, but the node gets a new one.
    pub fn node(&mut self, key: u32, parent: Option<u32>, name: &str, tag: usize, hidden: bool) {
        if self.keys.contains_key(&key) {
            self.report.duplicate_keys += 1;
            return;
        }
        let id = NodeId(u32::try_from(self.tree.nodes.len()).expect("fewer than 2^32 nodes"));
        let mut node = Node::new(name.into(), key, None);
        node.tag = tag;
        node.hidden = hidden;
        self.tree.nodes.push(Some(node));
        self.parents.push(parent);
        self.keys.insert(key, id);
        self.keep_key(id, key);
    }

    /// Sets the daily limit of the node with this key, which must have been added before.
    pub fn daily_limit(&mut self, key: u32, minutes: u16) {
        if let Some(&id) = self.keys.get(&key) {
            slot(&mut self.tree, id).daily_limit = minutes;
        }
    }

    /// Adds a day record to the node with this key, which must have been added before.
    pub fn day(&mut self, key: u32, day: Day) {
        let id = match self.last_day_key {
            Some((k, id)) if k == key => id,
            _ => match self.keys.get(&key) {
                Some(&id) => {
                    self.last_day_key = Some((key, id));
                    id
                }
                None => {
                    self.report.stray_days += 1;
                    return;
                }
            },
        };
        self.tree.nodes[id.index()]
            .as_mut()
            .expect("builder slots are all filled")
            .days
            .push(day);
    }

    /// Adds day records to the node with this key, which must have been added before.
    /// The same as calling [`day`](Self::day) for each, but cheaper.
    pub fn days(&mut self, key: u32, mut days: Vec<Day>) {
        let Some(&id) = self.keys.get(&key) else {
            self.report.stray_days += days.len();
            return;
        };
        let node = slot(&mut self.tree, id);
        if node.days.is_empty() {
            node.days = days;
        } else {
            node.days.append(&mut days);
        }
    }

    pub fn build(self) -> (Tree, BuildReport) {
        let TreeBuilder {
            mut tree,
            parents,
            keys,
            max_key,
            rekey,
            mut report,
            ..
        } = self;
        // max_key is at most MAX_KEY, so this leaves about 2^31 keys for new nodes.
        tree.next_key = max_key + 1;
        for &id in &rekey {
            let key = tree.next_key;
            tree.next_key += 1;
            let node = slot(&mut tree, id);
            let old = mem::replace(&mut node.key, key);
            let dates: Vec<Date> = node.days.iter().map(|d| d.date).collect();
            for date in dates {
                let to = Some((id, key));
                tree.changes.intervals_moved(date, (id, old), to);
            }
        }
        link(&mut tree, &parents, &keys, &mut report);
        reattach_unreachable(&mut tree, &mut report);
        normalize(&mut tree, &mut report);
        if !rekey.is_empty() {
            // Moving rows to new keys touches their days and children too; writing the
            // whole tree again is simpler and only happens for damaged files.
            report.rekeyed = rekey.len();
            tree.changes.set_everything();
        }
        tree.live = tree.nodes.iter().filter(|n| n.is_some()).count();
        (tree, report)
    }
}

fn slot(tree: &mut Tree, id: NodeId) -> &mut Node {
    tree.nodes[id.index()]
        .as_mut()
        .expect("builder slots are all filled")
}

/// Points every node at its parent, or at the root if its parent doesn't exist.
fn link(
    tree: &mut Tree,
    parents: &[Option<u32>],
    keys: &HashMap<u32, NodeId>,
    report: &mut BuildReport,
) {
    for (i, parent_key) in parents.iter().enumerate().skip(1) {
        let id = NodeId(i as u32);
        let parent = parent_key
            .and_then(|k| keys.get(&k).copied())
            .filter(|&p| p != id);
        let parent = parent.unwrap_or_else(|| {
            report.orphans += 1;
            tree.changes.node(id);
            ROOT
        });
        slot(tree, id).parent = Some(parent);
        slot(tree, parent).children.push(id);
    }
}

/// Nodes in a parent loop can't be reached from the root: moves each loop below it.
fn reattach_unreachable(tree: &mut Tree, report: &mut BuildReport) {
    let mut reachable = vec![false; tree.nodes.len()];
    mark_reachable(tree, ROOT, &mut reachable);
    for i in 1..tree.nodes.len() {
        if reachable[i] {
            continue;
        }
        let id = NodeId(i as u32);
        let old_parent = slot(tree, id).parent.expect("linked");
        slot(tree, old_parent).children.retain(|&c| c != id);
        slot(tree, id).parent = Some(ROOT);
        slot(tree, ROOT).children.push(id);
        tree.changes.node(id);
        report.orphans += 1;
        mark_reachable(tree, id, &mut reachable);
    }
}

fn mark_reachable(tree: &Tree, from: NodeId, reachable: &mut [bool]) {
    let mut stack = vec![from];
    while let Some(id) = stack.pop() {
        if mem::replace(&mut reachable[id.index()], true) {
            continue;
        }
        stack.extend(tree.node(id).children.iter().copied());
    }
}

/// Sorts days and children, adding up records for the same date and merging siblings
/// with the same name, from the root down.
fn normalize(tree: &mut Tree, report: &mut BuildReport) {
    let mut queue = VecDeque::from([ROOT]);
    while let Some(id) = queue.pop_front() {
        // Storage hands days over in order, one per date, so this is usually a no-op.
        let days = &slot(tree, id).days;
        if !days.windows(2).all(|w| w[0].date < w[1].date) {
            let mut days = mem::take(&mut slot(tree, id).days);
            days.sort_by_key(|d| d.date);
            let mut unique: Vec<Day> = Vec::with_capacity(days.len());
            for day in days {
                match unique.last_mut() {
                    Some(last) if last.date == day.date => {
                        last.add(&day);
                        report.merged_days += 1;
                        tree.changes.day(id, day.date);
                    }
                    _ => unique.push(day),
                }
            }
            slot(tree, id).days = unique;
        }

        let mut children = mem::take(&mut slot(tree, id).children);
        let name = |c: &NodeId| &tree.node(*c).name;
        if !children.is_sorted_by(|a, b| name(a) < name(b)) {
            children.sort_by(|a, b| name(a).cmp(name(b)));
            let mut kept: Vec<NodeId> = Vec::with_capacity(children.len());
            for child in children {
                match kept.last() {
                    Some(&keeper) if tree.node(keeper).name == tree.node(child).name => {
                        merge_raw(tree, child, keeper);
                        report.merged_siblings += 1;
                    }
                    _ => kept.push(child),
                }
            }
            children = kept;
        }
        queue.extend(children.iter().copied());
        slot(tree, id).children = children;
    }
}

/// Moves a duplicate sibling's days and children into the keeper, which gets
/// normalized after this (it is further down the queue).
fn merge_raw(tree: &mut Tree, dup: NodeId, keeper: NodeId) {
    let node = tree.nodes[dup.index()]
        .take()
        .expect("builder slots are all filled");
    let to = (keeper, slot(tree, keeper).key);
    for day in &node.days {
        tree.changes.day(keeper, day.date);
        tree.changes
            .intervals_moved(day.date, (dup, node.key), Some(to));
    }
    for &child in &node.children {
        slot(tree, child).parent = Some(keeper);
        tree.changes.node(child);
    }
    let k = slot(tree, keeper);
    k.days.extend(node.days);
    k.children.extend(node.children);
    tree.changes.node_removed(dup, node.key);
}
