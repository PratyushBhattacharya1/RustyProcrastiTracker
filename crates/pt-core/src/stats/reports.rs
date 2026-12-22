//! CSV and JSON reports from selected day records. Reports never include tracking rules.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::{self, Write};

use serde::Serialize;

use crate::{Database, Day, Interval, NodeId, Settings, Tree};

use super::timeline::date_time;
use super::{Filter, accumulate, counted, days_in_view};

#[derive(Clone, Copy)]
pub enum Format {
    PathsCsv,
    TagsCsv,
    TreeJson,
    TimelineCsv,
}

/// Writes a report. `intervals` are the database's in the filter's dates, in order of
/// their start; only the timeline uses them.
pub fn write(
    out: impl Write,
    db: &Database,
    filter: &Filter,
    format: Format,
    intervals: &[Interval],
) -> io::Result<()> {
    match format {
        Format::PathsCsv => paths_csv(out, db, filter),
        Format::TagsCsv => tags_csv(out, db, filter),
        Format::TreeJson => tree_json(out, db, filter),
        Format::TimelineCsv => timeline_csv(out, db, filter, intervals),
    }
}

struct View<'a> {
    db: &'a Database,
    filter: &'a Filter,
    order: Vec<NodeId>,
    tags: Vec<usize>,
    counts: Vec<bool>,
    visible: Vec<bool>,
}

impl<'a> View<'a> {
    fn new(db: &'a Database, filter: &'a Filter) -> Self {
        let tree = &db.tree;
        let matched = counted(tree, filter);
        let mut visible = vec![false; tree.id_bound()];
        visible[tree.root().index()] = true;
        for &id in matched.order.iter().rev() {
            let node = tree.node(id);
            if matched.counts[id.index()] && !days_in_view(tree, id, filter).is_empty() {
                visible[id.index()] = true;
            }
            if visible[id.index()]
                && let Some(parent) = node.parent()
            {
                visible[parent.index()] = true;
            }
        }
        Self {
            db,
            filter,
            order: matched.order,
            tags: matched.tag,
            counts: matched.counts,
            visible,
        }
    }

    fn nodes(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.order
            .iter()
            .copied()
            .filter(|id| self.visible[id.index()])
    }

    fn days(&self, id: NodeId) -> Cow<'_, [Day]> {
        if self.counts[id.index()] {
            days_in_view(&self.db.tree, id, self.filter)
        } else {
            Cow::Borrowed(&[])
        }
    }
}

fn tag_name(settings: &Settings, slot: usize) -> &str {
    settings.tags.get(slot).map_or("", |tag| &tag.name)
}

fn path(tree: &Tree, mut id: NodeId) -> String {
    let mut components = Vec::new();
    while let Some(parent) = tree.node(id).parent() {
        components.push(tree.node(id).name());
        id = parent;
    }
    components.reverse();
    components.join(" - ")
}

/// Avoid interpreting titles or tag names as spreadsheet formulas. JSON preserves the
/// exact text for programmatic consumers.
fn spreadsheet_text(text: &str) -> Cow<'_, str> {
    let first = text.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
    if text.starts_with(['\t', '\r', '\n'])
        || first.starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠'])
    {
        Cow::Owned(format!("'{text}"))
    } else {
        Cow::Borrowed(text)
    }
}

fn csv<W: Write>(out: W) -> csv::Writer<W> {
    csv::WriterBuilder::new()
        .has_headers(false)
        .quote_style(csv::QuoteStyle::NonNumeric)
        .terminator(csv::Terminator::CRLF)
        .from_writer(out)
}

fn paths_csv(out: impl Write, db: &Database, filter: &Filter) -> io::Result<()> {
    let view = View::new(db, filter);
    let mut writer = csv(out);
    writer.write_record([
        "node_id",
        "path",
        "tag_id",
        "tag",
        "active_seconds",
        "semi_idle_seconds",
        "keys",
        "left_clicks",
        "right_clicks",
        "scroll_wheel",
    ])?;
    for id in view.nodes() {
        let days = view.days(id);
        if days.is_empty() {
            continue;
        }
        let mut sums = [0u64; 6];
        for day in days.iter() {
            for (sum, count) in sums.iter_mut().zip([
                day.active_seconds,
                day.semi_idle_seconds,
                day.keys,
                day.left_clicks,
                day.right_clicks,
                day.scroll_wheel,
            ]) {
                *sum = sum.saturating_add(u64::from(count));
            }
        }
        let slot = view.tags[id.index()];
        let title = path(&db.tree, id);
        writer.serialize((
            db.tree.node(id).key(),
            spreadsheet_text(&title),
            slot,
            spreadsheet_text(tag_name(&db.settings, slot)),
            sums[0],
            sums[1],
            sums[2],
            sums[3],
            sums[4],
            sums[5],
        ))?;
    }
    writer.flush()
}

fn tags_csv(out: impl Write, db: &Database, filter: &Filter) -> io::Result<()> {
    let acc = accumulate(&db.tree, filter);
    let mut writer = csv(out);
    writer.write_record(["date", "tag_id", "tag", "active_seconds"])?;
    for (date, tags) in acc.days() {
        for (&slot, &seconds) in tags {
            if seconds > 0 {
                writer.serialize((
                    date.to_string(),
                    slot,
                    spreadsheet_text(tag_name(&db.settings, slot)),
                    seconds,
                ))?;
            }
        }
    }
    writer.flush()
}

fn timeline_csv(
    out: impl Write,
    db: &Database,
    filter: &Filter,
    intervals: &[Interval],
) -> io::Result<()> {
    let matched = counted(&db.tree, filter);
    let mut writer = csv(out);
    writer.write_record(["start", "end", "seconds", "date", "path", "tag_id", "tag"])?;
    let dates = filter.first..=filter.last;
    for interval in intervals.iter().filter(|i| dates.contains(&i.day)) {
        let i = interval.node.index();
        if !matched.counts[i] {
            continue;
        }
        let title = path(&db.tree, interval.node);
        let slot = matched.tag[i];
        for span in filter.parts(interval.span) {
            writer.serialize((
                date_time(span.start),
                date_time(span.end()),
                span.seconds,
                interval.day.to_string(),
                spreadsheet_text(&title),
                slot,
                spreadsheet_text(tag_name(&db.settings, slot)),
            ))?;
        }
    }
    writer.flush()
}

#[derive(Serialize)]
struct JsonDay {
    date: String,
    first_minute: u16,
    active_seconds: u32,
    semi_idle_seconds: u32,
    keys: u32,
    left_clicks: u32,
    right_clicks: u32,
    scroll_wheel: u32,
}

impl From<&Day> for JsonDay {
    fn from(day: &Day) -> Self {
        Self {
            date: day.date.to_string(),
            first_minute: day.first_minute,
            active_seconds: day.active_seconds,
            semi_idle_seconds: day.semi_idle_seconds,
            keys: day.keys,
            left_clicks: day.left_clicks,
            right_clicks: day.right_clicks,
            scroll_wheel: day.scroll_wheel,
        }
    }
}

#[derive(Serialize)]
struct JsonNode<'a> {
    id: u32,
    parent: Option<u32>,
    name: &'a str,
    tag_id: usize,
    effective_tag_id: usize,
    hidden: bool,
    days: Vec<JsonDay>,
}

#[derive(Serialize)]
struct JsonTag<'a> {
    id: usize,
    name: &'a str,
    color: String,
}

fn tree_json(mut out: impl Write, db: &Database, filter: &Filter) -> io::Result<()> {
    let view = View::new(db, filter);
    let tree = &db.tree;
    let mut used = BTreeSet::new();
    for id in view.nodes() {
        used.insert(tree.node(id).tag());
        used.insert(view.tags[id.index()]);
    }
    let tags: Vec<_> = used
        .into_iter()
        .filter_map(|id| {
            let tag = db.settings.tags.get(id)?;
            Some(JsonTag {
                id,
                name: &tag.name,
                color: tag.color.to_string(),
            })
        })
        .collect();

    out.write_all(b"{\"version\":1,\"tags\":")?;
    serde_json::to_writer(&mut out, &tags).map_err(io::Error::other)?;
    out.write_all(b",\"nodes\":[")?;
    for (index, id) in view.nodes().enumerate() {
        if index > 0 {
            out.write_all(b",")?;
        }
        let node = tree.node(id);
        let row = JsonNode {
            id: node.key(),
            parent: node.parent().map(|parent| tree.node(parent).key()),
            name: node.name(),
            tag_id: node.tag(),
            effective_tag_id: view.tags[id.index()],
            hidden: node.is_hidden(),
            days: view.days(id).iter().map(JsonDay::from).collect(),
        };
        serde_json::to_writer(&mut out, &row).map_err(io::Error::other)?;
    }
    out.write_all(b"]}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::tests::{date, day};

    #[test]
    fn exports_own_time_and_effective_tags_from_the_filtered_view() {
        let mut db = Database::default();
        let parent = db.tree.insert_path(&["app"]);
        let child_name = "＝test,\"name\"\nwith a line break";
        let leaf = db.tree.insert_path(&["app", child_name]);
        let excluded = db.tree.insert_path(&["app", "secret"]);
        let other = db.tree.insert_path(&["other"]);
        let zero = db.tree.insert_path(&["app", "zero"]);

        db.settings.tags[2].name = "=tag".into();
        db.tree.set_tag(parent, 2);
        db.tree.set_hidden(excluded, true);
        db.tree.add_day(parent, day("2020-01-01", 1, 30));
        db.tree.add_day(leaf, day("2020-01-01", 2, 120));
        db.tree.add_day(leaf, day("2020-01-02", 2, 500));
        db.tree.add_day(excluded, day("2020-01-01", 3, 13));
        db.tree.add_day(other, day("2020-01-01", 4, 9));
        db.tree.add_day(zero, day("2020-01-01", 5, 0));
        let filter = Filter {
            first: date("2020-01-01"),
            last: date("2020-01-01"),
            program: Some(parent),
            exclude_hidden: true,
            ..Filter::default()
        };

        let mut out = Vec::new();
        write(&mut out, &db, &filter, Format::PathsCsv, &[]).unwrap();
        let rows: Vec<_> = csv::Reader::from_reader(out.as_slice())
            .records()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            (&rows[0][1], &rows[0][3], &rows[0][4]),
            ("app", "'=tag", "30")
        );
        assert_eq!(
            (&rows[1][1], &rows[1][4], &rows[1][6]),
            ("app - zero", "0", "1")
        );
        assert_eq!(&rows[2][1], format!("app - {child_name}"));
        assert_eq!(&rows[2][4], "120");
        assert_eq!(spreadsheet_text(" \t=tag"), "' \t=tag");

        out.clear();
        write(&mut out, &db, &filter, Format::TagsCsv, &[]).unwrap();
        let tags: Vec<_> = csv::Reader::from_reader(out.as_slice())
            .records()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(tags.len(), 1);
        assert_eq!(
            (&tags[0][0], &tags[0][1], &tags[0][2], &tags[0][3]),
            ("2020-01-01", "2", "'=tag", "150")
        );

        out.clear();
        write(&mut out, &db, &filter, Format::TreeJson, &[]).unwrap();
        let tree: serde_json::Value = serde_json::from_slice(&out).unwrap();
        let nodes = tree["nodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 4);
        assert_eq!(nodes[2]["name"], "zero");
        assert_eq!(nodes[2]["days"][0]["keys"], 1);
        assert_eq!(nodes[3]["name"], child_name);
        assert_eq!(nodes[3]["parent"], nodes[1]["id"]);
        assert_eq!(nodes[3]["effective_tag_id"], 2);
        assert_eq!(nodes[3]["days"][0]["active_seconds"], 120);
        assert_eq!(tree["tags"][1]["name"], "=tag");
    }

    #[test]
    fn the_timeline_lists_matching_intervals_with_clock_times() {
        let mut db = Database::default();
        let app = db.tree.insert_path(&["app", "a window"]);
        let other = db.tree.insert_path(&["other"]);
        db.settings.tags[2].name = "=tag".into();
        db.tree.set_tag(app, 2);
        let midnight = i64::from(date("2020-01-02").days_since_epoch()) * 86_400;
        let interval = |node, on: &str, start| Interval {
            node,
            day: date(on),
            span: crate::Span {
                start,
                seconds: 7200,
            },
        };
        let intervals = [
            interval(app, "2020-01-01", midnight - 3600),
            interval(other, "2020-01-02", midnight),
            interval(app, "2020-01-02", midnight),
        ];
        for i in &intervals {
            db.tree.add_day(i.node, day(&i.day.to_string(), 0, 7200));
        }
        let mut filter = Filter {
            last: date("2020-01-01"),
            text: "app".into(),
            ..Filter::default()
        };
        let rows = |filter: &Filter| {
            let mut out = Vec::new();
            write(&mut out, &db, filter, Format::TimelineCsv, &intervals).unwrap();
            csv::Reader::from_reader(out.as_slice())
                .records()
                .map(|row| row.unwrap().iter().collect::<Vec<_>>().join("|"))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rows(&filter),
            ["2020-01-01 23:00:00|2020-01-02 01:00:00|7200|2020-01-01|app - a window|2|'=tag"]
        );
        // Only the part within the hours is written.
        let night = crate::stats::timeline::Hours::new(0, 30).unwrap();
        let time = crate::stats::timeline::TimeInHours::new(night, &db.tree, &intervals);
        filter.hours = Some(time.into());
        assert_eq!(
            rows(&filter),
            ["2020-01-02 00:00:00|2020-01-02 00:30:00|1800|2020-01-01|app - a window|2|'=tag"]
        );
    }
}
