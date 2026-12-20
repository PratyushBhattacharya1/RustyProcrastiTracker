use std::process::ExitCode;

use pt_gen::{Preset, generate};
use pt_legacy::compare::{CompareOptions, compare};
use pt_legacy::{DayStamp, TreeStats, read_file, write_file};

const USAGE: &str = "\
pt-gen: synthetic ProcrastiTracker databases

USAGE:
  pt-gen generate --out FILE [--preset tiny|1y|3y|10x] [--seed N] [--end YYYY-MM-DD|yesterday]
                  [--days N] [--machines N] [--novelty F]
  pt-gen stats FILE...
  pt-gen compare EXPECTED ACTUAL [--ignore-days-from YYYY-MM-DD|today]

generate  simulates use and writes a .PT file (default: --preset 3y --seed 1 --end yesterday).
          The same seed and preset give the same tree and totals whatever the end date is.
stats     prints the size and shape of .PT files.
compare   reports semantic differences (order of children and days ignored).
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("generate") => cmd_generate(&args[1..]),
        Some("stats") => cmd_stats(&args[1..]),
        Some("compare") => cmd_compare(&args[1..]),
        Some("-h" | "--help") | None => {
            print!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!("unknown command {other:?}\n\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("pt-gen: {e}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_generate(args: &[String]) -> Result<(), String> {
    let mut preset = Preset::ThreeYears;
    let mut seed = 1;
    let mut end = local_today()
        .add_days(-1)
        .ok_or("today's date is out of range")?;
    let (mut days, mut machines, mut novelty, mut out) = (None, None, None, None);
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--preset" => {
                let v = value()?;
                preset = Preset::parse(v).ok_or_else(|| format!("unknown preset {v:?}"))?;
            }
            "--seed" => seed = parse(value()?, "seed")?,
            "--end" => end = parse_day(value()?)?,
            "--days" => days = Some(parse(value()?, "day count")?),
            "--machines" => machines = Some(parse(value()?, "machine count")?),
            "--novelty" => novelty = Some(parse(value()?, "novelty")?),
            "--out" | "-o" => out = Some(value()?.clone()),
            _ => return Err(format!("unknown option {flag:?}")),
        }
    }
    let out = out.ok_or("generate needs --out FILE")?;
    let mut config = preset.config(seed, end);
    config.days = days.unwrap_or(config.days);
    config.machines = machines.unwrap_or(config.machines);
    config.novelty = novelty.unwrap_or(config.novelty);
    if config.days == 0 || end.add_days(-(i64::from(config.days) - 1)).is_none() {
        return Err(format!(
            "{} days ending {end} would start before 2000",
            config.days
        ));
    }

    let started = std::time::Instant::now();
    let db = generate(&config);
    write_file(&db, &out).map_err(|e| format!("writing {out}: {e}"))?;
    let bytes = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    println!(
        "wrote {out}: preset {}, seed {seed}, {} days ending {end}, {} machine(s), novelty {} ({:.2?})",
        preset.name(),
        config.days,
        config.machines,
        config.novelty,
        started.elapsed()
    );
    print_stats(&TreeStats::of(&db.root), bytes);
    Ok(())
}

fn cmd_stats(files: &[String]) -> Result<(), String> {
    if files.is_empty() {
        return Err("stats needs at least one file".into());
    }
    for file in files {
        let db = read_file(file).map_err(|e| format!("{file}: {e}"))?;
        let bytes = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
        println!("{file}: version {}", db.version);
        print_stats(&TreeStats::of(&db.root), bytes);
    }
    Ok(())
}

fn cmd_compare(args: &[String]) -> Result<(), String> {
    let mut files = Vec::new();
    let mut options = CompareOptions::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--ignore-days-from" => {
                let v = it.next().ok_or("--ignore-days-from needs a value")?;
                options.ignore_days_from = Some(parse_day(v)?);
            }
            _ => files.push(arg),
        }
    }
    let [expected, actual] = files[..] else {
        return Err("compare needs exactly two files".into());
    };
    let read = |f: &String| read_file(f).map_err(|e| format!("{f}: {e}"));
    let c = compare(&read(expected)?, &read(actual)?, options);
    print!("{}", c.summary(20));
    if c.is_identical() {
        Ok(())
    } else {
        Err("the databases differ".into())
    }
}

fn print_stats(s: &TreeStats, file_bytes: u64) {
    println!(
        "  {} nodes ({} leaves, {} one-child, {} multi-child), {} day records, \
         depth {}, {} unique names, {:.1} hours, {} KiB on disk",
        s.nodes,
        s.leaves,
        s.one_child,
        s.multi_child,
        s.days,
        s.max_depth,
        s.unique_names,
        s.total_active_seconds as f64 / 3600.0,
        file_bytes / 1024
    );
}

fn parse<T: std::str::FromStr>(v: &str, what: &str) -> Result<T, String> {
    v.parse().map_err(|_| format!("bad {what} {v:?}"))
}

fn parse_day(v: &str) -> Result<DayStamp, String> {
    match v {
        "today" => return Ok(local_today()),
        "yesterday" => {
            return local_today()
                .add_days(-1)
                .ok_or_else(|| "date out of range".into());
        }
        _ => {}
    }
    parse_ymd(v).ok_or_else(|| {
        format!("bad date {v:?} (want YYYY-MM-DD between 2000 and 2127, today or yesterday)")
    })
}

fn parse_ymd(v: &str) -> Option<DayStamp> {
    let parts: Vec<&str> = v.split('-').collect();
    if let [y, m, d] = parts[..]
        && let (Ok(y), Ok(m), Ok(d)) = (y.parse(), m.parse(), d.parse())
    {
        return DayStamp::from_ymd(y, m, d);
    }
    None
}

/// Today's local date, which the C++ app files samples under (not the UTC date).
#[cfg(windows)]
fn local_today() -> DayStamp {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: an all-zero SYSTEMTIME is valid and GetLocalTime fills it in.
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: `st` is a valid out pointer.
    unsafe { GetLocalTime(&mut st) };
    DayStamp::from_ymd(
        i32::from(st.wYear),
        u32::from(st.wMonth),
        u32::from(st.wDay),
    )
    .expect("the clock is between 2000 and 2127")
}

/// Today's local date from `date`, or the UTC date if that fails.
#[cfg(not(windows))]
fn local_today() -> DayStamp {
    std::process::Command::new("date")
        .arg("+%Y-%m-%d")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| parse_ymd(s.trim()))
        .unwrap_or_else(|| {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            DayStamp::from_unix_days((secs / 86_400) as i64)
                .expect("the clock is between 2000 and 2127")
        })
}
