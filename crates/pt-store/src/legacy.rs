//! Conversion between the C++ app's `.PT` databases and [`pt_core::Database`].

use std::borrow::Cow;

use pt_core::{BuildReport, CullStats, Database, Date, Day, Rgb, Settings, Tag, Tree, TreeBuilder};
use pt_legacy::{DayStamp, MAX_TAGS, pref};

/// What [`import_legacy`] read, and what it had to fix on the way.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// The file's format version.
    pub version: i32,
    /// Nodes and day records in the file.
    pub nodes: usize,
    pub days: usize,
    /// Names that weren't valid UTF-8 (very old files hold ANSI text, and the C++ app
    /// cuts long titles without regard for characters). Their stray bytes were read as
    /// Windows-1252.
    pub repaired_names: usize,
    /// Tag numbers outside the tag list, cleared to "untagged".
    pub invalid_tags: usize,
    /// Day records with dates that don't exist. They were left out.
    pub invalid_dates: usize,
    /// Duplicate siblings merged and the like (see [`BuildReport`]).
    pub repairs: BuildReport,
    /// What the load-time culling the C++ app would have done moved.
    pub culled: CullStats,
}

impl ImportReport {
    /// Nothing in the file needed fixing.
    pub fn is_clean(&self) -> bool {
        self.repaired_names == 0
            && self.invalid_tags == 0
            && self.invalid_dates == 0
            && self.repairs.is_clean()
    }
}

/// Converts a `.PT` database the way the C++ app loads it, culling included, into a
/// database whose tree counts as entirely unsaved.
///
/// Names become UTF-8 (see [`ImportReport::repaired_names`]). Siblings that end up
/// with the same name are merged rather than one silently replacing the other, as
/// happens when the C++ app loads such a file. Settings out of their ranges are clamped
/// before culling.
pub fn import_legacy(legacy: &pt_legacy::Database) -> (Database, ImportReport) {
    let (mut db, mut report) = convert_legacy(legacy);
    report.culled = db.tree.cull(db.settings.cull_seconds);
    (db, report)
}

/// [`import_legacy`] without the culling: the tree as the file holds it, repaired.
pub(crate) fn convert_legacy(legacy: &pt_legacy::Database) -> (Database, ImportReport) {
    let mut report = ImportReport {
        version: legacy.version,
        ..ImportReport::default()
    };
    let mut settings = settings_from_legacy(legacy, &mut report);
    // Unlike the C++ app, keep a damaged culling setting from culling nearly everything.
    settings.clamp_to_ranges();

    let root = &legacy.root;
    let mut builder = TreeBuilder::new(1, &decode(&root.name, &mut report.repaired_names), true);
    builder.root_flags(tag_from_legacy(root.tag, &mut report), root.hidden);
    report.nodes = 1;
    add_days(&mut builder, 1, root, &mut report);
    let mut next_key = 2u32;
    let mut stack: Vec<(&pt_legacy::Node, u32)> = root.children.iter().map(|c| (c, 1)).collect();
    while let Some((node, parent)) = stack.pop() {
        let key = next_key;
        next_key += 1;
        let name = decode(&node.name, &mut report.repaired_names);
        let tag = tag_from_legacy(node.tag, &mut report);
        builder.node(key, Some(parent), &name, tag, node.hidden);
        report.nodes += 1;
        add_days(&mut builder, key, node, &mut report);
        stack.extend(node.children.iter().map(|c| (c, key)));
    }
    let (tree, repairs) = builder.build();
    report.repairs = repairs;
    (Database { settings, tree }, report)
}

fn add_days(
    builder: &mut TreeBuilder,
    key: u32,
    node: &pt_legacy::Node,
    report: &mut ImportReport,
) {
    for d in &node.days {
        report.days += 1;
        let (y, m, day) = d.day.ymd();
        let Some(date) = Date::from_ymd(y, m, day) else {
            report.invalid_dates += 1;
            continue;
        };
        // The C++ app keeps the counts in signed ints but only ever adds to them, so
        // reinterpreting the bits keeps every value, wrapped ones included.
        builder.day(
            key,
            Day {
                date,
                first_minute: d.first_minute,
                active_seconds: d.active_seconds,
                semi_idle_seconds: d.semi_idle_seconds,
                keys: d.keys as u32,
                left_clicks: d.left_clicks as u32,
                right_clicks: d.right_clicks as u32,
                scroll_wheel: d.scroll_wheel as u32,
            },
        );
    }
}

fn tag_from_legacy(tag: i32, report: &mut ImportReport) -> usize {
    match usize::try_from(tag) {
        Ok(t) if t < MAX_TAGS => t,
        _ => {
            report.invalid_tags += 1;
            0
        }
    }
}

fn settings_from_legacy(legacy: &pt_legacy::Database, report: &mut ImportReport) -> Settings {
    // The C++ app keeps preferences in unsigned ints.
    let p = |i: usize| legacy.prefs[i] as u32;
    let mut tags = Tag::defaults();
    for (slot, t) in tags.iter_mut().zip(&legacy.tags) {
        slot.name = decode(t.name_bytes(), &mut report.repaired_names).into_owned();
        slot.color = Rgb::from_colorref(t.color);
    }
    Settings {
        sample_seconds: p(pref::SAMPLE),
        idle_seconds: p(pref::IDLE),
        semi_idle_seconds: p(pref::SEMI_IDLE),
        autosave_minutes: p(pref::AUTOSAVE),
        cull_seconds: p(pref::CULL),
        away_dialog_minutes: p(pref::AWAY),
        controller_polls_per_second: p(pref::XINPUT_FREQUENCY),
        controller_counts_as_input: p(pref::XINPUT) != 0,
        fullscreen_counts_as_input: p(pref::FOREGROUND_FULLSCREEN) != 0,
        capture_counts_as_input: false,
        discard_idle_tail: false,
        record_intervals: true,
        away_auto_minutes: p(pref::AWAY_AUTO),
        day_start_hour: p(pref::DAY_START),
        // The file stores seconds; the C++ app keeps (and shows) whole minutes.
        min_filter_minutes: (legacy.min_filter_seconds / 60) as u32,
        fold_level: legacy.fold_level as u32,
        tags,
        rules: Vec::new(),
    }
}

/// Text from a `.PT` file: UTF-8, with any bytes that aren't valid UTF-8 read as
/// Windows-1252, the ANSI code page old Western installs wrote.
pub fn decode<'a>(bytes: &'a [u8], repaired: &mut usize) -> Cow<'a, str> {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Cow::Borrowed(s);
    }
    *repaired += 1;
    let mut out = String::with_capacity(bytes.len() + 8);
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(chunk.invalid().iter().map(|&b| windows_1252(b)));
    }
    Cow::Owned(out)
}

/// One Windows-1252 byte as a character. The five bytes the code page leaves undefined
/// map to the control characters of the same value, as Windows itself does.
fn windows_1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '\u{20AC}', '\u{81}', '\u{201A}', '\u{192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{2C6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8D}', '\u{17D}',
        '\u{8F}', '\u{90}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}',
        '\u{2014}', '\u{2DC}', '\u{2122}', '\u{161}', '\u{203A}', '\u{153}', '\u{9D}', '\u{17E}',
        '\u{178}',
    ];
    match b {
        0x80..=0x9F => HIGH[usize::from(b - 0x80)],
        _ => char::from(b),
    }
}

/// What [`export_legacy`] couldn't carry over.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportReport {
    /// Day records outside 2000-2127, which the format can't hold.
    pub skipped_days: usize,
    /// Tags past the format's fifteen.
    pub skipped_tags: Vec<String>,
    /// Number of tracking rules the format cannot store.
    pub skipped_rules: usize,
    /// Tag names longer than the format's 31 bytes, cut short.
    pub shortened_tag_names: usize,
    /// Intervals among the tree's unsaved changes; the format only has daily totals.
    pub skipped_intervals: usize,
    /// Daily limits on nodes and tags, which the format cannot store.
    pub skipped_limits: usize,
}

fn count_limits(db: &Database) -> usize {
    let tags = db.settings.tags.iter().filter(|tag| tag.daily_limit > 0);
    let nodes = db
        .tree
        .ids()
        .filter(|&id| db.tree.node(id).daily_limit() > 0);
    tags.count() + nodes.count()
}

/// Converts to a version 14 `.PT` database the C++ app can load.
pub fn export_legacy(db: &Database) -> (pt_legacy::Database, ExportReport) {
    let mut report = ExportReport {
        skipped_rules: db.settings.rules.len(),
        skipped_intervals: db.tree.changes().intervals().count(),
        skipped_limits: count_limits(db),
        ..ExportReport::default()
    };
    let s = &db.settings;
    let mut prefs = [0i32; pt_legacy::NUM_PREFS];
    prefs[pref::SAMPLE] = s.sample_seconds as i32;
    prefs[pref::IDLE] = s.idle_seconds as i32;
    prefs[pref::SEMI_IDLE] = s.semi_idle_seconds as i32;
    prefs[pref::AUTOSAVE] = s.autosave_minutes as i32;
    prefs[pref::CULL] = s.cull_seconds as i32;
    prefs[pref::AWAY] = s.away_dialog_minutes as i32;
    prefs[pref::XINPUT_FREQUENCY] = s.controller_polls_per_second as i32;
    prefs[pref::XINPUT] = i32::from(s.controller_counts_as_input);
    prefs[pref::FOREGROUND_FULLSCREEN] = i32::from(s.fullscreen_counts_as_input);
    prefs[pref::AWAY_AUTO] = s.away_auto_minutes as i32;
    prefs[pref::DAY_START] = s.day_start_hour as i32;

    let defaults = Tag::defaults();
    let tags = (0..MAX_TAGS)
        .map(|i| {
            let tag = s.tags.get(i).unwrap_or(&defaults[i]);
            if tag.name.len() >= pt_legacy::TAG_NAME_LEN {
                report.shortened_tag_names += 1;
            }
            pt_legacy::Tag::new(&tag.name, tag.color.to_colorref())
        })
        .collect();
    report.skipped_tags = s
        .tags
        .iter()
        .skip(MAX_TAGS)
        .map(|t| t.name.clone())
        .collect();

    let root = export_tree(&db.tree, &mut report);
    let legacy = pt_legacy::Database {
        version: pt_legacy::CURRENT_VERSION,
        tags,
        min_filter_seconds: s.min_filter_minutes.saturating_mul(60).min(i32::MAX as u32) as i32,
        fold_level: s.fold_level as i32,
        prefs,
        root,
    };
    (legacy, report)
}

/// Builds the `.PT` node tree bottom up, without recursion (the tree may be deep).
fn export_tree(tree: &Tree, report: &mut ExportReport) -> pt_legacy::Node {
    struct Frame {
        id: pt_core::NodeId,
        next_child: usize,
        children: Vec<pt_legacy::Node>,
    }
    let frame = |id| Frame {
        id,
        next_child: 0,
        children: Vec::new(),
    };
    let mut stack = vec![frame(tree.root())];
    loop {
        let top = stack.last_mut().expect("the stack holds at least the root");
        if let Some(&child) = tree.node(top.id).children().get(top.next_child) {
            top.next_child += 1;
            stack.push(frame(child));
            continue;
        }
        let Frame { id, children, .. } = stack.pop().expect("checked above");
        let node = tree.node(id);
        let done = pt_legacy::Node {
            name: node.name().as_bytes().to_vec(),
            tag: if node.tag() < MAX_TAGS {
                node.tag() as i32
            } else {
                0
            },
            hidden: node.is_hidden(),
            // Newest first, as the C++ app keeps them.
            days: node
                .days()
                .iter()
                .rev()
                .filter_map(|d| {
                    let (y, m, day) = d.date.ymd();
                    let Some(stamp) = DayStamp::from_ymd(y, m, day) else {
                        report.skipped_days += 1;
                        return None;
                    };
                    Some(pt_legacy::Day {
                        day: stamp,
                        first_minute: d.first_minute,
                        active_seconds: d.active_seconds,
                        semi_idle_seconds: d.semi_idle_seconds,
                        keys: d.keys as i32,
                        left_clicks: d.left_clicks as i32,
                        right_clicks: d.right_clicks as i32,
                        scroll_wheel: d.scroll_wheel as i32,
                    })
                })
                .collect(),
            children,
        };
        match stack.last_mut() {
            Some(parent) => parent.children.push(done),
            None => return done,
        }
    }
}
