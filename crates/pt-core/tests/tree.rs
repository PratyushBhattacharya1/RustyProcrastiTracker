use pt_core::{BuildReport, Date, Day, MergeError, Tree, TreeBuilder};

fn date(s: &str) -> Date {
    s.parse().unwrap()
}

fn day(on: &str, minute: u16, secs: u32) -> Day {
    Day {
        first_minute: minute,
        active_seconds: secs,
        keys: secs / 10,
        ..Day::new(date(on))
    }
}

fn names(tree: &Tree, ids: &[pt_core::NodeId]) -> Vec<String> {
    ids.iter()
        .map(|&id| tree.node(id).name().to_owned())
        .collect()
}

/// A saved tree: built, then its changes cleared, as if storage had just written it.
fn saved(build: impl FnOnce(&mut Tree)) -> Tree {
    let mut tree = Tree::new();
    build(&mut tree);
    tree.clear_changes();
    tree
}

#[test]
fn paths_insert_once_and_children_stay_sorted() {
    let mut tree = Tree::new();
    let a = tree.insert_path(&["chrome", "github.com", "Issues"]);
    let b = tree.insert_path(&["chrome", "github.com", "Issues"]);
    assert_eq!(a, b);
    tree.insert_path(&["chrome", "docs.rs"]);
    tree.insert_path(&["chrome", "zed.dev"]);
    tree.insert_path(&["code"]);
    let chrome = tree.child(tree.root(), "chrome").unwrap();
    assert_eq!(
        names(&tree, tree.node(chrome).children()),
        ["docs.rs", "github.com", "zed.dev"]
    );
    assert_eq!(tree.path(a), ["chrome", "github.com", "Issues"]);
    assert_eq!(tree.find_path(&["chrome", "github.com", "Issues"]), Some(a));
    assert_eq!(tree.find_path(&["chrome", "nope"]), None);
    assert_eq!(tree.find_path::<&str>(&[]), Some(tree.root()));
    assert_eq!(tree.node_count(), 7);
    let keys: Vec<u32> = tree.ids().map(|id| tree.node(id).key()).collect();
    assert_eq!(keys, [1, 2, 3, 4, 5, 6, 7]);
    // Preorder, siblings by name.
    let order: Vec<&str> = tree
        .descendants(tree.root())
        .map(|id| tree.node(id).name())
        .collect();
    assert_eq!(
        order,
        [
            "",
            "chrome",
            "docs.rs",
            "github.com",
            "Issues",
            "zed.dev",
            "code"
        ]
    );
}

#[test]
fn days_add_up_per_date_and_keep_the_first_minute() {
    let mut tree = Tree::new();
    let n = tree.insert_path(&["code"]);
    tree.add_day(n, day("2026-12-19", 600, 30));
    tree.add_day(n, day("2026-12-17", 500, 10));
    tree.add_day(n, day("2026-12-19", 700, 5));
    let days = tree.node(n).days();
    assert_eq!(days.len(), 2);
    assert_eq!(days[0].date, date("2026-12-17"));
    assert_eq!(days[1].active_seconds, 35);
    assert_eq!(days[1].first_minute, 600);
    assert_eq!(days[1].keys, 3);
    assert_eq!(
        tree.remove_day(n, date("2026-12-17"))
            .unwrap()
            .active_seconds,
        10
    );
    assert_eq!(tree.remove_day(n, date("2026-12-17")), None);
    assert!(tree.node(n).day(date("2026-12-19")).is_some());
}

#[test]
fn tags_are_inherited_and_tracked_as_changes() {
    let mut tree = saved(|t| {
        t.insert_path(&["chrome", "github.com", "Issues"]);
    });
    let chrome = tree.find_path(&["chrome"]).unwrap();
    let issues = tree.find_path(&["chrome", "github.com", "Issues"]).unwrap();
    assert_eq!(tree.effective_tag(issues), 0);
    tree.set_tag(chrome, 3);
    assert_eq!(tree.effective_tag(issues), 3);
    tree.set_tag(issues, 1);
    assert_eq!(tree.effective_tag(issues), 1);
    tree.set_hidden(issues, true);
    assert!(tree.node(issues).is_hidden());
    assert_eq!(tree.changes().nodes().collect::<Vec<_>>(), [chrome, issues]);
    // Setting what is already there isn't a change.
    tree.clear_changes();
    tree.set_tag(chrome, 3);
    tree.set_hidden(issues, true);
    assert!(tree.changes().is_empty());
}

#[test]
fn new_tree_counts_as_all_changed_until_cleared() {
    let mut tree = Tree::new();
    assert!(tree.changes().everything());
    let n = tree.insert_path(&["a"]);
    tree.add_day(n, day("2026-12-19", 0, 1));
    assert!(tree.changes().everything());
    assert_eq!(tree.changes().nodes().len(), 0);
    tree.clear_changes();
    assert!(tree.changes().is_empty());
    tree.mark_everything_changed();
    assert!(tree.changes().everything());
}

#[test]
fn changes_track_days_and_removals() {
    let mut tree = saved(|t| {
        let n = t.insert_path(&["a", "b"]);
        t.add_day(n, day("2026-12-18", 0, 100));
        t.insert_path(&["a", "c"]);
    });
    let a = tree.find_path(&["a"]).unwrap();
    let b = tree.find_path(&["a", "b"]).unwrap();
    let c = tree.find_path(&["a", "c"]).unwrap();
    let (a_key, b_key) = (tree.node(a).key(), tree.node(b).key());

    tree.add_day(b, day("2026-12-19", 0, 5));
    tree.remove_day(b, date("2026-12-18"));
    tree.add_day(c, day("2026-12-19", 0, 5));
    let changes = tree.changes();
    assert_eq!(
        changes.days().collect::<Vec<_>>(),
        [(b, date("2026-12-19")), (c, date("2026-12-19"))]
    );
    assert_eq!(
        changes.removed_days().collect::<Vec<_>>(),
        [(b, date("2026-12-18"))]
    );

    // Removing a subtree drops its pending day changes and lists every key.
    assert!(tree.remove(a));
    let changes = tree.changes();
    assert_eq!(changes.days().len(), 0);
    assert_eq!(changes.removed_days().len(), 0);
    let mut removed: Vec<u32> = changes.removed_nodes().collect();
    removed.sort();
    assert_eq!(removed.len(), 3);
    assert!(removed.contains(&a_key) && removed.contains(&b_key));
    assert_eq!(tree.node_count(), 1);
    assert!(tree.get(b).is_none());
    assert!(!tree.remove(a), "already gone");
    assert!(!tree.remove(tree.root()), "the root stays");
}

#[test]
fn keys_are_never_reused() {
    let mut tree = Tree::new();
    let a = tree.insert_path(&["a"]);
    let a_key = tree.node(a).key();
    tree.remove(a);
    let again = tree.insert_path(&["a"]);
    assert_ne!(tree.node(again).key(), a_key);
    assert_ne!(again, a);
}

#[test]
fn merge_into_moves_days_and_children_and_merges_same_names() {
    let mut tree = saved(|t| {
        let x = t.insert_path(&["src", "shared", "deep"]);
        t.add_day(x, day("2026-12-19", 10, 50));
        let only = t.insert_path(&["src", "only-in-src"]);
        t.set_tag(only, 4);
        let s = t.find_path(&["src"]).unwrap();
        t.add_day(s, day("2026-12-19", 5, 7));
        let y = t.insert_path(&["dst", "shared", "deep"]);
        t.add_day(y, day("2026-12-19", 20, 30));
        let d = t.find_path(&["dst"]).unwrap();
        t.add_day(d, day("2026-12-18", 0, 1));
    });
    let src = tree.find_path(&["src"]).unwrap();
    let dst = tree.find_path(&["dst"]).unwrap();
    let only = tree.find_path(&["src", "only-in-src"]).unwrap();
    let src_shared = tree.find_path(&["src", "shared"]).unwrap();
    tree.merge_into(src, dst).unwrap();

    assert!(tree.get(src).is_none());
    assert!(tree.get(src_shared).is_none());
    assert_eq!(names(&tree, tree.node(tree.root()).children()), ["dst"]);
    assert_eq!(
        names(&tree, tree.node(dst).children()),
        ["only-in-src", "shared"]
    );
    // The moved child keeps its identity and tag.
    assert_eq!(tree.find_path(&["dst", "only-in-src"]), Some(only));
    assert_eq!(tree.node(only).tag(), 4);
    let deep = tree.find_path(&["dst", "shared", "deep"]).unwrap();
    let rec = tree.node(deep).day(date("2026-12-19")).unwrap();
    assert_eq!((rec.active_seconds, rec.first_minute), (80, 20));
    assert_eq!(tree.node(dst).days().len(), 2);

    let changes = tree.changes();
    assert!(
        changes.nodes().any(|n| n == only),
        "moved node has a new parent"
    );
    assert_eq!(
        changes.removed_nodes().len(),
        3,
        "src, src/shared, src/shared/deep"
    );
    assert!(changes.days().any(|(n, _)| n == deep));
    assert_eq!(tree.node_count(), 5);
}

#[test]
fn merge_into_refuses_what_would_break_the_tree() {
    let mut tree = Tree::new();
    let a = tree.insert_path(&["a"]);
    let ab = tree.insert_path(&["a", "b"]);
    let root = tree.root();
    assert_eq!(tree.merge_into(a, a), Err(MergeError::SameNode));
    assert_eq!(tree.merge_into(root, a), Err(MergeError::Root));
    assert_eq!(tree.merge_into(a, ab), Err(MergeError::IntoOwnSubtree));
    // Merging dissolves the source into the target: "b" had nothing, so nothing moves.
    tree.merge_into(ab, root).unwrap();
    assert_eq!(tree.merge_into(ab, a), Err(MergeError::Removed));
    assert_eq!(names(&tree, tree.node(root).children()), ["a"]);
    assert_eq!(tree.node_count(), 2);
}

#[test]
fn merge_tree_adds_days_and_creates_untagged_nodes() {
    let mut ours = saved(|t| {
        let n = t.insert_path(&["code", "main.rs"]);
        t.add_day(n, day("2026-12-19", 9, 100));
    });
    let mut theirs = Tree::new();
    let n = theirs.insert_path(&["code", "main.rs"]);
    theirs.add_day(n, day("2026-12-19", 3, 50));
    let new = theirs.insert_path(&["games", "level"]);
    theirs.add_day(new, day("2026-12-18", 0, 400));
    let games = theirs.find_path(&["games"]).unwrap();
    theirs.set_tag(games, 2);

    ours.merge_tree(&theirs);
    let main = ours.find_path(&["code", "main.rs"]).unwrap();
    let rec = ours.node(main).day(date("2026-12-19")).unwrap();
    assert_eq!((rec.active_seconds, rec.first_minute), (150, 9));
    let games = ours.find_path(&["games"]).unwrap();
    assert_eq!(ours.node(games).tag(), 0);
    assert_eq!(
        ours.node(ours.find_path(&["games", "level"]).unwrap())
            .days()[0]
            .active_seconds,
        400
    );
}

#[test]
fn cull_moves_short_leaf_days_up_and_removes_emptied_leaves() {
    let mut tree = saved(|t| {
        let parent = t.insert_path(&["app"]);
        t.add_day(parent, day("2026-12-19", 100, 40));
        let leaf = t.insert_path(&["app", "doc"]);
        t.add_day(leaf, day("2026-12-19", 200, 100)); // short: into the parent's record
        t.add_day(leaf, day("2026-12-18", 300, 120)); // short: becomes the parent's record
        t.add_day(leaf, day("2026-12-17", 400, 900)); // long: stays
        let gone = t.insert_path(&["app", "brief"]);
        t.add_day(gone, day("2026-12-19", 500, 10)); // short, the leaf's only day
        t.insert_path(&["app", "empty"]); // no days at all
    });
    let app = tree.find_path(&["app"]).unwrap();
    let doc = tree.find_path(&["app", "doc"]).unwrap();
    let stats = tree.cull(300);
    assert_eq!(stats.days_moved, 3);
    assert_eq!(stats.nodes_removed, 2);
    assert_eq!(names(&tree, tree.node(app).children()), ["doc"]);
    let days = tree.node(app).days();
    assert_eq!(days.len(), 2);
    assert_eq!(
        (days[0].date, days[0].active_seconds, days[0].first_minute),
        (date("2026-12-18"), 120, 300)
    );
    assert_eq!((days[1].active_seconds, days[1].first_minute), (150, 100));
    assert_eq!(tree.node(doc).days().len(), 1);

    let changes = tree.changes();
    assert_eq!(changes.removed_nodes().len(), 2);
    assert_eq!(
        changes.removed_days().collect::<Vec<_>>(),
        [(doc, date("2026-12-18")), (doc, date("2026-12-19"))]
    );
    assert_eq!(changes.days().filter(|&(n, _)| n == app).count(), 2);

    // A second pass changes nothing.
    tree.clear_changes();
    assert_eq!(tree.cull(300), Default::default());
    assert!(tree.changes().is_empty());
}

#[test]
fn cull_cascades_up_but_never_touches_the_root() {
    let mut tree = saved(|t| {
        let leaf = t.insert_path(&["a", "b", "c"]);
        t.add_day(leaf, day("2026-12-19", 1, 30));
        let other = t.insert_path(&["solo"]);
        t.add_day(other, day("2026-12-19", 2, 20));
    });
    let stats = tree.cull(300);
    // c moves into b, b (now a leaf) into a, a into the root; solo into the root.
    assert_eq!(stats.nodes_removed, 4);
    assert_eq!(tree.node_count(), 1);
    let root_days = tree.node(tree.root()).days();
    assert_eq!(root_days.len(), 1);
    assert_eq!(root_days[0].active_seconds, 50);
}

#[test]
fn cull_threshold_zero_only_drops_empty_leaves() {
    let mut tree = saved(|t| {
        let n = t.insert_path(&["a"]);
        t.add_day(n, day("2026-12-19", 0, 0));
        t.insert_path(&["b"]);
    });
    let stats = tree.cull(0);
    assert_eq!(
        stats,
        pt_core::CullStats {
            days_moved: 0,
            nodes_removed: 1
        }
    );
    assert!(tree.find_path(&["a"]).is_some());
}

#[test]
fn shape_counts_the_tree() {
    let mut tree = Tree::new();
    let a = tree.insert_path(&["a", "b"]);
    tree.insert_path(&["a", "c", "d"]);
    tree.add_day(a, day("2026-12-19", 0, 60));
    tree.add_day(a, day("2026-12-18", 0, 40));
    let s = tree.shape();
    assert_eq!(
        (s.nodes, s.leaves, s.one_child, s.multi_child),
        (5, 2, 2, 1)
    );
    assert_eq!((s.days, s.max_depth, s.active_seconds), (2, 4, 100));
}

#[test]
fn builder_assembles_rows_in_any_order() {
    // Children may come before their parents; days come after their node.
    let mut b = TreeBuilder::new(10, "(root)", false);
    b.node(12, Some(11), "child", 2, true);
    b.node(11, Some(10), "parent", 0, false);
    b.day(12, day("2026-12-19", 0, 5));
    b.day(99, day("2026-12-19", 0, 5)); // no such node
    b.day(12, day("2026-12-17", 0, 5));
    b.day(12, day("2026-12-19", 0, 5));
    let (tree, report) = b.build();
    assert_eq!(
        report,
        BuildReport {
            merged_days: 1,
            stray_days: 1,
            ..BuildReport::default()
        }
    );
    let child = tree.find_path(&["parent", "child"]).unwrap();
    let node = tree.node(child);
    assert_eq!((node.key(), node.tag(), node.is_hidden()), (12, 2, true));
    assert_eq!(node.days().len(), 2);
    assert_eq!(node.days()[1].active_seconds, 10);
    assert_eq!(tree.node(tree.root()).name(), "(root)");
    // Only the repair counts as a change; new nodes get keys past the highest one.
    assert_eq!(
        tree.changes().days().collect::<Vec<_>>(),
        [(child, date("2026-12-19"))]
    );
    let mut tree = tree;
    let n = tree.insert_path(&["new"]);
    assert_eq!(tree.node(n).key(), 13);
}

#[test]
fn builder_repairs_orphans_loops_duplicates() {
    let mut b = TreeBuilder::new(1, "", false);
    b.node(2, Some(99), "orphan", 0, false); // parent missing
    b.node(3, Some(4), "loop-a", 0, false); // 3 and 4 point at each other
    b.node(4, Some(3), "loop-b", 0, false);
    b.node(5, Some(5), "self", 0, false); // its own parent
    b.node(2, Some(1), "duplicate key", 0, false);
    // Two siblings named "dup", each with a child "x", one with a day for the same date.
    b.node(6, Some(1), "dup", 1, false);
    b.node(7, Some(1), "dup", 0, false);
    b.node(8, Some(6), "x", 0, false);
    b.node(9, Some(7), "x", 0, false);
    b.node(10, Some(9), "deeper", 0, false);
    b.day(8, day("2026-12-19", 0, 10));
    b.day(9, day("2026-12-19", 0, 15));
    let (tree, report) = b.build();
    assert_eq!(
        report,
        BuildReport {
            duplicate_keys: 1,
            rekeyed: 0,
            orphans: 3,
            merged_siblings: 2,
            merged_days: 1,
            stray_days: 0,
        }
    );
    assert_eq!(
        names(&tree, tree.node(tree.root()).children()),
        ["dup", "loop-a", "orphan", "self"]
    );
    assert!(tree.find_path(&["loop-a", "loop-b"]).is_some());
    let x = tree.find_path(&["dup", "x"]).unwrap();
    assert_eq!(tree.node(x).days()[0].active_seconds, 25);
    assert!(tree.find_path(&["dup", "x", "deeper"]).is_some());
    assert_eq!(tree.node(tree.find_path(&["dup"]).unwrap()).tag(), 1);
    assert_eq!(tree.node_count(), 8);
    // The repairs are changes to save: reparented nodes and the merged-away siblings.
    let changes = tree.changes();
    assert_eq!(changes.removed_nodes().collect::<Vec<_>>(), [7, 9]);
    assert!(changes.nodes().count() >= 4);
}

#[test]
fn builder_gives_keys_too_big_to_keep_new_ones() {
    let mut b = TreeBuilder::new(1, "", false);
    b.node(u32::MAX, Some(1), "top", 0, false);
    b.node(u32::MAX - 1, Some(u32::MAX), "child", 0, false);
    b.node(5, Some(1), "small", 0, false);
    b.day(u32::MAX, day("2026-12-19", 0, 10));
    let (mut tree, report) = b.build();
    assert_eq!(report.rekeyed, 2);
    assert!(
        tree.changes().everything(),
        "storage has to rewrite the moved rows"
    );
    let top = tree.find_path(&["top"]).unwrap();
    assert_eq!(tree.node(top).days().len(), 1);
    assert!(tree.find_path(&["top", "child"]).is_some());
    let mut keys: Vec<u32> = tree.ids().map(|id| tree.node(id).key()).collect();
    keys.sort();
    assert_eq!(keys, [1, 5, 6, 7]);
    // New nodes still get keys.
    let n = tree.insert_path(&["new"]);
    assert_eq!(tree.node(n).key(), 8);
}

#[test]
fn builder_for_a_new_tree_counts_everything_as_changed() {
    let mut b = TreeBuilder::new(1, "", true);
    b.node(2, Some(1), "a", 0, false);
    b.node(3, Some(1), "a", 0, false);
    let (tree, report) = b.build();
    assert_eq!(report.merged_siblings, 1);
    assert!(tree.changes().everything());
    assert_eq!(tree.node_count(), 2);
}
