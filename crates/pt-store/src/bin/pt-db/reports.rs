use std::path::Path;

pub use pt_core::stats::reports::Format;
use pt_core::{Database, stats::Filter};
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
    let filter = parse_filter(&db, flags)?;
    export_report(path, &db, &filter, format, false).map_err(|err| format!("{output}: {err}"))
}

fn parse_filter(db: &Database, flags: &[String]) -> Result<Filter, String> {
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
