use std::path::Path;

pub use pt_core::stats::reports::Format;
use pt_core::stats::timeline::{Hours, TimeInHours};
use pt_core::{Database, Date, Interval, stats::Filter};
use pt_store::{export_report, read_database};

pub fn run(args: &[String], format: Format) -> Result<(), String> {
    let [input, output, flags @ ..] = args else {
        return Err("report export requires an input and an output path".into());
    };
    let path = Path::new(output);
    if path.try_exists().map_err(|err| err.to_string())? {
        return Err(format!("{output} already exists"));
    }
    let db = read_database(Path::new(input)).map_err(|err| format!("{input}: {err}"))?;
    // A database read from a file holds its intervals as unsaved ones.
    let every_day = Date::MIN..=Date::MAX;
    let intervals = db
        .tree
        .changes()
        .current_intervals(&db.tree, [], &every_day);
    let filter = parse_filter(&db, &intervals, flags)?;
    export_report(path, &db, &filter, format, &intervals, false)
        .map_err(|err| format!("{output}: {err}"))
}

/// Hours of the day such as `22:00-6:00`, or `None` for the whole day.
fn parse_hours(text: &str) -> Result<Option<Hours>, String> {
    let minute = |time: &str| {
        let (hour, minute) = time.split_once(':')?;
        let (hour, minute): (u16, u16) = (hour.parse().ok()?, minute.parse().ok()?);
        (hour <= 24 && minute < 60 && hour * 60 + minute <= 24 * 60).then_some(hour * 60 + minute)
    };
    let invalid = || format!("invalid hours {text}, expected for example 9:00-17:30");
    let (from, to) = text.split_once('-').ok_or_else(invalid)?;
    let (from, to) = minute(from).zip(minute(to)).ok_or_else(invalid)?;
    // Midnight ends the day before as well as it starts one.
    Ok(Hours::new(
        from % (24 * 60),
        if to == 0 { 24 * 60 } else { to },
    ))
}

fn parse_filter(db: &Database, intervals: &[Interval], flags: &[String]) -> Result<Filter, String> {
    let mut filter = Filter::default();
    let mut arguments = flags.iter().map(String::as_str);
    while let Some(flag) = arguments.next() {
        if flag == "--exclude-hidden" {
            filter.exclude_hidden = true;
            continue;
        }
        let value = arguments
            .next()
            .ok_or_else(|| format!("{flag} requires a value"))?;
        match flag {
            "--from" => {
                filter.first = value
                    .parse()
                    .map_err(|_| format!("invalid date for {flag}"))?
            }
            "--through" => {
                filter.last = value
                    .parse()
                    .map_err(|_| format!("invalid date for {flag}"))?
            }
            "--text" => filter.text = value.to_owned(),
            "--hours" => {
                filter.hours = parse_hours(value)?
                    .map(|hours| TimeInHours::new(hours, &db.tree, intervals).into());
            }
            "--program" => {
                filter.program = Some(
                    db.tree
                        .child(db.tree.root(), value)
                        .ok_or("program filter matches no top-level program")?,
                );
            }
            "--include-tag" => {
                filter.tags.include.insert(tag_id(db, value)?);
            }
            "--exclude-tag" => {
                filter.tags.exclude.insert(tag_id(db, value)?);
            }
            _ => return Err(format!("unknown report filter {flag}")),
        }
    }
    if filter.first > filter.last {
        return Err("--from must not be later than --through".into());
    }
    Ok(filter)
}

fn tag_id(db: &Database, name: &str) -> Result<usize, String> {
    let mut matches = db
        .settings
        .tags
        .iter()
        .enumerate()
        .filter(|(_, tag)| tag.name == name);
    let (id, _) = matches.next().ok_or("tag filter matches no tag name")?;
    if matches.next().is_some() {
        return Err("tag filter matches more than one tag name".into());
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_are_two_clock_times() {
        let hours = |text| parse_hours(text).map(|h| h.map(|h| (h.from_minute(), h.to_minute())));
        assert_eq!(hours("9:00-17:30"), Ok(Some((540, 1050))));
        assert_eq!(hours("22:00-06:00"), Ok(Some((1320, 360))));
        assert_eq!(hours("22:00-0:00"), Ok(Some((1320, 1440))));
        assert_eq!(hours("0:00-24:00"), Ok(None));
        for bad in ["", "9-17", "9:00", "9:60-10:00", "9:00-24:30", "x:00-1:00"] {
            assert!(hours(bad).is_err(), "{bad}");
        }
    }
}
