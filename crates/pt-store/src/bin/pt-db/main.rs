//! `pt-db`: inspects, converts and benchmarks ProcrastiTracker databases.

mod bench;
mod reports;

use std::path::Path;
use std::process::ExitCode;

use pt_store::{Store, export_legacy, import_legacy};

const USAGE: &str = "\
pt-db: inspects, converts and benchmarks ProcrastiTracker databases.

USAGE:
  pt-db import IN.PT OUT.sqlite    convert a C++ database, as the app does on first run
  pt-db export IN.sqlite OUT.PT    write a .PT file the C++ app can load
  pt-db export-csv IN OUT.csv [FILTERS]       write one row per path
  pt-db export-tags-csv IN OUT.csv [FILTERS]  write daily active seconds by tag
  pt-db export-json IN OUT.json [FILTERS]     write the tree and selected day records
  pt-db export-timeline-csv IN OUT.csv [FILTERS]  write when time was spent, in order
  pt-db stats FILE...              node and day counts of .PT or SQLite databases
  pt-db check FILE.sqlite          integrity check, and whether loading needs repairs
  pt-db bench FILE.PT... [--runs N] [--warmup N] [--out FILE.md]
                                   time the Rust data layer against these databases

FILTERS:
  --from YYYY-MM-DD  --through YYYY-MM-DD  --text TEXT  --program NAME
  --include-tag NAME  --exclude-tag NAME  --exclude-hidden
  --hours 9:00-17:30               only time recorded as spent between these times

Reports contain names from the database. Console output contains only counts or status.
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("import") => import(&args[1..]),
        Some("export") => export(&args[1..]),
        Some("export-csv") => reports::run(&args[1..], reports::Format::PathsCsv),
        Some("export-tags-csv") => reports::run(&args[1..], reports::Format::TagsCsv),
        Some("export-json") => reports::run(&args[1..], reports::Format::TreeJson),
        Some("export-timeline-csv") => reports::run(&args[1..], reports::Format::TimelineCsv),
        Some("stats") => stats(&args[1..]),
        Some("check") => check(&args[1..]),
        Some("bench") => bench::run(&args[1..]),
        Some("-h" | "--help" | "help") | None => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(other) => Err(format!("unknown command {other:?}\n\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("pt-db: {e}");
            ExitCode::FAILURE
        }
    }
}

fn two_paths<'a>(args: &'a [String], what: &str) -> Result<(&'a Path, &'a Path), String> {
    match args {
        [a, b] => Ok((Path::new(a), Path::new(b))),
        _ => Err(format!("{what} takes two paths\n\n{USAGE}")),
    }
}

fn import(args: &[String]) -> Result<(), String> {
    let (input, output) = two_paths(args, "import")?;
    if output.exists() {
        return Err(format!("{} already exists", output.display()));
    }
    let legacy = pt_legacy::read_file(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let (mut db, report) = import_legacy(&legacy);
    let store = Store::create(output, &mut db).map_err(|e| format!("{}: {e}", output.display()))?;
    if let Some(name) = input.file_name() {
        store
            .set_meta("imported_from", &name.to_string_lossy())
            .map_err(|e| e.to_string())?;
    }
    store
        .set_meta("imported_version", &legacy.version.to_string())
        .map_err(|e| e.to_string())?;
    println!(
        "imported version {} file: {} nodes, {} day records",
        report.version, report.nodes, report.days
    );
    println!(
        "load-time culling moved {} day records and removed {} nodes",
        report.culled.days_moved, report.culled.nodes_removed
    );
    if !report.is_clean() {
        println!(
            "repaired: {} names that weren't UTF-8, {} bad tags, {} impossible dates dropped, {:?}",
            report.repaired_names, report.invalid_tags, report.invalid_dates, report.repairs
        );
    }
    print_shape(output, &db.tree.shape());
    Ok(())
}

fn export(args: &[String]) -> Result<(), String> {
    let (input, output) = two_paths(args, "export")?;
    if output.exists() {
        return Err(format!("{} already exists", output.display()));
    }
    let db = load(input)?;
    let (legacy, report) = export_legacy(&db);
    pt_legacy::write_file(&legacy, output).map_err(|e| format!("{}: {e}", output.display()))?;
    if report != Default::default() {
        println!(
            "export losses: {} days, {} tags, {} shortened tag names, {} tracking rules, \
             {} intervals",
            report.skipped_days,
            report.skipped_tags.len(),
            report.shortened_tag_names,
            report.skipped_rules,
            report.skipped_intervals
        );
    }
    print_shape(output, &db.tree.shape());
    Ok(())
}

fn stats(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err(format!("stats takes at least one file\n\n{USAGE}"));
    }
    for arg in args {
        let path = Path::new(arg);
        let shape = if is_sqlite(path)? {
            load(path)?.tree.shape()
        } else {
            let legacy = pt_legacy::read_file(path).map_err(|e| format!("{arg}: {e}"))?;
            import_legacy(&legacy).0.tree.shape()
        };
        print_shape(path, &shape);
    }
    Ok(())
}

fn check(args: &[String]) -> Result<(), String> {
    let [arg] = args else {
        return Err(format!("check takes one file\n\n{USAGE}"));
    };
    let path = Path::new(arg);
    if !path.exists() {
        return Err(format!("{arg} doesn't exist"));
    }
    let mut store = Store::open(path).map_err(|e| format!("{arg}: {e}"))?;
    let conn = store.connection();
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let broken_links: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .map_err(|e| e.to_string())?;
    let (db, report) = store.load().map_err(|e| format!("{arg}: {e}"))?;
    println!("integrity check: {integrity}");
    println!("rows pointing at missing nodes: {broken_links}");
    if report.is_clean() {
        println!("loads without repairs");
    } else {
        println!("loading repairs: {report:?}");
    }
    print_shape(path, &db.tree.shape());
    if integrity != "ok" || broken_links != 0 || !report.is_clean() {
        return Err("problems found".into());
    }
    Ok(())
}

fn load(path: &Path) -> Result<pt_core::Database, String> {
    if !path.exists() {
        return Err(format!("{} doesn't exist", path.display()));
    }
    let mut store = Store::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (db, _) = store
        .load()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(db)
}

fn is_sqlite(path: &Path) -> Result<bool, String> {
    use std::io::Read;
    let mut header = [0u8; 16];
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let n = file.read(&mut header).map_err(|e| e.to_string())?;
    Ok(n == 16 && &header == b"SQLite format 3\0")
}

fn print_shape(path: &Path, s: &pt_core::Shape) {
    println!(
        "{}: {} nodes ({} leaves, {} one-child, {} multi-child), {} day records, depth {}, {:.1} hours",
        path.display(),
        s.nodes,
        s.leaves,
        s.one_child,
        s.multi_child,
        s.days,
        s.max_depth,
        s.active_seconds as f64 / 3600.0
    );
}
