use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use pt_core::{Database, Date, Day, Interval, NodeId, Rgb, Settings, Span, Tree};
use pt_gen::{Preset, generate};
use pt_legacy::compare::{CompareOptions, compare};
use pt_legacy::{DayStamp, cull};
use pt_store::{
    DB_FILE, Error, LEGACY_FILE, Origin, Store, export_database, export_legacy, import_legacy,
    legacy, open_or_import, read_database, schema,
};

/// A fresh folder under the system temp folder, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("pt-store-test-{}-{n}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn generated(preset: Preset) -> pt_legacy::Database {
    generate(&preset.config(7, DayStamp::from_ymd(2026, 12, 19).unwrap()))
}

fn date(s: &str) -> Date {
    s.parse().unwrap()
}

fn sample(on: &str, secs: u32) -> Day {
    Day {
        first_minute: 600,
        active_seconds: secs,
        keys: 3,
        ..Day::new(date(on))
    }
}

/// Saves, reopens and loads, checking the load needed no repairs.
fn reload(path: &Path) -> Database {
    let mut store = Store::open(path).unwrap();
    let (db, report) = store.load().unwrap();
    assert!(report.is_clean(), "{report:?}");
    db
}

fn assert_same(expected: &pt_legacy::Database, actual: &pt_legacy::Database) {
    let c = compare(expected, actual, CompareOptions::default());
    assert!(c.is_identical(), "{}", c.summary(10));
}

/// Takes out what schema version 6 added, to fake an older file.
/// Takes out what versions 6 and 7 added.
fn to_version_5(conn: &rusqlite::Connection) {
    to_version_6(conn);
    conn.execute_batch("DROP VIEW interval_records; DROP TABLE intervals;")
        .unwrap();
}

fn to_version_6(conn: &rusqlite::Connection) {
    conn.execute_batch(
        "ALTER TABLE nodes DROP COLUMN daily_limit; ALTER TABLE tags DROP COLUMN daily_limit;",
    )
    .unwrap();
}

fn interval(node: NodeId, day: &str, start: i64, seconds: u32) -> Interval {
    Interval {
        node,
        day: date(day),
        span: Span { start, seconds },
    }
}

/// The intervals of every day, as paths, days, starts and lengths.
fn intervals(store: &Store, tree: &Tree) -> Vec<(String, String, i64, u32)> {
    store
        .intervals(tree, &(Date::MIN..=Date::MAX))
        .unwrap()
        .iter()
        .map(|i| {
            let path = tree.path(i.node).join("/");
            (path, i.day.to_string(), i.span.start, i.span.seconds)
        })
        .collect()
}

/// Checks the declared foreign keys hold, though the store doesn't enforce them.
fn assert_consistent(store: &Store) {
    let conn = store.connection();
    let broken: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(broken, 0, "rows pointing at missing nodes");
    let roots: i64 = conn
        .query_row("SELECT count(*) FROM nodes WHERE parent IS NULL", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(roots, 1);
    let ok: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ok, "ok");
}

#[test]
fn generated_databases_round_trip_through_sqlite() {
    for preset in [Preset::Tiny, Preset::Year] {
        let dir = TempDir::new("round-trip");
        let original = generated(preset);
        let (mut db, report) = import_legacy(&original);
        assert!(report.is_clean(), "{report:?}");
        assert_eq!(
            report.culled,
            Default::default(),
            "pt-gen output is already culled"
        );
        let store = Store::create(&dir.path(DB_FILE), &mut db).unwrap();
        assert!(db.tree.changes().is_empty());
        assert_consistent(&store);
        drop(store);

        let loaded = reload(&dir.path(DB_FILE));
        assert_eq!(loaded.settings, db.settings);
        assert_eq!(loaded.tree.shape(), db.tree.shape());
        assert!(loaded.tree.changes().is_empty());
        let (exported, export_report) = export_legacy(&loaded);
        assert_eq!(export_report, Default::default());
        assert_same(&original, &exported);
    }
}

/// Sorts every child list by name, the order the Rust tree keeps, so the legacy
/// culling model visits children in the same order.
fn sort_children(root: &mut pt_legacy::Node) {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        node.children.sort_by(|a, b| a.name.cmp(&b.name));
        stack.extend(node.children.iter_mut());
    }
}

/// Adds work for the load-time culling to a generated (already culled) tree: new
/// leaves with short days, and short days on existing leaves, some on dates their
/// parent has a record for and some not.
fn add_cullable_days(root: &mut pt_legacy::Node) {
    let mut n = 0u32;
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        n += 1;
        let first = node.days.first().map(|d| d.day);
        if let Some(day) = first {
            if n.is_multiple_of(7) {
                let mut leaf = pt_legacy::Node::new(&format!("short {n}"));
                for (i, secs) in [(0, 30), (1, 299), (2, 300), (40, 10)] {
                    leaf.days.push(pt_legacy::Day {
                        day: day.add_days(-i).unwrap(),
                        first_minute: (n % 1400) as u16,
                        active_seconds: secs,
                        keys: 2,
                        ..pt_legacy::Day::default()
                    });
                }
                node.children.push(leaf);
            }
            if n.is_multiple_of(11) {
                // Only short days, one level down: both levels cull away.
                let mut sub = pt_legacy::Node::new("sub");
                sub.days.push(pt_legacy::Day {
                    day,
                    first_minute: 7,
                    active_seconds: 100,
                    left_clicks: 1,
                    ..pt_legacy::Day::default()
                });
                let mut brief = pt_legacy::Node::new(&format!("brief {n}"));
                brief.days.push(pt_legacy::Day {
                    day: day.add_days(-3).unwrap(),
                    active_seconds: 50,
                    ..pt_legacy::Day::default()
                });
                brief.children.push(sub);
                node.children.push(brief);
            }
            if n.is_multiple_of(5) && node.children.is_empty() {
                node.days.push(pt_legacy::Day {
                    day: day.add_days(-500).unwrap(),
                    active_seconds: 15,
                    ..pt_legacy::Day::default()
                });
            }
        }
        stack.extend(node.children.iter_mut());
    }
}

#[test]
fn import_culls_exactly_like_the_cpp_load() {
    let mut original = generated(Preset::Year);
    add_cullable_days(&mut original.root);

    let mut expected = original.clone();
    sort_children(&mut expected.root);
    cull::apply_load_culling(&mut expected.root, original.prefs[pt_legacy::pref::CULL]);

    let (db, report) = import_legacy(&original);
    assert!(report.culled.days_moved > 100, "{:?}", report.culled);
    assert!(report.culled.nodes_removed > 10, "{:?}", report.culled);
    assert_same(&expected, &export_legacy(&db).0);
}

#[test]
fn saves_write_only_what_changed() {
    let dir = TempDir::new("incremental");
    let path = dir.path(DB_FILE);
    let (mut db, _) = import_legacy(&generated(Preset::Tiny));
    let mut store = Store::create(&path, &mut db).unwrap();
    let nodes_before = db.tree.node_count();

    // A minute of tracking: two samples on an existing node, one on a new path.
    let existing = db
        .tree
        .ids()
        .find(|&id| db.tree.node(id).is_leaf())
        .unwrap();
    let existing_path: Vec<String> = db
        .tree
        .path(existing)
        .iter()
        .map(|s| s.to_string())
        .collect();
    db.tree.add_day(existing, sample("2026-12-20", 5));
    db.tree.add_day(existing, sample("2026-12-20", 5));
    let new = db.tree.insert_path(&["newapp", "A new window"]);
    db.tree.add_day(new, sample("2026-12-20", 5));
    let stats = store.save(&mut db).unwrap();
    assert_eq!((stats.nodes_written, stats.days_written), (2, 2));
    assert_eq!((stats.nodes_deleted, stats.days_deleted), (0, 0));
    assert!(!stats.settings_written);
    assert!(db.tree.changes().is_empty());
    // Nothing new: nothing written.
    assert_eq!(store.save(&mut db).unwrap(), Default::default());
    assert_consistent(&store);
    drop(store);

    let loaded = reload(&path);
    assert_eq!(loaded.tree.node_count(), nodes_before + 2);
    let again = loaded.tree.find_path(&existing_path).unwrap();
    assert_eq!(
        loaded
            .tree
            .node(again)
            .day(date("2026-12-20"))
            .unwrap()
            .active_seconds,
        10
    );
    let new_again = loaded.tree.find_path(&["newapp", "A new window"]).unwrap();
    assert_eq!(loaded.tree.node(new_again).key(), db.tree.node(new).key());
    assert_same(&export_legacy(&db).0, &export_legacy(&loaded).0);
}

#[test]
fn edits_persist_removals_merges_tags_and_culling() {
    let dir = TempDir::new("edits");
    let path = dir.path(DB_FILE);
    let (mut db, _) = import_legacy(&generated(Preset::Tiny));
    let mut store = Store::create(&path, &mut db).unwrap();

    let tree = &mut db.tree;
    let top: Vec<_> = tree.node(tree.root()).children().to_vec();
    assert!(top.len() >= 4);
    let removed_days = tree
        .descendants(top[0])
        .map(|id| tree.node(id).days().len())
        .sum::<usize>();
    tree.remove(top[0]);
    tree.merge_into(top[1], top[2]).unwrap();
    tree.set_tag(top[3], 5);
    tree.set_hidden(top[3], true);
    let short = tree.insert_path(&["brief visit"]);
    tree.add_day(short, sample("2026-12-20", 10));
    let culled = tree.cull(300);
    assert_eq!(culled.nodes_removed, 1);
    let stats = store.save(&mut db).unwrap();
    assert!(stats.nodes_deleted > 2, "{stats:?}");
    assert!(stats.days_deleted >= removed_days, "{stats:?}");
    assert_consistent(&store);
    drop(store);

    let loaded = reload(&path);
    assert_same(&export_legacy(&db).0, &export_legacy(&loaded).0);
    assert_eq!(loaded.tree.node_count(), db.tree.node_count());
    let root_today = loaded.tree.node(loaded.tree.root()).day(date("2026-12-20"));
    assert_eq!(root_today.map(|d| d.active_seconds), Some(10));
}

#[test]
fn settings_and_tags_persist() {
    let dir = TempDir::new("settings");
    let path = dir.path(DB_FILE);
    let mut db = Database::default();
    let mut store = Store::create(&path, &mut db).unwrap();
    db.settings.day_start_hour = 4;
    db.settings.controller_counts_as_input = true;
    db.settings.tags[3].name = "reading ✓".into();
    db.settings.tags[3].color = pt_core::Rgb::new(1, 2, 3);
    let stats = store.save(&mut db).unwrap();
    assert!(stats.settings_written);
    assert!(!store.save(&mut db).unwrap().settings_written);
    drop(store);
    assert_eq!(reload(&path).settings, db.settings);
}

#[test]
fn a_failed_save_keeps_its_changes_for_the_next_try() {
    let dir = TempDir::new("failed-save");
    let path = dir.path(DB_FILE);
    let mut db = Database::default();
    let mut store = Store::create(&path, &mut db).unwrap();
    store
        .connection()
        .busy_timeout(std::time::Duration::ZERO)
        .unwrap();
    let n = db.tree.insert_path(&["app"]);
    db.tree.add_day(n, sample("2026-12-20", 50));

    let blocker = rusqlite::Connection::open(&path).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(matches!(store.save(&mut db), Err(Error::Sqlite(_))));
    assert!(!db.tree.changes().is_empty());
    blocker.execute_batch("ROLLBACK").unwrap();
    drop(blocker);

    let stats = store.save(&mut db).unwrap();
    assert_eq!((stats.nodes_written, stats.days_written), (1, 1));
    drop(store);
    assert!(reload(&path).tree.find_path(&["app"]).is_some());
}

#[test]
fn refuses_files_that_are_not_ours_or_too_new() {
    let dir = TempDir::new("schema");
    let other = dir.path("other.sqlite");
    let conn = rusqlite::Connection::open(&other).unwrap();
    conn.execute_batch("CREATE TABLE t (x)").unwrap();
    drop(conn);
    assert!(matches!(Store::open(&other), Err(Error::NotOurs)));

    let garbage = dir.path("garbage.sqlite");
    std::fs::write(&garbage, vec![0x42u8; 4096]).unwrap();
    assert!(matches!(Store::open(&garbage), Err(Error::NotOurs)));

    let newer = dir.path("newer.sqlite");
    let mut db = Database::default();
    drop(Store::create(&newer, &mut db).unwrap());
    let conn = rusqlite::Connection::open(&newer).unwrap();
    conn.pragma_update(None, "user_version", schema::SCHEMA_VERSION + 1)
        .unwrap();
    drop(conn);
    assert!(
        matches!(Store::open(&newer), Err(Error::NewerSchema(version)) if version == schema::SCHEMA_VERSION + 1)
    );

    let store = Store::open(&dir.path("fresh.sqlite")).unwrap();
    let conn = store.connection();
    let app_id: i64 = conn
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .unwrap();
    assert_eq!(app_id, schema::APPLICATION_ID);
    let mode: String = conn
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
}

#[test]
fn create_never_overwrites_and_replaces_leftovers() {
    let dir = TempDir::new("create");
    let path = dir.path(DB_FILE);
    std::fs::write(dir.path("db.sqlite.tmp"), b"left over from a crash").unwrap();
    let mut db = Database::default();
    drop(Store::create(&path, &mut db).unwrap());
    assert!(!dir.path("db.sqlite.tmp").exists());
    assert!(matches!(
        Store::create(&path, &mut db),
        Err(Error::Exists(_))
    ));
    // An empty database loads as a tree with just its root.
    let loaded = reload(&path);
    assert_eq!(loaded.tree.node_count(), 1);
}

#[test]
fn first_run_imports_the_cpp_database_once_and_leaves_it_alone() {
    let dir = TempDir::new("first-run");
    let legacy_path = dir.path(LEGACY_FILE);
    let original = generated(Preset::Tiny);
    pt_legacy::write_file(&original, &legacy_path).unwrap();
    let legacy_bytes = std::fs::read(&legacy_path).unwrap();

    let opened = open_or_import(&dir.0).unwrap();
    assert!(matches!(opened.origin, Origin::Imported(ref r) if r.is_clean()));
    assert_same(&original, &export_legacy(&opened.db).0);
    let imported_from: String = opened
        .store
        .connection()
        .query_row(
            "SELECT value FROM meta WHERE key = 'imported_from'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(imported_from, "db.PT");
    drop(opened);

    let reopened = open_or_import(&dir.0).unwrap();
    assert!(matches!(reopened.origin, Origin::Opened(ref r) if r.is_clean()));
    assert_eq!(reopened.culled, Default::default());
    assert_same(&original, &export_legacy(&reopened.db).0);
    assert_eq!(std::fs::read(&legacy_path).unwrap(), legacy_bytes);

    let empty = TempDir::new("first-run-empty");
    let created = open_or_import(&empty.0).unwrap();
    assert!(matches!(created.origin, Origin::Created));
    assert_eq!(created.db.settings, Settings::default());
    assert!(empty.path(DB_FILE).exists());
}

#[test]
fn unreadable_cpp_database_is_an_error_not_a_fresh_start() {
    let dir = TempDir::new("bad-legacy");
    std::fs::write(dir.path(LEGACY_FILE), b"not a database").unwrap();
    assert!(matches!(open_or_import(&dir.0), Err(Error::Legacy(_))));
    assert!(!dir.path(DB_FILE).exists());
}

#[test]
fn backup_is_a_loadable_copy() {
    let dir = TempDir::new("backup");
    let (mut db, _) = import_legacy(&generated(Preset::Tiny));
    let store = Store::create(&dir.path(DB_FILE), &mut db).unwrap();
    let backup = dir.path("backup.sqlite");
    store.backup_to(&backup).unwrap();
    assert!(matches!(store.backup_to(&backup), Err(Error::Exists(_))));
    assert_same(&export_legacy(&db).0, &export_legacy(&reload(&backup)).0);
}

#[test]
fn import_repairs_what_old_or_damaged_files_hold() {
    let mut original = pt_legacy::Database::default();
    let day = |stamp: DayStamp, secs| pt_legacy::Day {
        day: stamp,
        active_seconds: secs,
        ..pt_legacy::Day::default()
    };
    let d1 = DayStamp::from_ymd(2026, 12, 18).unwrap();
    let mut a1 = pt_legacy::Node::new("dup");
    a1.days.push(day(d1, 400));
    let mut a2 = pt_legacy::Node::new("dup");
    a2.days.push(day(d1, 500));
    a2.tag = 99; // no such tag
    let mut ansi = pt_legacy::Node {
        name: b"caf\xe9 \x93menu\x94".to_vec(), // Windows-1252, not UTF-8
        ..pt_legacy::Node::default()
    };
    ansi.days.push(day(d1, 600));
    ansi.days.push(day(DayStamp(0), 600)); // no such date
    original.root.children = vec![a1, a2, ansi];

    let (db, report) = import_legacy(&original);
    assert_eq!(report.repaired_names, 1);
    assert_eq!(report.invalid_tags, 1);
    assert_eq!(report.invalid_dates, 1);
    assert_eq!(report.repairs.merged_siblings, 1);
    assert_eq!(report.repairs.merged_days, 1);
    let dup = db.tree.find_path(&["dup"]).unwrap();
    assert_eq!(db.tree.node(dup).days()[0].active_seconds, 900);
    assert!(db.tree.find_path(&["café “menu”"]).is_some());
}

#[test]
fn decoding_keeps_utf8_and_reads_stray_bytes_as_windows_1252() {
    let mut repaired = 0;
    assert!(matches!(
        legacy::decode("naïve ✓".as_bytes(), &mut repaired),
        std::borrow::Cow::Borrowed(_)
    ));
    assert_eq!(repaired, 0);
    // A title cut in the middle of a UTF-8 sequence keeps everything before it.
    let mut cut = "tab ✓".as_bytes().to_vec();
    cut.pop();
    assert_eq!(legacy::decode(&cut, &mut repaired), "tab \u{e2}\u{0153}");
    assert_eq!(
        legacy::decode(b"\x80\x81\x9f\xff", &mut repaired),
        "€\u{81}Ÿÿ"
    );
    assert_eq!(repaired, 2);
}

#[test]
fn upgrades_version_one_without_losing_tag_assignments() {
    let dir = TempDir::new("v1-tags");
    let path = dir.path(DB_FILE);
    let mut db = Database::default();
    let node = db.tree.insert_path(&["sample"]);
    db.tree.set_tag(node, 14);
    db.tree.add_day(node, sample("2021-01-02", 500));
    db.settings.tags[14].name = "Existing tag".into();
    let store = Store::create(&path, &mut db).unwrap();
    // V1 had no tracking rules table and required fifteen tag slots on read.
    let conn = store.connection();
    conn.execute_batch("DROP TABLE tracking_rules").unwrap();
    to_version_5(conn);
    conn.execute("DELETE FROM tags WHERE id = 3", []).unwrap();
    conn.pragma_update(None, "user_version", 1).unwrap();
    drop(store);

    let from_read_only = read_database(&path).unwrap();
    assert_eq!(from_read_only.settings.tags, db.settings.tags);
    let raw = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = raw
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 1);
    drop(raw);

    let mut store = Store::open(&path).unwrap();
    let version: i64 = store
        .connection()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, schema::SCHEMA_VERSION);
    let (loaded, report) = store.load().unwrap();
    assert!(report.is_clean());
    assert_eq!(loaded.settings.tags, db.settings.tags);
    let node = loaded.tree.find_path(&["sample"]).unwrap();
    assert_eq!(loaded.tree.node(node).tag(), 14);
    assert_eq!(loaded.tree.node(node).days()[0].active_seconds, 500);
}

#[test]
fn saves_added_and_removed_tag_slots_atomically() {
    let dir = TempDir::new("dynamic-tags");
    let path = dir.path(DB_FILE);
    let mut db = Database::default();
    let node = db.tree.insert_path(&["sample"]);
    let mut store = Store::create(&path, &mut db).unwrap();
    for i in 0..300 {
        db.add_tag(&format!("Project {i}"), Rgb::new(10, 20, 30))
            .unwrap();
    }
    let tag = db.settings.tags.len() - 1;
    db.tree.set_tag(node, tag);
    db.tree.add_day(node, sample("2021-01-02", 500));
    store.save(&mut db).unwrap();
    let stats = reload(&path);
    assert_eq!(stats.settings.tags[tag].name, "Project 299");
    assert_eq!(
        stats
            .tree
            .node(stats.tree.find_path(&["sample"]).unwrap())
            .tag(),
        tag
    );
    db.remove_tag(1);
    assert!(db.rename_tag(tag - 1, "Final project"));
    store.save(&mut db).unwrap();
    drop(store);
    let final_db = reload(&path);
    assert_eq!(final_db.settings.tags.len(), tag);
    assert_eq!(final_db.settings.tags[tag - 1].name, "Final project");
    assert_eq!(
        final_db
            .tree
            .node(final_db.tree.find_path(&["sample"]).unwrap())
            .tag(),
        tag - 1
    );
}

#[test]
fn export_skips_what_the_format_cannot_hold() {
    let mut db = Database::default();
    let n = db.tree.insert_path(&["old"]);
    db.tree.add_day(n, sample("1999-12-31", 500));
    db.tree.add_day(n, sample("2000-01-01", 500));
    db.settings.tags[0].name = "a tag name that is far too long for the old format".into();
    let extra = db.add_tag("Too many tags", Rgb::new(2, 3, 4)).unwrap();
    db.tree.set_tag(n, extra);
    let (legacy, report) = export_legacy(&db);
    assert_eq!(report.skipped_tags, ["Too many tags"]);
    assert_eq!(legacy.tags.len(), pt_legacy::MAX_TAGS);
    assert_eq!(legacy.root.children[0].tag, 0);
    assert_eq!(report.skipped_days, 1);
    assert_eq!(report.shortened_tag_names, 1);
    assert_eq!(legacy.root.children[0].days.len(), 1);
    assert_eq!(legacy.tags[0].name_bytes().len(), 31);
}

#[test]
fn an_empty_tree_round_trips() {
    let mut db = Database {
        settings: Settings::default(),
        tree: Tree::new(),
    };
    let (legacy, _) = export_legacy(&db);
    let (back, report) = import_legacy(&legacy);
    assert!(report.is_clean());
    assert_eq!(back.tree.node_count(), 1);
    let dir = TempDir::new("empty");
    drop(Store::create(&dir.path(DB_FILE), &mut db).unwrap());
    assert_eq!(reload(&dir.path(DB_FILE)).tree.node_count(), 1);
}

/// A database with keys far enough apart that a load splits its day records across
/// several readers, and how many day records it has.
fn spread_out_keys() -> (Database, usize) {
    let mut b = pt_core::TreeBuilder::new(1, "", true);
    let mut expected_days = 0;
    let mut key = 1u32;
    for i in 0..40u32 {
        let parent = key;
        key += 3_000 + i * 997;
        b.node(
            key,
            Some(if i.is_multiple_of(3) { 1 } else { parent }),
            &format!("node {i}"),
            0,
            false,
        );
        for d in 0..=(i % 5) {
            b.day(key, sample(&format!("2026-12-{:02}", 10 + d), 60 + i));
            expected_days += 1;
        }
    }
    // The highest key a load keeps, with a day on the root too.
    b.node(pt_core::MAX_KEY, Some(1), "last", 0, false);
    b.day(pt_core::MAX_KEY, sample("2026-12-01", 5));
    b.day(1, sample("2026-12-01", 7));
    expected_days += 2;
    let (tree, report) = b.build();
    assert!(report.is_clean(), "{report:?}");
    let db = Database {
        settings: Settings::default(),
        tree,
    };
    (db, expected_days)
}

#[test]
fn large_key_ranges_load_in_parallel_and_completely() {
    let (mut db, expected_days) = spread_out_keys();
    let dir = TempDir::new("parallel");
    let path = dir.path(DB_FILE);
    drop(Store::create(&path, &mut db).unwrap());
    let loaded = reload(&path);
    assert_eq!(loaded.tree.shape().days, expected_days);
    assert_eq!(loaded.tree.shape(), db.tree.shape());
    assert_same(&export_legacy(&db).0, &export_legacy(&loaded).0);
    let last = loaded.tree.find_path(&["last"]).unwrap();
    assert_eq!(loaded.tree.node(last).key(), pt_core::MAX_KEY);
}

#[test]
fn a_missing_root_row_gets_a_new_root_instead_of_an_empty_tree() {
    let dir = TempDir::new("missing-root");
    let path = dir.path(DB_FILE);
    let (mut db, _) = import_legacy(&generated(Preset::Tiny));
    drop(Store::create(&path, &mut db).unwrap());
    let root_days = db.tree.node(db.tree.root()).days().len();
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = OFF; DELETE FROM nodes WHERE parent IS NULL")
        .unwrap();
    drop(conn);

    // Startup loads, repairs and saves.
    let opened = open_or_import(&dir.0).unwrap();
    let Origin::Opened(report) = &opened.origin else {
        panic!("expected an existing database");
    };
    assert_eq!(report.repairs.rekeyed, 1, "{report:?}");
    assert!(report.repairs.orphans > 0, "{report:?}");
    assert_eq!(opened.db.tree.node_count(), db.tree.node_count());
    assert_consistent(&opened.store);
    drop(opened);

    // Only the old root's own day records are gone with it.
    let loaded = reload(&path);
    assert_eq!(loaded.tree.node_count(), db.tree.node_count());
    assert_eq!(loaded.tree.shape().days, db.tree.shape().days - root_days);
}

#[test]
fn a_daily_backup_restores_a_damaged_database() {
    use pt_store::backup::{daily_backup_path, latest_backup, restore_backup, write_daily_backup};

    let dir = TempDir::new("backup");
    // Longer than the cull setting, so loading keeps them.
    let mut opened = open_or_import(&dir.0).unwrap();
    let id = opened.db.tree.insert_path(&["app"]);
    opened.db.tree.add_day(id, sample("2026-12-19", 600));
    opened.store.save(&mut opened.db).unwrap();
    assert!(!opened.store.has_unsaved(&opened.db));

    let today = date("2026-12-19");
    write_daily_backup(&opened.store, &dir.0, date("2026-12-01")).unwrap();
    write_daily_backup(&opened.store, &dir.0, today).unwrap();
    // A second backup the same day replaces the first.
    let newest = write_daily_backup(&opened.store, &dir.0, today).unwrap();
    assert_eq!(newest, daily_backup_path(&dir.0, today));
    assert_eq!(
        latest_backup(&dir.0).unwrap(),
        Some((today, newest.clone()))
    );

    // Saved after the backup, so the restore loses it.
    opened.db.tree.add_day(id, sample("2026-12-20", 900));
    assert!(opened.store.has_unsaved(&opened.db));
    opened.store.save(&mut opened.db).unwrap();
    drop(opened);

    std::fs::write(dir.path(DB_FILE), b"not a database at all").unwrap();
    let error = open_or_import(&dir.0).err().unwrap();
    assert!(error.is_damage(), "{error}");

    let damaged = restore_backup(&dir.0, &newest).unwrap().unwrap();
    assert_eq!(damaged, dir.path("db_DAMAGED.sqlite"));
    assert_eq!(std::fs::read(&damaged).unwrap(), b"not a database at all");
    let opened = open_or_import(&dir.0).unwrap();
    let id = opened.db.tree.find_path(&["app"]).unwrap();
    assert_eq!(opened.db.tree.node(id).days(), [sample("2026-12-19", 600)]);
    drop(opened);

    // Restoring again keeps the first damaged file too.
    let again = restore_backup(&dir.0, &newest).unwrap().unwrap();
    assert_eq!(again, dir.path("db_DAMAGED_2.sqlite"));
    assert!(damaged.exists());
}

/// A database with one leaf, `app`, that has one day of 600 seconds, and its backup.
fn database_with_backup(dir: &TempDir) -> PathBuf {
    let mut opened = open_or_import(&dir.0).unwrap();
    let id = opened.db.tree.insert_path(&["app"]);
    opened.db.tree.add_day(id, sample("2026-12-19", 600));
    opened.store.save(&mut opened.db).unwrap();
    pt_store::backup::write_daily_backup(&opened.store, &dir.0, date("2026-12-19")).unwrap()
}

#[test]
fn a_log_without_its_database_is_kept_and_moved_aside_by_a_restore() {
    use pt_store::backup::restore_backup;

    let dir = TempDir::new("orphaned-log");
    let backup = database_with_backup(&dir);
    std::fs::remove_file(dir.path(DB_FILE)).unwrap();
    let log = dir.path(&format!("{DB_FILE}-wal"));
    std::fs::write(&log, b"changes not yet in the database").unwrap();

    // Nothing is created next to it, and nothing imported.
    let error = open_or_import(&dir.0).err().unwrap();
    assert!(
        matches!(&error, Error::OrphanedLog(p) if *p == log),
        "{error}"
    );
    assert!(error.is_damage());
    assert!(!dir.path(DB_FILE).exists());

    let moved_to = restore_backup(&dir.0, &backup).unwrap().unwrap();
    assert_eq!(moved_to, dir.path("db_DAMAGED.sqlite"));
    assert_eq!(
        std::fs::read(dir.path("db_DAMAGED.sqlite-wal")).unwrap(),
        b"changes not yet in the database"
    );
    assert!(!log.exists());
    let opened = open_or_import(&dir.0).unwrap();
    let id = opened.db.tree.find_path(&["app"]).unwrap();
    assert_eq!(opened.db.tree.node(id).days(), [sample("2026-12-19", 600)]);
}

/// A restore that can't move the write-ahead log away puts the database back.
#[cfg(windows)]
#[test]
fn a_restore_that_fails_halfway_leaves_the_folder_as_it_was() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = TempDir::new("restore-fails");
    let backup = database_with_backup(&dir);
    std::fs::write(dir.path(DB_FILE), b"damaged").unwrap();
    let log = dir.path(&format!("{DB_FILE}-wal"));
    std::fs::write(&log, b"log").unwrap();
    // Held open without delete sharing, as an antivirus scanner might, so it can't be
    // renamed.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&log)
        .unwrap();

    assert!(pt_store::backup::restore_backup(&dir.0, &backup).is_err());
    assert_eq!(std::fs::read(dir.path(DB_FILE)).unwrap(), b"damaged");
    assert!(!dir.path("db_DAMAGED.sqlite").exists());
    assert!(!dir.path(&format!("{DB_FILE}.restoring")).exists());
    drop(held);
    assert_eq!(std::fs::read(&log).unwrap(), b"log");
}

#[test]
fn settings_are_clamped_before_load_time_culling() {
    let dir = TempDir::new("clamp-before-cull");
    let mut opened = open_or_import(&dir.0).unwrap();
    let id = opened.db.tree.insert_path(&["app"]);
    opened.db.tree.add_day(id, sample("2026-12-19", 4000));
    // As a damaged file might have it: far above the 3600 seconds the setting allows.
    opened.db.settings.cull_seconds = 4_000_000_000;
    opened.store.save(&mut opened.db).unwrap();
    drop(opened);

    let opened = open_or_import(&dir.0).unwrap();
    assert_eq!(opened.db.settings.cull_seconds, 3600);
    let id = opened.db.tree.find_path(&["app"]).unwrap();
    assert_eq!(opened.db.tree.node(id).days(), [sample("2026-12-19", 4000)]);
    drop(opened);
    // And the clamped value was saved.
    assert_eq!(
        open_or_import(&dir.0).unwrap().db.settings.cull_seconds,
        3600
    );
}

#[test]
fn exports_read_back_the_same_in_either_format() {
    let dir = TempDir::new("export");
    let (db, _) = import_legacy(&generated(Preset::Tiny));
    let expected = export_legacy(&db).0;
    for name in ["view.sqlite", "view.PT", "view.pt", "view"] {
        let path = dir.path(name);
        let mut copy = db.clone();
        let report = export_database(&path, &mut copy).unwrap();
        assert!(copy.tree.changes().is_empty(), "{name}");
        assert_eq!(
            report.is_some(),
            name.to_lowercase().ends_with(".pt"),
            "{name}"
        );
        assert!(!dir.path(&format!("{name}.exporting")).exists(), "{name}");
        let back = read_database(&path).unwrap();
        assert_same(&expected, &export_legacy(&back).0);
        assert_eq!(back.settings, db.settings, "{name}");
    }
    // The SQLite one is a database the app can open as its own.
    assert_same(
        &expected,
        &export_legacy(&reload(&dir.path("view.sqlite"))).0,
    );
}

#[test]
fn an_export_replaces_the_old_file_and_its_stale_log() {
    let dir = TempDir::new("replace");
    let files = || {
        let mut names: Vec<_> = std::fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    let path = dir.path("view.sqlite");
    let mut old = Database::default();
    old.tree.insert_path(&["old"]);
    export_database(&path, &mut old).unwrap();
    std::fs::write(dir.path("view.sqlite-wal"), vec![0x42u8; 4096]).unwrap();
    std::fs::write(dir.path("view.sqlite-shm"), vec![0x42u8; 4096]).unwrap();

    let mut new = Database::default();
    new.tree.insert_path(&["new"]);
    export_database(&path, &mut new).unwrap();
    assert_eq!(files(), ["view.sqlite"]);
    let back = read_database(&path).unwrap();
    assert!(back.tree.find_path(&["new"]).is_some());
    assert!(back.tree.find_path(&["old"]).is_none());

    // A failed export leaves the old file alone, the log beside it included, which may
    // hold its latest saves.
    let blocked = dir.path("blocked.sqlite");
    std::fs::create_dir(&blocked).unwrap();
    std::fs::write(dir.path("blocked.sqlite-wal"), vec![0x42u8; 4096]).unwrap();
    std::fs::write(dir.path("blocked.sqlite-shm"), vec![0x43u8; 4096]).unwrap();
    assert!(export_database(&blocked, &mut new).is_err());
    assert!(blocked.is_dir());
    assert_eq!(
        std::fs::read(dir.path("blocked.sqlite-wal")).unwrap(),
        vec![0x42u8; 4096]
    );
    assert_eq!(
        std::fs::read(dir.path("blocked.sqlite-shm")).unwrap(),
        vec![0x43u8; 4096]
    );
    assert_eq!(
        files(),
        [
            "blocked.sqlite",
            "blocked.sqlite-shm",
            "blocked.sqlite-wal",
            "view.sqlite"
        ]
    );
}

#[test]
fn reading_another_database_changes_nothing_and_refuses_strangers() {
    let dir = TempDir::new("read");
    // Characters a URI has to escape.
    let path = dir.path(
        "other #1 %20?.sqlite"
            .replace('?', if cfg!(windows) { "" } else { "?" })
            .as_str(),
    );
    let (mut db, _) = import_legacy(&generated(Preset::Tiny));
    drop(Store::create(&path, &mut db).unwrap());
    let before = std::fs::read(&path).unwrap();
    let read = read_database(&path).unwrap();
    assert_eq!(read.tree.shape(), db.tree.shape());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = path.clone().into_os_string();
        sidecar.push(suffix);
        assert!(!Path::new(&sidecar).exists(), "{suffix} left behind");
    }
    // With a log beside it, the log is read, saves in it included.
    let mut store = Store::open(&path).unwrap();
    store
        .connection()
        .pragma_update(None, "wal_autocheckpoint", 0)
        .unwrap();
    db.tree.insert_path(&["only in the log"]);
    store.save(&mut db).unwrap();
    let read = read_database(&path).unwrap();
    assert!(read.tree.find_path(&["only in the log"]).is_some());
    drop(store);

    let stranger = dir.path("stranger.sqlite");
    let conn = rusqlite::Connection::open(&stranger).unwrap();
    conn.execute_batch("CREATE TABLE t (x)").unwrap();
    drop(conn);
    assert!(matches!(read_database(&stranger), Err(Error::NotOurs)));
    // An empty SQLite file is set up when the app opens it as its own, not here.
    let empty = dir.path("empty.sqlite");
    rusqlite::Connection::open(&empty)
        .unwrap()
        .execute_batch("VACUUM")
        .unwrap();
    let before = std::fs::read(&empty).unwrap();
    assert!(matches!(read_database(&empty), Err(Error::NotOurs)));
    assert_eq!(std::fs::read(&empty).unwrap(), before);

    let text = dir.path("notes.txt");
    std::fs::write(&text, b"not a database").unwrap();
    assert!(matches!(read_database(&text), Err(Error::Legacy(_))));
    assert!(read_database(&dir.path("missing.PT")).is_err());
}

#[test]
fn reading_a_large_database_leaves_nothing_beside_it() {
    // Large enough that its day records are read on several connections.
    let (mut db, expected_days) = spread_out_keys();
    let dir = TempDir::new("read-large");
    let path = dir.path("other.sqlite");
    drop(Store::create(&path, &mut db).unwrap());
    let before = std::fs::read(&path).unwrap();
    let read = read_database(&path).unwrap();
    assert_eq!(read.tree.shape().days, expected_days);
    assert_same(&export_legacy(&db).0, &export_legacy(&read).0);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = path.clone().into_os_string();
        sidecar.push(suffix);
        assert!(!Path::new(&sidecar).exists(), "{suffix} left behind");
    }
}

#[test]
fn a_pt_file_is_read_without_culling() {
    let dir = TempDir::new("read-pt");
    let mut original = generated(Preset::Tiny);
    add_cullable_days(&mut original.root);
    let path = dir.path("other.PT");
    pt_legacy::write_file(&original, &path).unwrap();

    let (imported, report) = import_legacy(&original);
    assert!(report.culled.days_moved > 0);
    let mut read = read_database(&path).unwrap();
    assert!(read.tree.shape().days > imported.tree.shape().days);
    read.tree.cull(imported.settings.cull_seconds);
    assert_same(&export_legacy(&imported).0, &export_legacy(&read).0);
}

#[test]
fn migrates_v2_and_round_trips_tracking_rules() {
    use pt_core::rules::{Field, Rule};

    let dir = TempDir::new("v2-rules");
    let path = dir.path(DB_FILE);
    let mut db = Database::default();
    let node = db.tree.insert_path(&["app"]);
    db.tree.add_day(node, sample("2021-01-02", 500));
    let tag = db.add_tag("Old custom tag", Rgb::new(1, 2, 3)).unwrap();
    db.tree.set_tag(node, tag);
    let store = Store::create(&path, &mut db).unwrap();
    let conn = store.connection();
    conn.execute_batch("DROP TABLE tracking_rules; PRAGMA user_version = 2;")
        .unwrap();
    to_version_5(conn);
    drop(store);

    let old = read_database(&path).unwrap();
    assert!(old.settings.rules.is_empty());
    assert_eq!(old.settings.tags, db.settings.tags);

    let mut store = Store::open(&path).unwrap();
    let (mut db, report) = store.load().unwrap();
    assert!(report.is_clean());
    let node = db.tree.find_path(&["app"]).unwrap();
    assert_eq!(db.tree.node(node).tag(), tag);
    assert_eq!(db.tree.node(node).days()[0].active_seconds, 500);
    db.settings.rules = vec![
        Rule::Rewrite {
            pattern: ".* - Browser".into(),
            replacement: "Browser".into(),
        },
        Rule::Exclude {
            field: Field::Program,
            pattern: "^mail$".into(),
        },
        Rule::Exclude {
            field: Field::Title,
            pattern: "^Private".into(),
        },
    ];
    store.save(&mut db).unwrap();
    let (loaded, _) = store.load().unwrap();
    assert_eq!(loaded.settings.rules, db.settings.rules);

    db.settings.rules.remove(0);
    store.save(&mut db).unwrap();
    let (loaded, _) = store.load().unwrap();
    assert_eq!(loaded.settings.rules, db.settings.rules);
}

#[test]
fn migrates_v3_with_rules_and_persists_auto_tags() {
    use pt_core::rules::{Field, Rule, TagMatch};

    let dir = TempDir::new("v3-auto-tags");
    let path = dir.path(DB_FILE);
    let mut db = Database::default();
    let store = Store::create(&path, &mut db).unwrap();
    store
        .connection()
        .execute_batch(
            "DROP TABLE tracking_rules;
         CREATE TABLE tracking_rules (
            position INTEGER PRIMARY KEY,
            kind TEXT NOT NULL CHECK (kind IN ('rewrite', 'program', 'title')),
            pattern TEXT NOT NULL,
            replacement TEXT NOT NULL DEFAULT ''
         );
         INSERT INTO tracking_rules VALUES (4, 'program', '^private$', '');
         PRAGMA user_version = 3;",
        )
        .unwrap();
    to_version_5(store.connection());
    drop(store);

    let old = read_database(&path).unwrap();
    assert_eq!(
        old.settings.rules,
        [Rule::Exclude {
            field: Field::Program,
            pattern: "^private$".into()
        }]
    );

    let mut store = Store::open(&path).unwrap();
    let (mut db, report) = store.load().unwrap();
    assert!(report.is_clean());
    assert_eq!(db.settings.rules, old.settings.rules);
    let target = db.add_tag("A target", Rgb::new(10, 20, 30)).unwrap();
    db.settings.rules.push(Rule::Tag {
        mode: TagMatch::Substring,
        pattern: "Inbox".into(),
        slot: target,
    });
    store.save(&mut db).unwrap();
    let (saved, _) = store.load().unwrap();
    assert_eq!(saved.settings.rules, db.settings.rules);
}

#[test]
fn migrates_v4_with_tag_targets_and_saves_idle_preferences() {
    use pt_core::rules::{Rule, TagMatch};

    let dir = TempDir::new("v4-idle");
    let path = dir.path(DB_FILE);
    let mut db = Database::default();
    let original = Rule::Tag {
        mode: TagMatch::Substring,
        pattern: "film".into(),
        slot: 2,
    };
    db.settings.rules.push(original.clone());
    let store = Store::create(&path, &mut db).unwrap();
    store
        .connection()
        .execute_batch(
            "DELETE FROM settings WHERE key IN ('capture_counts_as_input', 'discard_idle_tail');
         PRAGMA user_version = 4;",
        )
        .unwrap();
    to_version_5(store.connection());
    drop(store);

    let mut store = Store::open(&path).unwrap();
    let (mut db, _) = store.load().unwrap();
    assert_eq!(db.settings.rules, [original]);
    assert!(!db.settings.capture_counts_as_input && !db.settings.discard_idle_tail);
    db.settings.capture_counts_as_input = true;
    db.settings.discard_idle_tail = true;
    db.settings.rules.push(Rule::ActiveProgram {
        pattern: "^player$".into(),
    });
    store.save(&mut db).unwrap();

    let (loaded, _) = store.load().unwrap();
    assert_eq!(loaded.settings, db.settings);
    let rules = pt_core::rules::Rules::compile(&loaded.settings.rules).unwrap();
    assert!(rules.active_program("player"));
    assert!(!rules.active_program("player2"));
}

#[test]
fn report_export_publishes_only_complete_files_and_respects_overwrite() {
    use pt_core::stats::{Filter, reports::Format};
    use std::io::ErrorKind;

    let dir = TempDir::new("report-export");
    let output = dir.path("view.csv");
    let db = Database::default();
    let filter = Filter::default();
    std::fs::write(&output, b"existing").unwrap();
    let error =
        pt_store::export_report(&output, &db, &filter, Format::PathsCsv, &[], false).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&output).unwrap(), b"existing");
    assert_eq!(std::fs::read_dir(dir.path("")).unwrap().count(), 1);

    pt_store::export_report(&output, &db, &filter, Format::PathsCsv, &[], true).unwrap();
    let data = std::fs::read_to_string(&output).unwrap();
    assert!(data.contains("active_seconds"));
    assert_eq!(data.lines().count(), 1);
    assert_eq!(std::fs::read_dir(dir.path("")).unwrap().count(), 1);
}

#[test]
fn a_milestone_1_database_upgrades_in_place_and_leaves_a_copy() {
    let dir = TempDir::new("milestone-1");
    let path = dir.path(DB_FILE);
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(include_str!("data/milestone-1.sql"))
        .unwrap();
    drop(old);
    let rows = |conn: &rusqlite::Connection, table: &str| -> Vec<Vec<rusqlite::types::Value>> {
        let mut stmt = conn
            .prepare(&format!("SELECT * FROM {table} ORDER BY 1, 2"))
            .unwrap();
        let columns = stmt.column_count();
        stmt.query_map([], |r| (0..columns).map(|i| r.get(i)).collect())
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let version = |conn: &rusqlite::Connection| -> i64 {
        conn.pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap()
    };

    let opened = open_or_import(&dir.0).unwrap();
    assert!(matches!(opened.origin, Origin::Opened(report) if report.is_clean()));
    assert!(opened.db.settings.record_intervals);
    assert_eq!(opened.db.tree.shape().nodes, 37);
    assert!(intervals(&opened.store, &opened.db.tree).is_empty());
    assert_consistent(&opened.store);
    let new = opened.store.connection();
    assert_eq!(version(new), schema::SCHEMA_VERSION);

    let copy = dir.path("db_BEFORE_UPGRADE_1.sqlite");
    let old = rusqlite::Connection::open(&copy).unwrap();
    assert_eq!(version(&old), 1);
    for table in ["nodes", "days", "tags"] {
        let kept = rows(&old, table);
        assert!(!kept.is_empty());
        let mut upgraded = rows(new, table);
        for row in &mut upgraded {
            // Newer columns come last and start out as 0.
            let added = row.split_off(kept[0].len());
            assert!(
                added
                    .iter()
                    .all(|v| *v == rusqlite::types::Value::Integer(0))
            );
        }
        assert_eq!(kept, upgraded, "{table}");
    }
    drop((old, opened));

    // An upgraded file needs no other copy, and another old one doesn't replace this one.
    let files = || std::fs::read_dir(&dir.0).unwrap().count();
    let before = files();
    drop(open_or_import(&dir.0).unwrap());
    assert_eq!(files(), before);
    std::fs::copy(&copy, &path).unwrap();
    drop(open_or_import(&dir.0).unwrap());
    assert!(dir.path("db_BEFORE_UPGRADE_1_2.sqlite").exists());
}

#[test]
fn an_upgrade_that_cannot_keep_a_copy_leaves_the_database_alone() {
    let dir = TempDir::new("no-copy");
    let path = dir.path(DB_FILE);
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(include_str!("data/milestone-1.sql"))
        .unwrap();
    // A folder where the copy is written first.
    std::fs::create_dir_all(dir.path("db_BEFORE_UPGRADE_1.sqlite.tmp/x")).unwrap();
    let error = Store::open(&path).err().unwrap();
    assert!(matches!(error, Error::KeepingOld(_)), "{error}");
    assert!(!error.is_damage());
    let version: i64 = old
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 1);
}

#[test]
fn intervals_persist_and_follow_edits() {
    let dir = TempDir::new("intervals");
    let path = dir.path(DB_FILE);
    let mut db = Database::default();
    let [a, b, c] = ["a", "b", "c"].map(|name| db.tree.insert_path(&[name]));
    let (monday, tuesday) = ("2026-12-21", "2026-12-22");
    for id in [a, b, c] {
        for day in [monday, tuesday] {
            db.tree.add_day(id, sample(day, 500));
            db.tree.add_interval(interval(id, day, 1000, 500));
        }
    }
    let mut store = Store::create(&path, &mut db).unwrap();
    assert!(db.tree.changes().is_empty());

    // A sample makes the interval longer, after a save as well as before.
    db.tree.extend_interval(a, date(tuesday), 2000, 5);
    assert_eq!(store.save(&mut db).unwrap().intervals_written, 1);
    db.tree.extend_interval(a, date(tuesday), 2005, 5);
    // Edits show before they are saved, and read the same afterwards.
    db.tree.remove_day(b, date(monday)).unwrap();
    db.tree.merge_into(b, a).unwrap();
    db.tree.remove(c);
    let row = |day: &str, start, seconds| ("a".to_string(), day.to_string(), start, seconds);
    let expected = [
        row(monday, 1000, 500),
        row(tuesday, 1000, 500),
        row(tuesday, 2000, 10),
    ];
    assert_eq!(intervals(&store, &db.tree), expected);
    store.save(&mut db).unwrap();
    assert_eq!(intervals(&store, &db.tree), expected);
    assert_consistent(&store);
    let only_monday = store
        .intervals(&db.tree, &(date(monday)..=date(monday)))
        .unwrap();
    assert_eq!(only_monday, [interval(a, monday, 1000, 500)]);
    drop(store);

    let mut store = Store::open(&path).unwrap();
    let (db, _) = store.load().unwrap();
    assert_eq!(intervals(&store, &db.tree), expected);
    let readable: (String, String, String) = store
        .connection()
        .query_row(
            "SELECT path, start_time, end_time FROM interval_records ORDER BY start_time DESC",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|e| e.to_string())
        .unwrap();
    assert_eq!(readable.0, "a");
    assert_eq!(readable.1, "1970-01-01 00:33:20");
    assert_eq!(readable.2, "1970-01-01 00:33:30");
}

#[test]
fn intervals_come_along_when_databases_merge_and_export() {
    let dir = TempDir::new("interval-merge");
    let mut other = Database::default();
    let x = other.tree.insert_path(&["app", "x"]);
    let short = other.tree.insert_path(&["app", "short"]);
    other.tree.add_day(x, sample("2026-12-20", 500));
    other.tree.add_interval(interval(x, "2026-12-20", 100, 500));
    other.tree.add_day(short, sample("2026-12-20", 5));
    other
        .tree
        .add_interval(interval(short, "2026-12-20", 600, 5));
    let theirs = dir.path("theirs.sqlite");
    drop(Store::create(&theirs, &mut other).unwrap());

    let mut db = Database::default();
    let mut store = Store::create(&dir.path(DB_FILE), &mut db).unwrap();
    let mut read = read_database(&theirs).unwrap();
    read.tree.cull(60);
    db.merge_in(&read);
    store.save(&mut db).unwrap();
    let row =
        |path: &str, start, seconds| (path.to_string(), "2026-12-20".to_string(), start, seconds);
    let expected = [row("app/x", 100, 500), row("app", 600, 5)];
    assert_eq!(intervals(&store, &db.tree), expected);
    assert_consistent(&store);

    // Exporting a database read from a file writes its intervals; `.PT` can't hold them.
    let copy = dir.path("copy.sqlite");
    let mut read = read_database(&dir.path(DB_FILE)).unwrap();
    assert!(export_database(&copy, &mut read).unwrap().is_none());
    let again = read_database(&copy).unwrap();
    assert_eq!(again.tree.changes().intervals().count(), 2);
    let mut read = read_database(&copy).unwrap();
    let report = export_database(&dir.path("copy.PT"), &mut read).unwrap();
    assert_eq!(report.unwrap().skipped_intervals, 2);
}

/// A file as milestone 1 left it, with enough day records for a few pages of them.
fn old_database(path: &Path) {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch(include_str!("data/milestone-1.sql"))
        .unwrap();
    conn.execute_batch(
        "WITH RECURSIVE n (i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 9999)
         INSERT INTO days SELECT 2, 30000101 + i, 0, 600, 0, 0, 0, 0, 0 FROM n",
    )
    .unwrap();
}

fn file_names(dir: &TempDir) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(&dir.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_damaged_older_database_still_counts_as_damaged() {
    let dir = TempDir::new("damaged-old");
    let path = dir.path(DB_FILE);
    old_database(&path);
    // Garbage in the middle: the start of the file still says what it is.
    let mut bytes = std::fs::read(&path).unwrap();
    let middle = bytes.len() / 2 / 4096 * 4096;
    bytes[middle..middle + 3 * 4096].fill(0xff);
    std::fs::write(&path, &bytes).unwrap();

    // So the app offers to restore a backup, and no half a copy takes up space.
    let error = open_or_import(&dir.0).err().unwrap();
    assert!(error.is_damage(), "{error}");
    assert_eq!(file_names(&dir), [DB_FILE]);
    assert!(std::fs::read(&path).unwrap() == bytes);
}

#[test]
fn an_older_database_is_copied_with_its_log_once_it_can_be_upgraded() {
    let dir = TempDir::new("locked-old");
    let path = dir.path(DB_FILE);
    old_database(&path);
    // Another program is in the middle of a change, after one that is only in the log.
    let blocker = rusqlite::Connection::open(&path).unwrap();
    blocker
        .execute_batch(
            "PRAGMA journal_mode = WAL;
             INSERT INTO nodes VALUES (9999, 1, 'in the log', 0, 0);
             BEGIN IMMEDIATE;",
        )
        .unwrap();
    let error = Store::open(&path).err().unwrap();
    assert!(!error.is_damage(), "{error}");
    let copy = dir.path("db_BEFORE_UPGRADE_1.sqlite");
    assert!(!copy.exists(), "each try would leave another copy");

    blocker.execute_batch("ROLLBACK").unwrap();
    drop(Store::open(&path).unwrap());
    let name: String = rusqlite::Connection::open(&copy)
        .unwrap()
        .query_row("SELECT name FROM nodes WHERE id = 9999", [], |r| r.get(0))
        .unwrap();
    assert_eq!(name, "in the log");
}

#[test]
fn a_read_only_older_database_is_not_copied() {
    let dir = TempDir::new("read-only-old");
    let path = dir.path(DB_FILE);
    old_database(&path);
    let writable = std::fs::metadata(&path).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(&path, read_only).unwrap();
    let error = Store::open(&path).err();
    std::fs::set_permissions(&path, writable).unwrap();
    assert!(!error.unwrap().is_damage());
    assert_eq!(file_names(&dir), [DB_FILE]);
}

/// A small generator of random numbers, the same on every run.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % n
    }
}

/// The path of a random node.
fn random_path(random: &mut Random, tree: &Tree) -> Vec<String> {
    let nodes: Vec<_> = tree.descendants(tree.root()).collect();
    let id = nodes[random.below(nodes.len())];
    tree.path(id).into_iter().map(String::from).collect()
}

/// The same edits on a tree that is saved now and then, or loaded again, and on one that
/// never is, which holds every interval itself.
#[test]
fn intervals_are_the_same_whenever_they_are_saved() {
    const DAYS: [&str; 3] = ["2026-12-20", "2026-12-21", "2026-12-22"];
    const NAMES: [&str; 3] = ["a", "b", "c"];
    for seed in 1..=12u64 {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let dir = TempDir::new("random-intervals");
        let path = dir.path(DB_FILE);
        let mut db = Database::default();
        let mut store = Store::create(&path, &mut db).unwrap();
        let mut model = Tree::new();
        let mut clock = 1_000;
        for step in 0..120 {
            let day = DAYS[random.below(DAYS.len())];
            let at = random_path(&mut random, &model);
            let to = random_path(&mut random, &model);
            let trees = [&mut db.tree, &mut model];
            let action = random.below(20);
            match action {
                0..=8 => {
                    let names: Vec<_> = (0..=random.below(3))
                        .map(|_| NAMES[random.below(NAMES.len())])
                        .collect();
                    clock += [5, 5, 5, 4, 60][random.below(5)];
                    for tree in trees {
                        let id = tree.insert_path(&names);
                        tree.add_day(id, sample(day, 5));
                        if action == 8 {
                            tree.add_interval(interval(id, day, clock - 2, 5));
                        } else {
                            tree.extend_interval(id, date(day), clock, 5);
                        }
                    }
                }
                9 => {
                    for tree in trees {
                        tree.remove_day(tree.find_path(&at).unwrap(), date(day));
                    }
                }
                10 => {
                    for tree in trees {
                        tree.remove(tree.find_path(&at).unwrap());
                    }
                }
                11..=13 => {
                    for tree in trees {
                        let (from, to) = (tree.find_path(&at), tree.find_path(&to));
                        let _ = tree.merge_into(from.unwrap(), to.unwrap());
                    }
                }
                14 => {
                    let threshold = 5 * random.below(4) as u32;
                    for tree in trees {
                        tree.cull(threshold);
                    }
                }
                15 => {
                    clock += 100;
                    let mut other = Tree::new();
                    let id = other.insert_path(&[NAMES[random.below(NAMES.len())], "d"]);
                    other.add_day(id, sample(day, 5));
                    other.add_interval(interval(id, day, clock, 5));
                    clock += 100;
                    for tree in trees {
                        tree.merge_tree(&other);
                    }
                }
                16 => db.tree.mark_everything_changed(),
                17 | 18 => {
                    store.save(&mut db).unwrap();
                }
                _ => {
                    store.save(&mut db).unwrap();
                    drop(store);
                    store = Store::open(&path).unwrap();
                    let (loaded, report) = store.load().unwrap();
                    assert!(report.is_clean(), "{report:?}");
                    db = loaded;
                    model.end_interval();
                }
            }
            assert_eq!(db.tree.shape(), model.shape(), "seed {seed}, step {step}");
            let mut actual = intervals(&store, &db.tree);
            let mut expected: Vec<_> = model
                .changes()
                .intervals()
                .map(|i| {
                    assert!(model.node(i.node).day(i.day).is_some());
                    let path = model.path(i.node).join("/");
                    (path, i.day.to_string(), i.span.start, i.span.seconds)
                })
                .collect();
            actual.sort();
            expected.sort();
            assert_eq!(actual, expected, "seed {seed}, step {step}, {action}");
        }
        store.save(&mut db).unwrap();
        assert_consistent(&store);
    }
}

#[test]
fn intervals_follow_the_repairs_of_a_load() {
    let dir = TempDir::new("interval-repairs");
    let path = dir.path(DB_FILE);
    let mut db = Database::default();
    drop(Store::create(&path, &mut db).unwrap());
    let conn = rusqlite::Connection::open(&path).unwrap();
    // "app" is there twice, once with a key too big to keep; "gone" has no record.
    let big = i64::from(pt_core::MAX_KEY) + 5;
    conn.execute_batch(&format!(
        "INSERT INTO nodes (id, parent, name) VALUES (2, 1, 'app'), (3, 1, 'app'),
             ({big}, 1, 'big'), (4, 1, 'gone');
         INSERT INTO days VALUES (2, 20261220, 0, 600, 0, 0, 0, 0, 0),
             (3, 20261220, 0, 600, 0, 0, 0, 0, 0), ({big}, 20261220, 0, 600, 0, 0, 0, 0, 0);
         INSERT INTO intervals VALUES (20261220, 2, 100, 600), (20261220, 3, 700, 600),
             (20261220, {big}, 1300, 600), (20261220, 4, 1900, 600);"
    ))
    .unwrap();
    drop(conn);

    let row = |path: &str, start| (path.to_string(), "2026-12-20".to_string(), start, 600);
    let expected = [row("app", 100), row("app", 700), row("big", 1300)];
    let read = read_database(&path).unwrap();
    // Merged in, the stray interval would outlive its node and break the next save.
    let mut merged = Database::default();
    let mut other = Store::create(&dir.path("merged.sqlite"), &mut merged).unwrap();
    merged.merge_in(&read);
    let gone = merged.tree.find_path(&["gone"]).unwrap();
    assert!(merged.tree.remove(gone));
    assert_eq!(other.save(&mut merged).unwrap().intervals_written, 3);
    assert_eq!(intervals(&other, &merged.tree), expected);

    let mut store = Store::open(&path).unwrap();
    let (mut db, _) = store.load().unwrap();
    assert_eq!(intervals(&store, &db.tree), expected);
    store.save(&mut db).unwrap();
    assert_eq!(intervals(&store, &db.tree), expected);
    assert_eq!(intervals(&store, &reload(&path).tree), expected);
}

#[test]
fn pt_db_export_reports_intervals_and_leaves_its_input_alone() {
    let dir = TempDir::new("pt-db-export");
    let path = dir.path(DB_FILE);
    let mut db = Database::default();
    let id = db.tree.insert_path(&["app"]);
    db.tree.add_day(id, sample("2026-12-20", 600));
    db.tree.add_interval(interval(id, "2026-12-20", 100, 600));
    let store = Store::create(&path, &mut db).unwrap();
    drop(store);
    let export = |to: &str| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_pt-db"))
            .arg("export")
            .args([&path, &dir.path(to)])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(export("new.PT").contains(", 1 intervals"));

    // Reading an older database for its data doesn't upgrade it.
    let conn = rusqlite::Connection::open(&path).unwrap();
    to_version_5(&conn);
    conn.pragma_update(None, "user_version", 5).unwrap();
    drop(conn);
    let before = std::fs::read(&path).unwrap();
    export("old.PT");
    assert!(std::fs::read(&path).unwrap() == before);
    assert_eq!(file_names(&dir), [DB_FILE, "new.PT", "old.PT"]);
}

#[test]
fn daily_limits_are_saved_and_left_out_of_other_formats() {
    let dir = TempDir::new("limits");
    let path = dir.path(DB_FILE);
    let mut db = Database::default();
    let root = db.tree.root();
    let app = db.tree.insert_path(&["app"]);
    let page = db.tree.insert_path(&["app", "page"]);
    db.tree.add_day(page, sample("2026-12-20", 600));
    db.settings.tags[2].daily_limit = 45;
    db.tree.set_daily_limit(root, 480);
    let mut store = Store::create(&path, &mut db).unwrap();
    // One that is saved with everything, and one that is saved as a change.
    db.tree.set_daily_limit(app, 30);
    assert_eq!(store.save(&mut db).unwrap().nodes_written, 1);
    db.settings.tags[3].daily_limit = 1440;
    assert!(store.has_unsaved(&db));
    store.save(&mut db).unwrap();
    drop(store);

    let limits = |db: &Database| {
        let nodes = db.tree.ids().map(|id| db.tree.node(id).daily_limit());
        let tags = db.settings.tags.iter().map(|tag| tag.daily_limit);
        (nodes.collect::<Vec<_>>(), tags.take(5).collect::<Vec<_>>())
    };
    let expected = (vec![480, 30, 0], vec![0, 0, 45, 1440, 0]);
    assert_eq!(limits(&reload(&path)), expected);
    let mut read = read_database(&path).unwrap();
    assert_eq!(limits(&read), expected);
    let report = export_database(&dir.path("copy.PT"), &mut read).unwrap();
    assert_eq!(report.unwrap().skipped_limits, 4);

    // Values no version writes are brought into range.
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "UPDATE nodes SET daily_limit = -5 WHERE name = 'app';
         UPDATE tags SET daily_limit = 99999 WHERE id = 2;",
    )
    .unwrap();
    assert_eq!(
        limits(&reload(&path)),
        (vec![480, 0, 0], vec![0, 0, 1440, 1440, 0])
    );

    // Version 6 had none, and is read as it is or upgraded.
    to_version_6(&conn);
    conn.pragma_update(None, "user_version", 6).unwrap();
    drop(conn);
    let none = (vec![0; 3], vec![0; 5]);
    assert_eq!(limits(&read_database(&path).unwrap()), none);
    let mut store = Store::open(&path).unwrap();
    let (mut db, report) = store.load().unwrap();
    assert!(report.is_clean());
    assert_eq!(limits(&db), none);
    let app = db.tree.find_path(&["app"]).unwrap();
    db.tree.set_daily_limit(app, 5);
    store.save(&mut db).unwrap();
    drop(store);
    assert_eq!(limits(&reload(&path)).0, [0, 5, 0]);
    assert!(dir.path("db_BEFORE_UPGRADE_6.sqlite").exists());
}
