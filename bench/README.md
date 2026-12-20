# Benchmarks

Every milestone gets measured the same way, against the same baseline: upstream's C++
ProcrastiTracker at commit `6400c8f`, the feature-parity target for milestone 1.

```powershell
.\bench\run-benchmarks.ps1                                        # C++ baseline
.\bench\run-benchmarks.ps1 -Exe path\to\app.exe -Label rust-m1    # any other build
```

The Rust app keeps its database in `db.sqlite`, imports `db.PT` only the first time,
and has no statistics window yet, so it runs with these options:

```powershell
cargo build --release -p pt-win
.\bench\run-benchmarks.ps1 -Exe target\release\procrastitracker.exe -Label rust-tracker `
    -ExtraArgs --data-file, db.sqlite, --reuse-data, --no-stats-window
```

`--reuse-data` keeps one data folder per database across runs, so the warm-up run does
the import and the measured runs start the way the app starts every day after that.

Reports land in [`results/`](results/) as `<date>-<label>.json` (every run's numbers)
and `.md` (a summary table).

## What is measured

`pt-bench` treats the app as a black box. Each run launches it on a fresh copy of a
database and measures:

| Step | How |
|---|---|
| Startup | From launch until `WaitForInputIdle` returns and the main window answers a `WM_NULL`. The app loads its database before its message loop starts, so this includes loading. Also reported: launch until the main window exists, which the C++ app creates before loading, so the difference between the two is roughly its load time. |
| Memory when ready | Working set and private bytes (`GetProcessMemoryInfo`). |
| Idle | CPU time used over a quiet stretch (default 30 s, sampling still running), and memory afterwards. |
| Statistics window | Posts the tray menu's *View Statistics* command. "Responsive" is when the window is visible and answers `WM_NULL`; "painted" is when it and all its child windows have no pending paint (`GetUpdateRect`). Then it is closed with `IDCANCEL`. |
| Save | Sends `WM_QUERYENDSESSION`, the message Windows sends at logoff, which makes the app save. |
| Exit | Posts the tray menu's *Exit* command and waits for the process to end (it saves once more). |

With `--verify-pt` (on for the C++ baseline), the harness checks that the app rewrote
its database file, reads it back, and compares it with the input as the C++ app saves
it right after loading: culled by `pt-legacy`'s model of its load-time culling, with all
15 tags and the minimum-time filter in whole minutes. Day records from the day each run
starts on (counting the database's day-start hour), which the app adds itself while it
runs, are ignored. This checks the generator, `pt-legacy`'s reader and writer, and its
culling model against the real C++ code; `pt-gen` databases are already culled, so only
a database with short leaf days, such as a copy of a real one, exercises the culling
model. The report gives only the number of differences; their paths (window titles)
go to the console.

## The contract an app must follow

The Rust port has to support the same hooks for its numbers to be comparable:

- `PT_DATA_DIR`: the folder that holds the database. The harness puts a `db.PT` there.
- `PT_WINDOW_CLASS`: the class name of the app's main (hidden) window, which doubles as
  its single-instance check. This lets the benchmark copy run next to an installed one.
- Load the database before the message loop starts.
- On the main window: `WM_COMMAND` `0x5354` (`'ST'`) opens the statistics window,
  `0x4558` (`'EX'`) exits, and `WM_QUERYENDSESSION` saves.
- The statistics window closes on `WM_COMMAND` `IDCANCEL`.

The C++ baseline doesn't read those two environment variables, so
[`build-cpp-baseline.ps1`](build-cpp-baseline.ps1) applies
[`cpp-baseline.patch`](cpp-baseline.patch) before building. The patch touches nothing
except the window class name and the database folder.

## Databases

`pt-gen` generates them (`crates/pt-gen`). It simulates someone using browsers,
editors, terminals, office apps, chat, music, video and games day by day, builds the
tree the C++ app would build from those samples, and culls it as the C++ app does on
load. Same seed and preset, same tree and totals; only the dates follow the calendar
(the data ends yesterday).

| Preset | Simulates | Nodes | Day records | File |
|---|---|---:|---:|---:|
| `tiny` | 30 days | ~400 | ~1k | 19 KiB |
| `1y` | 1 year | ~3.8k | ~18k | 0.3 MiB |
| `3y` | 3 years | ~12.3k | ~60k | 1 MiB |
| `10x` | 10 years, 3 machines merged | ~115k | ~628k | 10 MiB |

`3y` is calibrated against the "3 year stats" upstream wrote down in `src/TODO.txt`:
12k nodes (5k leaves, 6.5k with one child, 500 with several), 60k day records.

```powershell
target\release\pt-gen.exe generate --preset 3y --out my.PT
target\release\pt-gen.exe stats my.PT
target\release\pt-gen.exe compare expected.PT actual.PT --ignore-days-from today
```

`pt-gen stats` works on any `.PT` file, including a real one, and prints only counts.

## The data layer

`pt-db bench` (in `crates/pt-store`) times the Rust storage on its own, in-process,
step by step, next to the same work as the C++ app does it:

```powershell
cargo build --release -p pt-store
target\release\pt-db.exe bench bench\data\1y.PT bench\data\3y.PT bench\data\10x.PT --runs 5 --out bench\results\<date>-rust-data.md
```

| Step | What it does |
|---|---|
| Read .PT and cull | What the C++ app does on startup: `pt-legacy` reads the file and applies the load-time culling. The Rust app does this only once, to import. |
| Import: convert, write | Turns that into the Rust tree, then writes a new SQLite file. |
| Startup: open and load | What the Rust app does on every startup instead of reading `db.PT`. Big files read their day records on up to four threads. |
| Startup: cull and save | The load-time culling, and saving what it changed. |
| Daily backup | Copies the database to that day's backup file (`VACUUM INTO`), as the app does before its first save of each day. |
| Autosave | 120 samples (10 minutes at the default settings) over a handful of windows, one of them new, then a save. The C++ app rewrites its whole file every time; the Rust app writes only the changed rows. |
| Export to .PT | Writing a file the C++ app can load. |

It works on copies in `%TEMP%\pt-db-bench` and prints only counts, never names.
`pt-db` also converts (`import`, `export`), checks (`check`) and counts (`stats`)
databases.

## Caveats

- The C++ baseline is a 32-bit build, as upstream ships it. The Rust port is 64-bit,
  so its pointers, and therefore its in-memory tree, are bigger before any other
  difference.
- Windows counts process CPU time in scheduler ticks (about 15.6 ms), so the idle CPU
  numbers have that granularity.
- Using the computer during a run adds input-hook and sampling work to the idle
  numbers, and can steal focus from the statistics window. Leave it alone while it
  runs.
- The first launch after a build is slower (cold file cache), which is what the
  warm-up run is for.
- On a laptop, run plugged in with the power mode on best performance: clock speed
  changes move CPU-bound numbers (loading, the statistics window) by 30% or more.
- Process launch alone varies by tens of milliseconds from run to run, so compare
  medians, and treat startup differences under ~50 ms on small databases as noise.
- Per-run data folders go to `%TEMP%\pt-bench`. Don't point `--work-dir` into a synced
  folder (OneDrive, Dropbox): syncing every fresh database copy adds noise.
