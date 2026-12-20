//! `pt-db bench`: times the Rust data layer on `.PT` databases, step by step, next to
//! the work the C++ app does for the same job.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use pt_core::{Date, Day};
use pt_store::{Store, export_legacy, import_legacy};

/// Samples in one autosave interval at the default settings (10 minutes, every 5 s).
const SAMPLES_PER_AUTOSAVE: u32 = 120;

const STEPS: [&str; 8] = [
    "Read .PT and cull, as the C++ app loads (ms)",
    "Import: convert to the Rust tree (ms)",
    "Import: write the SQLite file (ms)",
    "Startup: open and load SQLite (ms)",
    "Startup: cull and save (ms)",
    "Daily backup, before the day's first save (ms)",
    "Autosave after 10 minutes of samples (ms)",
    "Export to .PT (ms)",
];

struct Options {
    files: Vec<PathBuf>,
    runs: usize,
    warmup: usize,
    out: Option<PathBuf>,
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        files: Vec::new(),
        runs: 5,
        warmup: 1,
        out: None,
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--runs" => {
                o.runs = value("--runs")?
                    .parse()
                    .map_err(|_| "--runs takes a number")?
            }
            "--warmup" => {
                o.warmup = value("--warmup")?
                    .parse()
                    .map_err(|_| "--warmup takes a number")?
            }
            "--out" => o.out = Some(value("--out")?.into()),
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            file => o.files.push(file.into()),
        }
    }
    if o.files.is_empty() || o.runs == 0 {
        return Err("bench needs at least one .PT file and --runs of 1 or more".into());
    }
    Ok(o)
}

struct FileResult {
    name: String,
    steps: Vec<[f64; STEPS.len()]>,
    pt_kib: u64,
    sqlite_kib: u64,
    shape: pt_core::Shape,
}

pub fn run(args: &[String]) -> Result<(), String> {
    let o = parse(args)?;
    let work = std::env::temp_dir().join("pt-db-bench");
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let mut results = Vec::new();
    for file in &o.files {
        results.push(bench_file(file, &o, &work)?);
    }
    let report = markdown(&results, &o);
    print!("{report}");
    if let Some(out) = &o.out {
        std::fs::write(out, &report).map_err(|e| format!("{}: {e}", out.display()))?;
        eprintln!("wrote {}", out.display());
    }
    Ok(())
}

fn bench_file(path: &Path, o: &Options, work: &Path) -> Result<FileResult, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut result = FileResult {
        name: name.clone(),
        steps: Vec::new(),
        pt_kib: std::fs::metadata(path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .len()
            / 1024,
        sqlite_kib: 0,
        shape: pt_core::Shape::default(),
    };
    for i in 0..o.warmup + o.runs {
        let kind = if i < o.warmup { "warm-up" } else { "run" };
        eprint!("{name}: {kind} {}/{} ... ", i + 1, o.warmup + o.runs);
        let (steps, sqlite_bytes, shape) = one_run(path, work, i)?;
        eprintln!("load {:.0} ms, autosave {:.1} ms", steps[3], steps[5]);
        if i >= o.warmup {
            result.steps.push(steps);
        }
        result.sqlite_kib = sqlite_bytes / 1024;
        result.shape = shape;
    }
    Ok(result)
}

fn time<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let start = Instant::now();
    let value = f();
    (value, start.elapsed().as_secs_f64() * 1000.0)
}

fn one_run(
    path: &Path,
    work: &Path,
    i: usize,
) -> Result<([f64; STEPS.len()], u64, pt_core::Shape), String> {
    let mut t = [0.0; STEPS.len()];
    let db_path = work.join(format!("run{i}.sqlite"));
    let pt_path = work.join(format!("run{i}.PT"));
    remove(&db_path);
    remove(&pt_path);
    let err = |e: &dyn std::fmt::Display| e.to_string();

    let (legacy, ms) = time(|| -> Result<_, String> {
        let mut legacy = pt_legacy::read_file(path).map_err(|e| err(&e))?;
        pt_legacy::cull::apply_load_culling(&mut legacy.root, legacy.prefs[pt_legacy::pref::CULL]);
        Ok(legacy)
    });
    let legacy = legacy?;
    t[0] = ms;

    let ((mut db, _), ms) = time(|| import_legacy(&legacy));
    t[1] = ms;
    drop(legacy);

    let (store, ms) = time(|| Store::create(&db_path, &mut db));
    drop(store.map_err(|e| err(&e))?);
    t[2] = ms;
    drop(db);

    let (loaded, ms) = time(|| -> Result<_, String> {
        let mut store = Store::open(&db_path).map_err(|e| err(&e))?;
        let (db, _) = store.load().map_err(|e| err(&e))?;
        Ok((store, db))
    });
    let (mut store, mut db) = loaded?;
    t[3] = ms;

    let (saved, ms) = time(|| {
        db.tree.cull(db.settings.cull_seconds);
        store.save(&mut db)
    });
    saved.map_err(|e| err(&e))?;
    t[4] = ms;

    let (backup, ms) = time(|| pt_store::backup::write_daily_backup(&store, work, Date::MIN));
    remove(&backup.map_err(|e| err(&e))?);
    t[5] = ms;

    simulate_autosave_interval(&mut db);
    let (saved, ms) = time(|| store.save(&mut db));
    saved.map_err(|e| err(&e))?;
    t[6] = ms;

    let (written, ms) = time(|| pt_legacy::write_file(&export_legacy(&db).0, &pt_path));
    written.map_err(|e| err(&e))?;
    t[7] = ms;

    let shape = db.tree.shape();
    drop(store);
    let sqlite_bytes = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
    remove(&db_path);
    remove(&pt_path);
    Ok((t, sqlite_bytes, shape))
}

/// What the tracker does between autosaves: a sample every few seconds, spread over a
/// handful of windows, one of them new, on the day after the newest data.
fn simulate_autosave_interval(db: &mut pt_core::Database) {
    let tree = &mut db.tree;
    let newest = tree
        .ids()
        .filter_map(|id| tree.node(id).days().last().map(|d| d.date))
        .max()
        .unwrap_or(Date::MIN);
    let today = newest.add_days(1).unwrap_or(newest);
    let mut targets: Vec<_> = tree
        .descendants(tree.root())
        .filter(|&id| tree.node(id).is_leaf() && !tree.node(id).days().is_empty())
        .take(6)
        .collect();
    targets.push(tree.insert_path(&["pt-db-bench", "A window opened just now"]));
    for k in 0..SAMPLES_PER_AUTOSAVE {
        let target = targets[k as usize % targets.len()];
        tree.add_day(
            target,
            Day {
                first_minute: 600 + (k / 12) as u16,
                active_seconds: 5,
                keys: 4,
                left_clicks: 1,
                ..Day::new(today)
            },
        );
    }
}

fn remove(path: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut p = path.as_os_str().to_owned();
        p.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(p));
    }
}

fn markdown(results: &[FileResult], o: &Options) -> String {
    let today = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| Date::from_days_since_epoch((d.as_secs() / 86_400) as i32))
        .map(|d| d.to_string())
        .unwrap_or_default();
    let mut s = String::new();
    let _ = writeln!(s, "# Data layer benchmark ({today})\n");
    let _ = writeln!(
        s,
        "`pt-db bench` (pt-store {}) on {} {}, {} logical cores{}. {} measured run(s) per \
         database after {} warm-up run(s). Cells show the median, with the min and max in \
         brackets.\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::thread::available_parallelism().map_or(0, |n| n.get()),
        if cfg!(debug_assertions) {
            " (**debug build: these numbers mean nothing**)"
        } else {
            ""
        },
        o.runs,
        o.warmup,
    );
    let _ = write!(s, "| Step |");
    for r in results {
        let _ = write!(s, " {} |", r.name);
    }
    let _ = write!(s, "\n|---|");
    for _ in results {
        let _ = write!(s, "---:|");
    }
    s.push('\n');
    for (i, label) in STEPS.iter().enumerate() {
        let _ = write!(s, "| {label} |");
        for r in results {
            let mut v: Vec<f64> = r.steps.iter().map(|run| run[i]).collect();
            v.sort_by(f64::total_cmp);
            let median = if v.len() % 2 == 1 {
                v[v.len() / 2]
            } else {
                (v[v.len() / 2 - 1] + v[v.len() / 2]) / 2.0
            };
            let _ = write!(
                s,
                " {} ({} – {}) |",
                num(median),
                num(v[0]),
                num(v[v.len() - 1])
            );
        }
        s.push('\n');
    }
    let mut row = |label: &str, f: &dyn Fn(&FileResult) -> String| {
        let _ = write!(s, "| {label} |");
        for r in results {
            let _ = write!(s, " {} |", f(r));
        }
        s.push('\n');
    };
    row(".PT file (KiB)", &|r| r.pt_kib.to_string());
    row("SQLite file (KiB)", &|r| r.sqlite_kib.to_string());
    row("Nodes", &|r| r.shape.nodes.to_string());
    row("Day records", &|r| r.shape.days.to_string());
    s
}

/// Three significant digits, like the app benchmark's reports.
fn num(v: f64) -> String {
    if v >= 100.0 {
        format!("{v:.0}")
    } else if v >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}
