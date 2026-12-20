//! Black-box benchmarks for ProcrastiTracker builds: the C++ baseline now, the Rust port
//! later, measured the same way. See `bench/README.md`.

mod report;
#[cfg(windows)]
mod run;
#[cfg(windows)]
mod win;

use std::process::ExitCode;

const USAGE: &str = "\
pt-bench: black-box benchmarks for ProcrastiTracker builds

USAGE:
  pt-bench --exe PATH --label NAME --db FILE.PT [--db FILE.PT ...] [options]

OPTIONS:
  --runs N              measured runs per database (default 7)
  --warmup N            unmeasured runs first (default 1)
  --idle-secs N         idle stretch per run (default 30)
  --window-class NAME   PT_WINDOW_CLASS given to the app (default PROCRASTITRACKER_BENCH)
  --data-file NAME      database file inside the data folder (default db.PT)
  --work-dir DIR        where per-run data folders go (default %TEMP%\\pt-bench; keep it
                        out of synced folders such as OneDrive, which add noise)
  --out-dir DIR         where reports go (default bench/results)
  --no-stats-window     skip opening the statistics window
  --verify-pt           check the .PT file the app saved against the input
  --reuse-data          keep one data folder per database across runs (warm starts)
  --keep                keep the per-run data folders

The app gets PT_DATA_DIR (a folder holding a copy of the database as db.PT) and
PT_WINDOW_CLASS, so it can run next to an installed ProcrastiTracker.
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    #[cfg(windows)]
    let result = bench::main(&args);
    #[cfg(not(windows))]
    let result: Result<(), String> =
        Err("pt-bench drives Win32 apps and only runs on Windows".into());
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("pt-bench: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
mod bench {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use pt_legacy::compare::{CompareOptions, compare};
    use pt_legacy::{TreeStats, read_file};

    use crate::report::{DatasetResult, Report, Settings, Shape, summarize};
    use crate::run::{RunConfig, run_once};
    use crate::win;

    struct Args {
        exe: PathBuf,
        label: String,
        dbs: Vec<PathBuf>,
        runs: usize,
        warmup: usize,
        idle_secs: u64,
        window_class: String,
        data_file: String,
        work_dir: PathBuf,
        out_dir: PathBuf,
        stats_window: bool,
        verify_pt: bool,
        reuse_data: bool,
        keep: bool,
    }

    fn parse(args: &[String]) -> Result<Args, String> {
        let mut a = Args {
            exe: PathBuf::new(),
            label: String::new(),
            dbs: Vec::new(),
            runs: 7,
            warmup: 1,
            idle_secs: 30,
            window_class: "PROCRASTITRACKER_BENCH".into(),
            data_file: "db.PT".into(),
            work_dir: std::env::temp_dir().join("pt-bench"),
            out_dir: "bench/results".into(),
            stats_window: true,
            verify_pt: false,
            reuse_data: false,
            keep: false,
        };
        let mut it = args.iter();
        while let Some(flag) = it.next() {
            let mut value = || {
                it.next()
                    .cloned()
                    .ok_or_else(|| format!("{flag} needs a value"))
            };
            let number = |v: String| {
                v.parse::<u64>()
                    .map_err(|_| format!("{flag}: bad number {v:?}"))
            };
            match flag.as_str() {
                "--exe" => a.exe = value()?.into(),
                "--label" => a.label = value()?,
                "--db" => a.dbs.push(value()?.into()),
                "--runs" => a.runs = number(value()?)? as usize,
                "--warmup" => a.warmup = number(value()?)? as usize,
                "--idle-secs" => a.idle_secs = number(value()?)?,
                "--window-class" => a.window_class = value()?,
                "--data-file" => a.data_file = value()?,
                "--work-dir" => a.work_dir = value()?.into(),
                "--out-dir" => a.out_dir = value()?.into(),
                "--no-stats-window" => a.stats_window = false,
                "--verify-pt" => a.verify_pt = true,
                "--reuse-data" => a.reuse_data = true,
                "--keep" => a.keep = true,
                _ => return Err(format!("unknown option {flag:?} (see --help)")),
            }
        }
        if a.exe.as_os_str().is_empty() || a.label.is_empty() || a.dbs.is_empty() {
            return Err("--exe, --label and at least one --db are required (see --help)".into());
        }
        if a.runs == 0 {
            return Err("--runs must be at least 1".into());
        }
        if !a
            .label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        {
            return Err("--label may only hold letters, digits, '-', '_' and '.'".into());
        }
        a.exe = fs::canonicalize(&a.exe).map_err(|e| format!("{}: {e}", a.exe.display()))?;
        Ok(a)
    }

    pub fn main(args: &[String]) -> Result<(), String> {
        let a = parse(args)?;
        let exe_name = file_name(&a.exe);
        let mut datasets = Vec::new();
        for db in &a.dbs {
            datasets.push(bench_dataset(&a, db)?);
        }
        let date = win::local_today().to_string();
        let report = Report {
            label: a.label.clone(),
            date: date.clone(),
            exe_kib: fs::metadata(&a.exe).map(|m| m.len() / 1024).unwrap_or(0),
            exe: exe_name,
            machine: win::machine(),
            settings: Settings {
                runs: a.runs,
                warmup: a.warmup,
                idle_secs: a.idle_secs,
                stats_window: a.stats_window,
                reuse_data: a.reuse_data,
            },
            datasets,
        };
        fs::create_dir_all(&a.out_dir).map_err(|e| format!("{}: {e}", a.out_dir.display()))?;
        let base = a.out_dir.join(format!("{date}-{}", a.label));
        let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        let markdown = report.to_markdown();
        write(&base.with_extension("json"), &json)?;
        write(&base.with_extension("md"), &markdown)?;
        println!("{markdown}");
        println!("Reports: {}.json and .md", base.display());
        Ok(())
    }

    fn bench_dataset(a: &Args, db: &Path) -> Result<DatasetResult, String> {
        let input = read_file(db).map_err(|e| format!("{}: {e}", db.display()))?;
        let name = file_name(db);
        let stem = db
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let base = std::path::absolute(a.work_dir.join(&a.label).join(&stem))
            .map_err(|e| e.to_string())?;
        if base.exists() {
            fs::remove_dir_all(&base).map_err(|e| format!("clearing {}: {e}", base.display()))?;
        }

        let total = a.warmup + a.runs;
        let mut runs = Vec::new();
        let mut verify_failures = Vec::new();
        for i in 0..total {
            let dir = if a.reuse_data {
                base.join("data")
            } else {
                base.join(format!("run{i}"))
            };
            if !a.reuse_data || i == 0 {
                fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                fs::copy(db, dir.join("db.PT"))
                    .map_err(|e| format!("copying {}: {e}", db.display()))?;
            }
            let kind = if i < a.warmup { "warm-up" } else { "run" };
            eprint!("{name}: {kind} {}/{total} ... ", i + 1);
            let cfg = RunConfig {
                exe: &a.exe,
                data_dir: dir.clone(),
                window_class: &a.window_class,
                data_file: &a.data_file,
                idle: Duration::from_secs(a.idle_secs),
                stats_window: a.stats_window,
            };
            let m = run_once(&cfg).map_err(|e| format!("{name}, {kind} {}: {e}", i + 1))?;
            eprintln!(
                "startup {:.0} ms, stats {} ms, save {:.0} ms, peak {} KiB",
                m.startup_ms,
                m.stats_open_ms.map_or("-".into(), |v| format!("{v:.0}")),
                m.save_ms,
                m.peak_working_set_kib
            );
            if a.verify_pt {
                let saved = read_file(dir.join("db.PT"))
                    .map_err(|e| format!("reading what the app saved: {e}"))?;
                let options = CompareOptions {
                    ignore_days_from: Some(win::local_today()),
                };
                let c = compare(&input, &saved, options);
                if !c.is_identical() {
                    verify_failures.push(format!("{kind} {}: {}", i + 1, c.summary(5)));
                }
            }
            if i >= a.warmup {
                runs.push(m);
            }
            if !a.keep && !a.reuse_data {
                let _ = fs::remove_dir_all(&dir);
            }
        }
        if !a.keep && a.reuse_data {
            let _ = fs::remove_dir_all(&base);
        }

        let verify = a.verify_pt.then(|| {
            if verify_failures.is_empty() {
                format!("identical to the input in all {total} runs (ignoring days the app tracked itself)")
            } else {
                format!("DIFFERENT in {} of {total} runs. First: {}", verify_failures.len(), verify_failures[0])
            }
        });
        Ok(DatasetResult {
            file: name,
            kib: fs::metadata(db).map(|m| m.len() / 1024).unwrap_or(0),
            shape: Shape::from(&TreeStats::of(&input.root)),
            summary: summarize(&runs),
            runs,
            verify,
        })
    }

    fn file_name(p: &Path) -> String {
        p.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn write(path: &Path, contents: &str) -> Result<(), String> {
        fs::write(path, contents).map_err(|e| format!("{}: {e}", path.display()))
    }
}
