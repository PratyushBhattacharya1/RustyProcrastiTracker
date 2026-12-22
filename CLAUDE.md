# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this repository is

A fork of ProcrastiTracker (a C++/Win32 tray app that samples the foreground window every few
seconds and builds a tree of time spent) that is being rewritten in Rust:

- **Milestone 1:** a Windows port (x64, Windows 10+) at feature parity with upstream commit
  `6400c8f`, storing data in SQLite and importing existing `.PT` files.
- **Milestone 2:** upstream's open issues and its TODO list, `docs/TODO.txt`.
- **Milestone 3:** Linux and macOS (with a UI of their own), more browsers, data interop.

The C++ app at upstream commit `6400c8f` is the behaviour reference. Its sources are not in
this branch: read them with `git show 6400c8f:<path>`, or on `master`. A C++ path in a comment
or document, such as `src/statview.h`, means that file at `6400c8f`. The benchmark build
(`bench\build-cpp-baseline.ps1`) exports them from that commit and patches them on the fly.

Git flow: each milestone has a long-lived `milestone-N` branch, work lands through PRs from
topic branches (`mN/<topic>`) into it, and `master` stays the C++ reference. Codex works here
too: `AGENTS.md` is its context file. It adds to this one without repeating it, and its
"Working next to Claude Code" rules apply to you as well.

## Commands

CI (`.github/workflows/rust.yml`) runs these on Windows, and they must pass:

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

On Linux and macOS it runs `cargo test -p pt-core -p pt-store -p pt-legacy -p pt-gen`.

To run a single test, name the package, the test target and a name filter:

```powershell
cargo test -p pt-store --test store import_culls_exactly_like_the_cpp_load
cargo test -p pt-core --lib
```

Tools, after `cargo build --release`:

- `pt-gen generate --preset tiny|1y|3y|10x --end yesterday --out F.PT` writes a deterministic
  synthetic database. `pt-gen stats` and `pt-gen compare EXPECTED ACTUAL` inspect `.PT` files.
- `pt-db import|export|stats|check|bench` converts and checks databases, and benchmarks the
  storage layer in-process.
- `bench\run-benchmarks.ps1 [-Exe app.exe -Label name]` runs `pt-bench`, the black-box benchmark
  of a whole app build. With no `-Exe` it builds and measures the C++ baseline
  (`bench\build-cpp-baseline.ps1`, needs MSBuild). `bench/data/` is generated and gitignored.

`installer\build-installer.ps1` builds the Windows installer into `target\installer\` (it
needs NSIS 3; CI's `installer` job builds it and uploads it). Never run the installer on a
machine with a real install: it replaces the C++ app in place.

`docs/m1-parity.md` maps every C++ feature to the Rust code and lists the deliberate
differences; keep it current when behaviour changes.

See `bench/README.md` for what each benchmark measures. Leave the machine idle while one runs:
input and focus changes skew the numbers.

## Architecture

| Crate | Role |
|---|---|
| `pt-core` | The data model: `Database { settings, tree }`, `Tree`, `Day`, `Date`, `Settings`, sample splitting, and what the statistics window shows and edits (`stats`). No platform or storage code. |
| `pt-store` | The SQLite file, `.PT` import and export, reading other databases to merge and writing exports (`files`), and the `pt-db` tool. |
| `pt-legacy` | The `.PT` format (reads versions 1 to 14, writes 14) and a model of the C++ app's load-time culling. |
| `pt-gen` | Synthetic databases for tests and benchmarks. |
| `pt-bench` | Windows-only harness that drives an app build through Win32 messages. |
| `pt-win` | The Windows app, `procrastitracker.exe`. Win32 code only: the tracking rules it applies are in `pt_core::track`, and the statistics window's totals, rows, graph and edits in `pt_core::stats`. |

How data flows, which takes several files to see:

- **A sample** is a string such as `"chrome - github.com - Pull requests"`.
  `pt_core::split::split_sample` cuts it into a path using the C++ separators. The leaf at the
  end of the path gets the time and input counts, in its `Day` record for that date. The date
  counts from the day-start hour setting.
- **The tree** is an arena. A `NodeId` is an index that is only valid in memory. A node's `key`
  is its persistent database id, never reused, and above `MAX_KEY` (`i32::MAX`) only in damaged
  files. Children are kept sorted and unique by name (case-sensitive, like C++), and days are
  sorted with one record per date.
- **Change tracking:** every `Tree` mutation records what it touched in `Changes`. `Store::save`
  writes only those rows, in one transaction, and clears `Changes` after the commit. A new
  mutation that doesn't record its changes is silently lost on the next save.
- **Intervals** (`pt_core::intervals`) say when time was spent. The tree holds only the unsaved
  ones, in `Changes`, with the edits the saved ones still need. An edit that moves or drops a
  day record must do the same to its intervals. `Store::intervals` reads a range of days.
- **Loading:** `pt_store::open_or_import(dir)` opens `db.sqlite`. The first time, it creates it
  from `db.PT` in the same folder (never modifying `db.PT`), or starts empty. `TreeBuilder` puts
  the tree back together from rows and repairs damage (orphans, stray days, bad keys). It
  reports the repairs in `LoadReport`, and they are saved. Then `Tree::cull` applies the same
  culling of short leaf days that the C++ app applies on every load.
- **Load performance:** `Store::load` takes the write lock, so every connection sees one state.
  Above a key span of 16,384 it reads day rows on up to 4 extra read-only connections. The SQLite
  file uses WAL. Foreign keys are declared in the schema but switched off.
- **The app's threads** (`pt-win`): the main thread owns the hidden window, the dialogs and the
  `Database`, kept in a thread-local `App` that window procedures borrow through `app::with`. The
  hook thread runs the low-level keyboard and mouse hooks and posts `WM_AWAY` when input resumes
  after a pause. The sampler thread looks at the foreground window (process, title, and the
  address bar through UI Automation, which can block for a while) and posts `WM_SAMPLED`. A
  controller thread polls XInput while that setting is on. The statistics window keeps its
  state in a second thread-local, `stats::STATS`. Nothing that runs a message loop (dialog,
  menu, message box) may run while `App` or `STATS` is borrowed; a message that arrives
  while one is borrowed finds it busy and is skipped or posted again.
- **Differences from C++** are deliberate and documented on the method that differs, for example
  `Tree::merge_into` keeps tags.

## Rules for this codebase

- **Never touch real data.** An installed C++ ProcrastiTracker keeps its real database in
  `%APPDATA%\procrastitrackerdbs`: don't read, copy or write it. Use `pt-gen` data. Start any
  app build (C++ or Rust) with `PT_DATA_DIR` pointing at a scratch folder and a unique
  `PT_WINDOW_CLASS`. The window class doubles as the single-instance check, so this keeps a test
  copy from clashing with the installed app.
- **No personal data in output.** Tools and benchmark reports print counts, never node names,
  because those are window titles. Committed reports must not contain usernames or absolute
  paths.
- **Keep the data crates portable.** `pt-core`, `pt-store`, `pt-legacy` and `pt-gen` must build
  and test on Linux and macOS. Win32 code goes in its own crates or behind `cfg(windows)`.
- **Keep the benchmark contract** (`bench/README.md`) working in the Rust app:
  - `PT_DATA_DIR` and `PT_WINDOW_CLASS` are honoured.
  - The database loads before the message loop starts.
  - On the main window, `WM_COMMAND 0x5354` opens the statistics window, `0x4558` exits, and
    `WM_QUERYENDSESSION` saves.
  - The statistics window closes on `IDCANCEL`.
- **Comment every `unsafe` block.** `clippy::undocumented_unsafe_blocks` is on, and CI denies
  warnings, so each one needs a `// SAFETY:` comment. `unsafe_op_in_unsafe_fn` is denied.
- **Toolchain:** edition 2024, minimum Rust 1.88. The repository stores LF line endings, and
  `.gitattributes` forces LF on `*.patch` so that `git apply` works.

## C++ reference map

These files are at upstream commit `6400c8f`, not in this branch: read one with
`git show 6400c8f:src/<file>`, for example `git show 6400c8f:src/statview.h`.

- `src/procrastitracker.cpp`: `WinMain`, the hidden main window and its `WndProc` (tray menu,
  commands, saving), and the sampling timer.
- `src/timercallback.h`: `timerfunc`, one sample (foreground window, process, title, URL, idle
  and away handling).
- `src/IdleTracker.cpp`: input hooks for idle detection and input counts.
- `src/ddeutil.h`: browser URL capture over DDE.
- `src/xinputactivity.h`: game controller activity.
- `src/node.h`, `src/day.h`, `src/nodedb.h`: the tree, day records, `.PT` load and save,
  culling and merging. The file format is described in `docs/file_format.txt`.
- `src/statview.h`: the statistics window, the largest part of the app.
- `src/prefview.h`, `src/away.h`, `src/inputdlg.cpp`: the preferences, away and input dialogs.
