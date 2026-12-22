//! The tree of everything tracked.

use std::collections::{BTreeMap, BTreeSet};
use std::mem;

use crate::{Date, Day, Interval, IntervalEdit, Span};

/// A node's handle within one [`Tree`]. Handles are positions in the tree's arena: they
/// stay valid until the node is removed and are never reused for another node, but they
/// mean nothing in another tree or after reloading. [`Node::key`] is what persists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub(crate) u32);

impl NodeId {
    /// The node's position in the arena, for side tables indexed by node.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

pub(crate) const ROOT: NodeId = NodeId(0);

/// One node: an exe, site or window-title piece, depending on its depth.
#[derive(Clone, Debug)]
pub struct Node {
    pub(crate) name: Box<str>,
    pub(crate) key: u32,
    pub(crate) parent: Option<NodeId>,
    /// Sorted by name, names unique.
    pub(crate) children: Vec<NodeId>,
    /// Sorted by date, dates unique.
    pub(crate) days: Vec<Day>,
    pub(crate) tag: usize,
    pub(crate) hidden: bool,
    pub(crate) daily_limit: u16,
}

impl Node {
    pub(crate) fn new(name: Box<str>, key: u32, parent: Option<NodeId>) -> Node {
        Node {
            name,
            key,
            parent,
            children: Vec::new(),
            days: Vec::new(),
            tag: 0,
            hidden: false,
            daily_limit: 0,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The node's persistent identity: unique within its tree, the same after saving
    /// and loading, and never given to another node, even after this one is removed.
    /// Storage uses it as the row id.
    pub fn key(&self) -> u32 {
        self.key
    }

    /// `None` for the root.
    pub fn parent(&self) -> Option<NodeId> {
        self.parent
    }

    /// The children, sorted by name.
    pub fn children(&self) -> &[NodeId] {
        &self.children
    }

    /// The day records, oldest first, at most one per date.
    pub fn days(&self) -> &[Day] {
        &self.days
    }

    /// The record for `date`, if there is one.
    pub fn day(&self, date: Date) -> Option<&Day> {
        self.days
            .binary_search_by_key(&date, |d| d.date)
            .ok()
            .map(|i| &self.days[i])
    }

    /// Index into the tags; 0 means none of its own (it inherits its parent's).
    pub fn tag(&self) -> usize {
        self.tag
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// Minutes a day to spend here and below before the user is told; 0 is no limit
    /// (see [`crate::limits`]).
    pub fn daily_limit(&self) -> u16 {
        self.daily_limit
    }

    pub fn is_leaf(&self) -> bool {
        self.children.is_empty()
    }
}

/// What changed in a tree since storage last saved it, so it can write only that.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    everything: bool,
    nodes: BTreeSet<NodeId>,
    removed: BTreeSet<u32>,
    days: BTreeSet<(NodeId, Date)>,
    removed_days: BTreeSet<(NodeId, Date)>,
    /// The intervals of [`Changes::intervals`], in the order they were added.
    pub(crate) intervals: BTreeMap<(Date, NodeId), Vec<Span>>,
    pub(crate) interval_edits: Vec<IntervalEdit>,
    /// See [`Changes::revision`].
    pub(crate) revision: u64,
}

impl Changes {
    /// A number that goes up with every change to the tree, and that saving leaves as it
    /// is. What was worked out from the tree still holds while this is the same.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_empty(&self) -> bool {
        !self.everything
            && self.nodes.is_empty()
            && self.removed.is_empty()
            && self.days.is_empty()
            && self.removed_days.is_empty()
            && self.intervals.is_empty()
            && self.interval_edits.is_empty()
    }

    /// The whole tree has to be written: it is new, or was replaced wholesale. The lists
    /// of nodes and days are empty when this is set; those about intervals aren't, since
    /// the tree doesn't hold the saved ones.
    pub fn everything(&self) -> bool {
        self.everything
    }

    /// Nodes that are new or whose name, parent, tag, hidden flag or limit changed.
    pub fn nodes(&self) -> impl ExactSizeIterator<Item = NodeId> + '_ {
        self.nodes.iter().copied()
    }

    /// Keys of removed nodes. Their day records are gone with them.
    pub fn removed_nodes(&self) -> impl ExactSizeIterator<Item = u32> + '_ {
        self.removed.iter().copied()
    }

    /// Day records that are new or changed, of nodes that still exist.
    pub fn days(&self) -> impl ExactSizeIterator<Item = (NodeId, Date)> + '_ {
        self.days.iter().copied()
    }

    /// Day records removed from nodes that still exist.
    pub fn removed_days(&self) -> impl ExactSizeIterator<Item = (NodeId, Date)> + '_ {
        self.removed_days.iter().copied()
    }

    pub(crate) fn set_everything(&mut self) {
        *self = Changes {
            everything: true,
            intervals: mem::take(&mut self.intervals),
            interval_edits: mem::take(&mut self.interval_edits),
            revision: self.revision + 1,
            ..Changes::default()
        };
    }

    pub(crate) fn node(&mut self, id: NodeId) {
        self.revision += 1;
        if !self.everything {
            self.nodes.insert(id);
        }
    }

    pub(crate) fn day(&mut self, id: NodeId, date: Date) {
        self.revision += 1;
        if !self.everything {
            self.removed_days.remove(&(id, date));
            self.days.insert((id, date));
        }
    }

    pub(crate) fn day_removed(&mut self, id: NodeId, date: Date) {
        self.revision += 1;
        if !self.everything {
            self.days.remove(&(id, date));
            self.removed_days.insert((id, date));
        }
    }

    pub(crate) fn node_removed(&mut self, id: NodeId, key: u32) {
        self.revision += 1;
        if self.everything {
            return;
        }
        self.nodes.remove(&id);
        self.removed.insert(key);
        for set in [&mut self.days, &mut self.removed_days] {
            let doomed: Vec<_> = set
                .range((id, Date::MIN)..=(id, Date::MAX))
                .copied()
                .collect();
            for entry in doomed {
                set.remove(&entry);
            }
        }
    }
}

/// Counts that describe a tree's shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    pub nodes: usize,
    pub leaves: usize,
    pub one_child: usize,
    pub multi_child: usize,
    pub days: usize,
    /// The root alone has depth 1.
    pub max_depth: usize,
    pub active_seconds: u64,
}

/// Why [`Tree::merge_into`] refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeError {
    /// A node can't be merged into itself.
    SameNode,
    /// The root can't be merged into anything.
    Root,
    /// Merging a node into its own subtree would leave that subtree nowhere.
    IntoOwnSubtree,
    /// One of the nodes was already removed.
    Removed,
}

impl std::fmt::Display for MergeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            MergeError::SameNode => "a node can't be merged into itself",
            MergeError::Root => "the root can't be merged into another node",
            MergeError::IntoOwnSubtree => "a node can't be merged into its own subtree",
            MergeError::Removed => "the node was removed",
        })
    }
}

impl std::error::Error for MergeError {}

/// What [`Tree::cull`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CullStats {
    /// Day records moved from a leaf into its parent.
    pub days_moved: usize,
    /// Leaves removed because no days were left on them.
    pub nodes_removed: usize,
}

/// Every node, with the root at the top. Each sample names a path from the root (exe,
/// then site or window-title pieces), and the node at its end gets the time.
///
/// Siblings have unique names, and each node has at most one record per date. The tree
/// keeps track of what it changes (see [`Changes`]).
#[derive(Clone, Debug)]
pub struct Tree {
    pub(crate) nodes: Vec<Option<Node>>,
    pub(crate) live: usize,
    pub(crate) next_key: u32,
    pub(crate) changes: Changes,
    /// The interval that samples are adding to ([`Tree::extend_interval`]).
    pub(crate) run: Option<Interval>,
}

impl Default for Tree {
    fn default() -> Tree {
        Tree::new()
    }
}

fn day_indices(days: &[Day], range: &std::ops::RangeInclusive<Date>) -> std::ops::Range<usize> {
    let start = days.partition_point(|day| day.date < *range.start());
    let end = days.partition_point(|day| day.date <= *range.end());
    start..end.max(start)
}

impl Tree {
    /// A tree holding just a root with an empty name. As far as [`Changes`] go,
    /// everything in it is new.
    pub fn new() -> Tree {
        Tree {
            nodes: vec![Some(Node::new("".into(), 1, None))],
            live: 1,
            next_key: 2,
            changes: Changes {
                everything: true,
                ..Changes::default()
            },
            run: None,
        }
    }

    pub fn root(&self) -> NodeId {
        ROOT
    }

    /// Nodes in the tree, the root included.
    pub fn node_count(&self) -> usize {
        self.live
    }

    /// One more than the largest [`NodeId::index`] the tree has handed out, for side
    /// tables indexed by node. Nodes added later get bigger indexes.
    pub fn id_bound(&self) -> usize {
        self.nodes.len()
    }

    /// The node, or `None` if it was removed (or belongs to a bigger tree).
    pub fn get(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.index())?.as_ref()
    }

    /// The node. Panics if it was removed.
    pub fn node(&self, id: NodeId) -> &Node {
        self.get(id).expect("node was removed")
    }

    fn node_mut(&mut self, id: NodeId) -> &mut Node {
        self.nodes[id.index()].as_mut().expect("node was removed")
    }

    /// Every node, in arena order (parents don't necessarily come first).
    pub fn ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.is_some())
            .map(|(i, _)| NodeId(i as u32))
    }

    /// The node and everything below it, parents before children, siblings by name.
    pub fn descendants(&self, id: NodeId) -> Descendants<'_> {
        Descendants {
            tree: self,
            stack: vec![id],
        }
    }

    /// The child of `parent` called `name`.
    pub fn child(&self, parent: NodeId, name: &str) -> Option<NodeId> {
        let children = &self.node(parent).children;
        self.child_position(parent, name).ok().map(|i| children[i])
    }

    /// Where `name` is or would go among `parent`'s children.
    fn child_position(&self, parent: NodeId, name: &str) -> Result<usize, usize> {
        self.node(parent)
            .children
            .binary_search_by(|&c| (*self.node(c).name).cmp(name))
    }

    /// The node at the end of `names`, starting below the root.
    pub fn find_path<S: AsRef<str>>(&self, names: &[S]) -> Option<NodeId> {
        names
            .iter()
            .try_fold(ROOT, |at, name| self.child(at, name.as_ref()))
    }

    /// The names from below the root down to `id` (empty for the root).
    pub fn path(&self, id: NodeId) -> Vec<&str> {
        let mut path = Vec::new();
        let mut at = id;
        while let Some(parent) = self.node(at).parent {
            path.push(self.node(at).name());
            at = parent;
        }
        path.reverse();
        path
    }

    /// The tag that applies to `id`: its own, or else the nearest ancestor's.
    pub fn effective_tag(&self, id: NodeId) -> usize {
        let mut at = id;
        loop {
            let node = self.node(at);
            match node.parent {
                Some(parent) if node.tag == 0 => at = parent,
                _ => return node.tag,
            }
        }
    }

    /// Whether `id` is `ancestor` or somewhere below it.
    pub fn is_within(&self, id: NodeId, ancestor: NodeId) -> bool {
        let mut at = Some(id);
        while let Some(n) = at {
            if n == ancestor {
                return true;
            }
            at = self.node(n).parent;
        }
        false
    }

    pub fn shape(&self) -> Shape {
        let mut s = Shape::default();
        let mut stack = vec![(ROOT, 1)];
        while let Some((id, depth)) = stack.pop() {
            let node = self.node(id);
            s.nodes += 1;
            s.days += node.days.len();
            s.max_depth = s.max_depth.max(depth);
            s.active_seconds += node
                .days
                .iter()
                .map(|d| u64::from(d.active_seconds))
                .sum::<u64>();
            match node.children.len() {
                0 => s.leaves += 1,
                1 => s.one_child += 1,
                _ => s.multi_child += 1,
            }
            stack.extend(node.children.iter().map(|&c| (c, depth + 1)));
        }
        s
    }

    /// What changed since the changes were last cleared.
    pub fn changes(&self) -> &Changes {
        &self.changes
    }

    /// Forgets the changes, once storage has written them.
    pub fn clear_changes(&mut self) {
        self.changes = Changes {
            revision: self.changes.revision,
            ..Changes::default()
        };
    }

    /// Counts everything as changed, so storage rewrites the whole tree.
    pub fn mark_everything_changed(&mut self) {
        self.changes.set_everything();
    }

    fn alloc(&mut self, name: Box<str>, parent: NodeId) -> NodeId {
        let id = NodeId(u32::try_from(self.nodes.len()).expect("fewer than 2^32 nodes"));
        let key = self.next_key;
        self.next_key = key.checked_add(1).expect("fewer than 2^32 node keys");
        self.nodes.push(Some(Node::new(name, key, Some(parent))));
        self.live += 1;
        self.changes.node(id);
        id
    }

    /// The child of `parent` called `name`, created (untagged, not hidden) if there is
    /// none yet.
    pub fn child_or_insert(&mut self, parent: NodeId, name: &str) -> NodeId {
        match self.child_position(parent, name) {
            Ok(i) => self.node(parent).children[i],
            Err(i) => {
                let id = self.alloc(name.into(), parent);
                self.node_mut(parent).children.insert(i, id);
                id
            }
        }
    }

    /// The node at the end of `names` below the root, creating whatever is missing.
    pub fn insert_path<S: AsRef<str>>(&mut self, names: &[S]) -> NodeId {
        names
            .iter()
            .fold(ROOT, |at, name| self.child_or_insert(at, name.as_ref()))
    }

    /// Adds `day` to the node's record for that date, keeping the record's first minute
    /// (see [`Day::add`]), or stores it as the record if there is none yet.
    pub fn add_day(&mut self, id: NodeId, day: Day) {
        let days = &mut self.node_mut(id).days;
        match days.binary_search_by_key(&day.date, |d| d.date) {
            Ok(i) => days[i].add(&day),
            Err(i) => days.insert(i, day),
        }
        self.changes.day(id, day.date);
    }

    /// Removes the node's record for `date`, returning it.
    pub fn remove_day(&mut self, id: NodeId, date: Date) -> Option<Day> {
        let days = &mut self.node_mut(id).days;
        let i = days.binary_search_by_key(&date, |d| d.date).ok()?;
        let day = days.remove(i);
        self.changes.day_removed(id, date);
        self.drop_intervals(date, id, self.node(id).key);
        Some(day)
    }

    /// Changes each of the node's day records with `f`, which must leave their dates
    /// alone.
    pub fn update_days(&mut self, id: NodeId, mut f: impl FnMut(&mut Day)) {
        let mut dates = Vec::new();
        for day in &mut self.node_mut(id).days {
            let date = day.date;
            f(day);
            assert_eq!(day.date, date, "update_days changed a record's date");
            dates.push(date);
        }
        for date in dates {
            self.changes.day(id, date);
        }
    }

    /// Changes active seconds on the day's records in an inclusive range.
    pub(crate) fn scale_days(
        &mut self,
        id: NodeId,
        range: &std::ops::RangeInclusive<Date>,
        percent: u32,
    ) -> bool {
        let days = &mut self.node_mut(id).days;
        let mut dates = Vec::new();
        let indices = day_indices(days, range);
        for day in &mut days[indices] {
            // Multiply before dividing so a whole second is never lost to float rounding.
            let seconds = u64::from(day.active_seconds) * u64::from(percent) / 100;
            let seconds = u32::try_from(seconds).unwrap_or(u32::MAX);
            if day.active_seconds != seconds {
                day.active_seconds = seconds;
                dates.push(day.date);
            }
        }
        for &date in &dates {
            self.changes.day(id, date);
        }
        !dates.is_empty()
    }

    /// Removes the day records in an inclusive range, keeping the node.
    pub(crate) fn remove_days(
        &mut self,
        id: NodeId,
        range: &std::ops::RangeInclusive<Date>,
    ) -> bool {
        let days = &mut self.node_mut(id).days;
        let indices = day_indices(days, range);
        let removed: Vec<_> = days.drain(indices).map(|day| day.date).collect();
        for &date in &removed {
            self.changes.day_removed(id, date);
            self.drop_intervals(date, id, self.node(id).key);
        }
        !removed.is_empty()
    }

    pub fn set_tag(&mut self, id: NodeId, tag: usize) {
        let node = self.node_mut(id);
        if node.tag != tag {
            node.tag = tag;
            self.changes.node(id);
        }
    }

    pub fn set_hidden(&mut self, id: NodeId, hidden: bool) {
        let node = self.node_mut(id);
        if node.hidden != hidden {
            node.hidden = hidden;
            self.changes.node(id);
        }
    }

    /// Sets [`Node::daily_limit`].
    pub fn set_daily_limit(&mut self, id: NodeId, minutes: u16) {
        let node = self.node_mut(id);
        if node.daily_limit != minutes {
            node.daily_limit = minutes;
            self.changes.node(id);
        }
    }

    /// Removes the node and everything below it. Returns false, changing nothing, for
    /// the root or a node that is already gone.
    pub fn remove(&mut self, id: NodeId) -> bool {
        let Some(parent) = self.get(id).and_then(|n| n.parent) else {
            return false;
        };
        self.node_mut(parent).children.retain(|&c| c != id);
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            let node = self.drop_node(n);
            for day in &node.days {
                self.drop_intervals(day.date, n, node.key);
            }
            stack.extend(node.children);
        }
        true
    }

    /// Takes one node out of the arena; its parent's child list is the caller's job.
    fn drop_node(&mut self, id: NodeId) -> Node {
        let node = self.nodes[id.index()].take().expect("node was removed");
        self.live -= 1;
        self.changes.node_removed(id, node.key);
        node
    }

    /// Moves everything `src` holds into `dst` and removes `src`: its day records add
    /// up with `dst`'s, and each child moves over, or, if `dst` has one of the same
    /// name, merges into that one the same way.
    ///
    /// The C++ app's `node::merge` copies the children it moves into fresh nodes, so
    /// they lose their tags and hidden flags; here they keep them. A node without a
    /// daily limit gets that of the one merged into it.
    pub fn merge_into(&mut self, src: NodeId, dst: NodeId) -> Result<(), MergeError> {
        if self.get(src).is_none() || self.get(dst).is_none() {
            return Err(MergeError::Removed);
        }
        if src == dst {
            return Err(MergeError::SameNode);
        }
        let Some(parent) = self.node(src).parent else {
            return Err(MergeError::Root);
        };
        if self.is_within(dst, src) {
            return Err(MergeError::IntoOwnSubtree);
        }
        self.node_mut(parent).children.retain(|&c| c != src);
        let mut pairs = vec![(src, dst)];
        let mut merged = Vec::new();
        while let Some((s, d)) = pairs.pop() {
            if self.node(d).daily_limit == 0 {
                self.set_daily_limit(d, self.node(s).daily_limit);
            }
            for day in mem::take(&mut self.node_mut(s).days) {
                self.add_day(d, day);
                self.move_intervals(day.date, s, d);
            }
            for child in mem::take(&mut self.node_mut(s).children) {
                match self.child_position(d, &self.node(child).name) {
                    Ok(i) => pairs.push((child, self.node(d).children[i])),
                    Err(i) => {
                        self.node_mut(d).children.insert(i, child);
                        self.node_mut(child).parent = Some(d);
                        self.changes.node(child);
                    }
                }
            }
            merged.push(s);
        }
        for s in merged {
            self.drop_node(s);
        }
        Ok(())
    }

    /// Adds another tree's time without copying its tag assignments.
    pub fn merge_tree(&mut self, other: &Tree) {
        self.merge_tagged_tree(other, &[]);
    }

    /// Adds time from another tree whose tag indices have been mapped into this
    /// database. Existing nodes keep their assignments, including inherited tags.
    pub(crate) fn merge_tagged_tree(&mut self, other: &Tree, tags: &[usize]) {
        let source_root = tags.get(other.node(ROOT).tag).copied().unwrap_or(0);
        let mut counterpart = vec![ROOT; other.id_bound()];
        let mut pairs = vec![(ROOT, ROOT, source_root, self.node(ROOT).tag)];
        while let Some((theirs, ours, source_tag, dest_tag)) = pairs.pop() {
            let node = other.node(theirs);
            counterpart[theirs.index()] = ours;
            for &day in &node.days {
                self.add_day(ours, day);
            }
            for &child in &node.children {
                let child_node = other.node(child);
                let assigned = tags.get(child_node.tag).copied().unwrap_or(0);
                let inherited = if assigned == 0 { source_tag } else { assigned };
                let mine = match self.child(ours, child_node.name()) {
                    Some(mine) => mine,
                    None => {
                        let mine = self.child_or_insert(ours, child_node.name());
                        // A new branch can inherit through a parent already tagged
                        // differently here. Keep the source's effective tag in that case.
                        let tag = if assigned != 0 || inherited != dest_tag {
                            inherited
                        } else {
                            0
                        };
                        self.set_tag(mine, tag);
                        mine
                    }
                };
                let mine_tag = self.node(mine).tag;
                let effective = if mine_tag == 0 { dest_tag } else { mine_tag };
                pairs.push((child, mine, inherited, effective));
            }
        }
        // The other tree holds its intervals as unsaved ones (`pt_store::read_database`).
        for interval in other.changes.intervals() {
            self.add_interval(Interval {
                node: counterpart[interval.node.index()],
                ..interval
            });
        }
    }

    /// Rewrites assigned tags and records any nodes that need saving.
    pub fn remap_tags(&mut self, mut remap: impl FnMut(usize) -> usize) {
        for (index, node) in self.nodes.iter_mut().enumerate() {
            if let Some(node) = node {
                let tag = remap(node.tag);
                if tag != node.tag {
                    node.tag = tag;
                    self.changes.node(NodeId(index as u32));
                }
            }
        }
    }

    /// Folds short leaf days into their parents, as the C++ app does every time it
    /// loads a database (`node::load`):
    ///
    /// * Children are dealt with before their parent.
    /// * A node without children (a leaf) moves each record with fewer than
    ///   `threshold` active seconds into its parent's record for that date.
    /// * A leaf left without records is removed, so its parent may become a leaf and
    ///   get the same treatment in the same pass.
    /// * The root stays as it is, and so does a node with a daily limit, which the C++
    ///   app doesn't have.
    ///
    /// No time or count is lost, only moved up, and a second pass changes nothing.
    /// The C++ app goes through children in hash table order; when a parent has no
    /// record for a date and several children move one there, the first one's first
    /// minute is kept, so that minute is the only thing the order can change.
    pub fn cull(&mut self, threshold: u32) -> CullStats {
        let mut stats = CullStats::default();
        // Each frame: a node and how many of its children have been visited.
        let mut stack = vec![(ROOT, 0usize)];
        while let Some(&mut (id, ref mut visited)) = stack.last_mut() {
            if let Some(&child) = self.node(id).children.get(*visited) {
                *visited += 1;
                stack.push((child, 0));
                continue;
            }
            stack.pop();
            // Children removed below were left in the list to keep the indices above
            // stable; drop them now.
            let mut children = mem::take(&mut self.node_mut(id).children);
            children.retain(|c| self.nodes[c.index()].is_some());
            // The node's lists are final now. This runs on every load, so it is also
            // where the room they grew by goes back.
            children.shrink_to_fit();
            let node = self.node_mut(id);
            node.children = children;
            node.days.shrink_to_fit();
            let Some(parent) = node.parent else { continue };
            // One with a limit stays, or the limit would go with it.
            if !node.children.is_empty() || node.daily_limit > 0 {
                continue;
            }
            let is_short = |d: &Day| d.active_seconds < threshold;
            let short: Vec<Day> = node.days.iter().copied().filter(is_short).collect();
            if !short.is_empty() {
                node.days.retain(|d| !is_short(d));
                node.days.shrink_to_fit();
            }
            let emptied = node.days.is_empty();
            for day in short {
                self.changes.day_removed(id, day.date);
                self.add_day(parent, day);
                self.move_intervals(day.date, id, parent);
                stats.days_moved += 1;
            }
            if emptied {
                self.drop_node(id);
                stats.nodes_removed += 1;
            }
        }
        stats
    }
}

/// See [`Tree::descendants`].
pub struct Descendants<'a> {
    tree: &'a Tree,
    stack: Vec<NodeId>,
}

impl Iterator for Descendants<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<NodeId> {
        let id = self.stack.pop()?;
        self.stack
            .extend(self.tree.node(id).children.iter().rev().copied());
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn culling_leaves_no_spare_room_in_the_lists() {
        let mut tree = Tree::new();
        let date = |day: u32| Date::from_yyyymmdd(20_261_200 + day).unwrap();
        let day = |on, active_seconds| Day {
            active_seconds,
            ..Day::new(date(on))
        };
        // Only long days, only short ones, some of each, and none at all.
        for (name, seconds) in [("a", [90; 5]), ("b", [9; 5]), ("c", [90, 9, 90, 9, 90])] {
            let id = tree.insert_path(&["app", name]);
            for (on, seconds) in (1..).zip(seconds) {
                tree.add_day(id, day(on, seconds));
            }
        }
        tree.insert_path(&["app", "d"]);
        let stats = tree.cull(60);
        assert_eq!((stats.days_moved, stats.nodes_removed), (7, 2));
        let app = tree.find_path(&["app"]).unwrap();
        assert_eq!(tree.node(app).days().len(), 5);
        for id in tree.ids() {
            let node = tree.node(id);
            assert_eq!(node.days.capacity(), node.days.len());
            assert_eq!(node.children.capacity(), node.children.len());
        }
    }
}
