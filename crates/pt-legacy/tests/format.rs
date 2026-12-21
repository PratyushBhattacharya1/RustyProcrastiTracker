//! Checks the reader against hand-built bytes laid out as `docs/file_format.txt` and the
//! C++ `load()`/`save()` describe them, and the writer against the reader.

use pt_legacy::compare::{CompareOptions, compare};
use pt_legacy::{
    DEFAULT_PREFS, Database, Day, DayStamp, MAGIC, Node, ReadError, Tag, TreeStats, pref,
    read_from, read_uncompressed, write_to, write_uncompressed,
};

/// Builds uncompressed database bytes field by field.
#[derive(Default)]
struct Bytes(Vec<u8>);

impl Bytes {
    fn i32(mut self, v: i32) -> Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u16(mut self, v: u16) -> Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u8(mut self, v: u8) -> Self {
        self.0.push(v);
        self
    }
    fn raw(mut self, b: &[u8]) -> Self {
        self.0.extend_from_slice(b);
        self
    }
    fn cstr(self, s: &str) -> Self {
        self.raw(s.as_bytes()).u8(0)
    }
    fn tag(self, name: &str, color: i32) -> Self {
        let mut field = [0u8; 32];
        field[..name.len()].copy_from_slice(name.as_bytes());
        self.raw(&field).i32(color)
    }
    /// A version 5+ day record.
    fn day(self, stamp: u16, minute: u16, secs: [i32; 6]) -> Self {
        secs.iter()
            .fold(self.u16(stamp).u16(minute), |b, &v| b.i32(v))
    }
}

fn v14_header(prefs: [i32; 11]) -> Bytes {
    let b = Bytes::default()
        .i32(14)
        .i32(MAGIC)
        .i32(2)
        .tag("UNTAGGED", 0xD0D0D0)
        .tag("work", 0x60FF60);
    prefs.iter().fold(b.i32(120).i32(2), |b, &p| b.i32(p))
}

fn sample_db() -> Database {
    let d = |y, m, dd| DayStamp::from_ymd(y, m, dd).unwrap();
    let day = |stamp, secs: u32| Day {
        day: stamp,
        first_minute: 9 * 60 + 15,
        active_seconds: secs,
        semi_idle_seconds: secs / 4,
        keys: 1234,
        left_clicks: 56,
        right_clicks: 7,
        scroll_wheel: 89,
    };
    let mut prefs = DEFAULT_PREFS;
    prefs[pref::DAY_START] = 4;
    let mut db = Database {
        min_filter_seconds: 300,
        fold_level: 2,
        prefs,
        ..Database::default()
    };
    db.root.children = vec![
        Node {
            tag: 3,
            days: vec![day(d(2026, 12, 19), 40)],
            children: vec![
                Node {
                    days: vec![day(d(2026, 12, 19), 600), day(d(2026, 12, 18), 1200)],
                    children: vec![Node {
                        days: vec![day(d(2026, 12, 18), 300)],
                        ..Node::new("Google Chrome")
                    }],
                    ..Node::new("github.com")
                },
                Node {
                    hidden: true,
                    days: vec![day(d(2025, 1, 2), 999)],
                    ..Node::new("Ünïcödé — title ✓")
                },
            ],
            ..Node::new("chrome")
        },
        Node {
            tag: 1,
            days: vec![day(d(2024, 2, 29), 86_400)],
            ..Node::new("code")
        },
    ];
    db
}

#[test]
fn reads_a_hand_built_version_14_file() {
    let prefs = [5, 180, 10, 10, 300, 0, 5, 1, 1, 7, 4];
    let bytes = v14_header(prefs)
        .cstr("(root)")
        .i32(0)
        .u8(0)
        .i32(0)
        .i32(1)
        .cstr("chrome")
        .i32(3)
        .u8(1)
        .i32(1)
        .day(9929, 615, [3600, 60, 100, 20, 3, 40])
        .i32(0)
        .0;
    let db = read_uncompressed(bytes.as_slice()).unwrap();
    assert_eq!(db.version, 14);
    assert_eq!(
        db.tags,
        vec![Tag::new("UNTAGGED", 0xD0D0D0), Tag::new("work", 0x60FF60)]
    );
    assert_eq!(db.tags[1].name_lossy(), "work");
    assert_eq!(db.min_filter_seconds, 120);
    assert_eq!(db.fold_level, 2);
    assert_eq!(db.prefs, prefs);
    assert_eq!(db.root.name, b"(root)");
    let chrome = &db.root.children[0];
    assert_eq!(
        (chrome.name.as_slice(), chrome.tag, chrome.hidden),
        (b"chrome".as_slice(), 3, true)
    );
    assert_eq!(
        chrome.days,
        vec![Day {
            day: DayStamp(9929),
            first_minute: 615,
            active_seconds: 3600,
            semi_idle_seconds: 60,
            keys: 100,
            left_clicks: 20,
            right_clicks: 3,
            scroll_wheel: 40,
        }]
    );
    // The writer produces exactly these bytes back.
    let mut written = Vec::new();
    write_uncompressed(&db, &mut written).unwrap();
    assert_eq!(written, bytes);
}

#[test]
fn round_trips_through_gzip() {
    let db = sample_db();
    let bytes = write_to(&db, Vec::new()).unwrap();
    assert_eq!(&bytes[..2], &[0x1f, 0x8b]);
    let back = read_from(bytes.as_slice()).unwrap();
    assert_eq!(back, db);
    assert!(compare(&db, &back, CompareOptions::default()).is_identical());
}

#[test]
fn reads_uncompressed_files_like_gzread_does() {
    let db = sample_db();
    let mut raw = Vec::new();
    write_uncompressed(&db, &mut raw).unwrap();
    assert_eq!(read_from(raw.as_slice()).unwrap(), db);
}

#[test]
fn reads_version_5_without_magic_or_prefs() {
    let bytes = Bytes::default()
        .i32(5)
        .i32(1)
        .tag("UNTAGGED", 1)
        .raw(&[0xAA; 10]) // pre-v6 filler the app skips
        .i32(3)
        .cstr("root")
        .i32(0) // tag (v3+)
        .i32(1)
        .day(33, 0, [10, 0, 0, 0, 0, 0])
        .i32(0)
        .0;
    let db = read_uncompressed(bytes.as_slice()).unwrap();
    assert_eq!(db.version, 5);
    assert_eq!(db.tags.len(), 1);
    assert_eq!(db.min_filter_seconds, 0);
    assert_eq!(db.fold_level, 3);
    assert_eq!(db.prefs, DEFAULT_PREFS);
    assert!(!db.root.hidden);
    assert_eq!(db.root.days[0].day, DayStamp::from_ymd(2000, 1, 1).unwrap());
}

#[test]
fn reads_version_4_systemtime_days() {
    let bytes = Bytes::default()
        .i32(4)
        .i32(0) // no tags
        .raw(&[0; 10])
        .i32(1)
        .cstr("root")
        .i32(0)
        .i32(1)
        // SYSTEMTIME: 2009-07-14 (a Tuesday) 13:45:30.250
        .u16(2009)
        .u16(7)
        .u16(2)
        .u16(14)
        .u16(13)
        .u16(45)
        .u16(30)
        .u16(250)
        .raw(&[0; 24])
        .i32(0)
        .0;
    let db = read_uncompressed(bytes.as_slice()).unwrap();
    let day = db.root.days[0];
    assert_eq!(day.day, DayStamp::from_ymd(2009, 7, 14).unwrap());
    assert_eq!(day.first_minute, 13 * 60 + 45);
}

#[test]
fn reads_version_1_and_8_quirks() {
    // Version 1: no tag table, an extra int after each name, no tag or hidden fields.
    let v1 = Bytes::default().i32(1).cstr("root").i32(42).i32(0).i32(0).0;
    let db = read_uncompressed(v1.as_slice()).unwrap();
    assert!(db.tags.is_empty());
    assert_eq!(db.root.name, b"root");

    // Version 8 has 24 extra bytes after the globals.
    let mut v8 = Bytes::default().i32(8).i32(MAGIC).i32(0).i32(0).i32(1);
    v8 = DEFAULT_PREFS[..5].iter().fold(v8, |b, &p| b.i32(p));
    let v8 = v8
        .raw(&[0x55; 24])
        .cstr("root")
        .i32(0)
        .u8(0)
        .i32(0)
        .i32(0)
        .0;
    assert_eq!(read_uncompressed(v8.as_slice()).unwrap().root.name, b"root");
}

#[test]
fn reads_version_11_and_12_controller_prefs() {
    let globals = |version: i32, extra: &[i32]| {
        let mut b = Bytes::default()
            .i32(version)
            .i32(MAGIC)
            .i32(0)
            .i32(0)
            .i32(1);
        b = [5, 180, 10, 10, 300, 9]
            .iter()
            .chain(extra)
            .fold(b, |b, &p| b.i32(p));
        b.cstr("root").i32(0).u8(0).i32(0).i32(0).0
    };
    // Version 11: [controller connected (dropped), fullscreen].
    let db = read_uncompressed(globals(11, &[1, 0]).as_slice()).unwrap();
    assert_eq!(db.prefs[pref::AWAY], 9);
    assert_eq!(
        db.prefs[pref::XINPUT_FREQUENCY],
        DEFAULT_PREFS[pref::XINPUT_FREQUENCY]
    );
    assert_eq!(db.prefs[pref::FOREGROUND_FULLSCREEN], 0);
    // Version 12: [xinput frequency, xinput, fullscreen].
    let db = read_uncompressed(globals(12, &[3, 1, 0]).as_slice()).unwrap();
    assert_eq!(db.prefs[pref::XINPUT_FREQUENCY], 3);
    assert_eq!(db.prefs[pref::XINPUT], 1);
    assert_eq!(db.prefs[pref::FOREGROUND_FULLSCREEN], 0);
    assert_eq!(db.prefs[pref::DAY_START], DEFAULT_PREFS[pref::DAY_START]);
}

#[test]
fn rejects_broken_files() {
    let newer = Bytes::default().i32(15).0;
    assert!(matches!(
        read_uncompressed(newer.as_slice()),
        Err(ReadError::UnsupportedVersion(15))
    ));

    let bad_magic = Bytes::default().i32(14).i32(0x1234).0;
    assert!(matches!(
        read_uncompressed(bad_magic.as_slice()),
        Err(ReadError::BadMagic(0x1234))
    ));

    let too_many_tags = Bytes::default().i32(14).i32(MAGIC).i32(16).0;
    assert!(matches!(
        read_uncompressed(too_many_tags.as_slice()),
        Err(ReadError::BadTagCount(16))
    ));

    let negative_days = v14_header(DEFAULT_PREFS)
        .cstr("root")
        .i32(0)
        .u8(0)
        .i32(-1)
        .0;
    assert!(matches!(
        read_uncompressed(negative_days.as_slice()),
        Err(ReadError::BadCount {
            what: "day",
            count: -1
        })
    ));

    let mut full = Vec::new();
    write_uncompressed(&sample_db(), &mut full).unwrap();
    for cut in [0, 3, 10, full.len() / 2, full.len() - 1] {
        assert!(
            matches!(read_uncompressed(&full[..cut]), Err(ReadError::Truncated)),
            "cut at {cut} should be reported as truncated"
        );
    }
    let gz = write_to(&sample_db(), Vec::new()).unwrap();
    assert!(read_from(&gz[..gz.len() - 12]).is_err());
}

#[test]
fn rejects_and_survives_absurd_nesting() {
    // A chain far deeper than MAX_DEPTH: rejected, without overflowing the stack.
    let mut b = v14_header(DEFAULT_PREFS);
    for _ in 0..100_000 {
        b = b.cstr("x").i32(0).u8(0).i32(0).i32(1);
    }
    assert!(matches!(
        read_uncompressed(b.0.as_slice()),
        Err(ReadError::TooDeep)
    ));
}

#[test]
fn writer_refuses_what_the_format_cannot_hold() {
    let mut db = sample_db();
    db.root.children[0].name = b"bad\0name".to_vec();
    assert!(write_uncompressed(&db, &mut Vec::new()).is_err());

    let mut db = sample_db();
    db.tags.push(Tag::new("sixteenth", 0));
    assert!(write_uncompressed(&db, &mut Vec::new()).is_err());
}

#[test]
fn tag_names_are_cut_at_a_character_boundary() {
    let tag = Tag::new("ééééééééééééééééé", 0); // 34 bytes of two-byte characters
    assert_eq!(tag.name_bytes().len(), 30);
    assert_eq!(tag.name_lossy(), "ééééééééééééééé");
}

#[test]
fn compare_ignores_order_and_reports_changes() {
    let db = sample_db();
    let mut shuffled = db.clone();
    shuffled.root.children.reverse();
    shuffled.root.children[1].days.reverse();
    assert!(compare(&db, &shuffled, CompareOptions::default()).is_identical());

    let today = DayStamp::from_ymd(2026, 12, 20).unwrap();
    let mut tracked = db.clone();
    let new_day = Day {
        day: today,
        active_seconds: 5,
        ..Day::default()
    };
    tracked.root.children[0].days.push(new_day);
    tracked.root.children.push(Node {
        days: vec![new_day],
        ..Node::new("windowsterminal")
    });
    let strict = compare(&db, &tracked, CompareOptions::default());
    assert_eq!((strict.added.len(), strict.changed.len()), (1, 1));
    let lenient = compare(
        &db,
        &tracked,
        CompareOptions {
            ignore_days_from: Some(today),
        },
    );
    assert!(lenient.is_identical(), "{}", lenient.summary(10));

    let mut changed = db.clone();
    changed.root.children[1].tag = 2;
    changed.root.children[0].children.pop();
    changed.prefs[pref::CULL] = 60;
    let c = compare(&db, &changed, CompareOptions::default());
    assert_eq!(
        (c.header.len(), c.missing.len(), c.changed.len()),
        (1, 1, 1)
    );
    assert_eq!(c.missing, vec!["chrome / Ünïcödé — title ✓"]);
}

#[test]
fn stats_count_the_tree_shape() {
    let s = TreeStats::of(&sample_db().root);
    assert_eq!(s.nodes, 6);
    assert_eq!(s.leaves, 3);
    assert_eq!(s.one_child, 1);
    assert_eq!(s.multi_child, 2);
    assert_eq!(s.days, 6);
    assert_eq!(s.max_depth, 4);
    assert_eq!(s.total_active_seconds, 40 + 600 + 1200 + 300 + 999 + 86_400);
}
