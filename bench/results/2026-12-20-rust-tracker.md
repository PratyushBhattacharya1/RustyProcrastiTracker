# Benchmark: rust-tracker (2026-12-20)

`procrastitracker.exe` (2342 KiB) on Intel(R) Core(TM) 7 150U, 12 logical cores, 15.7 GiB RAM, Windows 26H2 (build 26300.10253).

7 measured run(s) per database after 1 warm-up run(s), 30 s idle window, reusing the data folder between runs. Cells show the median, with the min and max in brackets.

| Metric | 1y.PT | 3y.PT | 10x.PT |
|---|---:|---:|---:|
| Startup: launch to ready (ms) | 94.3 (53.8 – 119) | 139 (93.0 – 254) | 304 (257 – 615) |
| Startup: launch to main window (ms) | 50.5 (25.4 – 68.9) | 50.6 (34.7 – 66.1) | 36.7 (31.3 – 72.8) |
| CPU used by startup (ms) | 109 (31.2 – 141) | 125 (93.8 – 156) | 625 (547 – 656) |
| Working set when ready (KiB) | 17576 (17432 – 17716) | 22440 (22232 – 22584) | 70516 (69328 – 78312) |
| Private memory when ready (KiB) | 5104 (5028 – 5244) | 10552 (10532 – 10792) | 60748 (59536 – 68368) |
| CPU while idle (% of one core) | 0.00 (0.00 – 0.05) | 0.00 (0.00 – 0.00) | 0.00 (0.00 – 0.10) |
| Working set after idling (KiB) | 17592 (17456 – 17728) | 22420 (22256 – 22576) | 70492 (69296 – 78276) |
| Save (WM_QUERYENDSESSION) (ms) | 0.49 (0.20 – 4.55) | 0.22 (0.07 – 1.33) | 0.13 (0.07 – 0.25) |
| Database file after save (KiB) | 780 (780 – 780) | 2556 (2556 – 2556) | 26308 (26308 – 26308) |
| Peak working set (KiB) | 17648 (17520 – 17764) | 22444 (22320 – 22588) | 74388 (73916 – 78316) |
| Peak private memory (KiB) | 5128 (5096 – 5268) | 10564 (10548 – 10804) | 65924 (65396 – 68380) |
| Exit (saves again) (ms) | 17.2 (11.3 – 45.3) | 21.0 (10.7 – 51.6) | 35.7 (28.0 – 51.8) |

| Database | Nodes | Leaves | Day records | Depth | Tracked hours | File (KiB) |
|---|---:|---:|---:|---:|---:|---:|
| 1y.PT | 3784 | 1401 | 17809 | 9 | 1721.9 | 284 |
| 3y.PT | 12278 | 4588 | 60456 | 9 | 5404.4 | 965 |
| 10x.PT | 114595 | 43448 | 627934 | 9 | 53785.9 | 9919 |

## Compared with the C++ baseline

Medians from this report and [`2026-12-20-cpp-6400c8f.md`](2026-12-20-cpp-6400c8f.md),
same machine and databases. The Rust app has no statistics window yet (PR 4), and its
runs reuse their data folder, so the warm-up run did the one-time import of `db.PT` and
the measured runs start from `db.sqlite`, as every start after the first does.

| Metric | 1y C++ | 1y Rust | 3y C++ | 3y Rust | 10x C++ | 10x Rust |
|---|---:|---:|---:|---:|---:|---:|
| Startup: launch to ready (ms) | 73.4 | 94.3 | 87.5 | 139 | 252 | 304 |
| CPU used by startup (ms) | 46.9 | 109 | 62.5 | 125 | 219 | 625 |
| Working set when ready (KiB) | 12728 | 17576 | 14824 | 22440 | 42812 | 70516 |
| CPU while idle (% of one core) | 0.05 | 0.00 | 0.10 | 0.00 | 0.00 | 0.00 |
| Save (ms) | 13.9 | 0.49 | 31.2 | 0.22 | 294 | 0.13 |
| Exit, saving again (ms) | 62.8 | 17.2 | 69.2 | 21.0 | 307 | 35.7 |

- **Saving** is where the Rust app is far ahead. It writes only the rows that changed;
  the C++ app rewrites its whole file at every autosave (every 10 minutes by default
  while there is something to save), 294 ms each time at 10x. The Rust row above times
  a save of whatever the app tracked in its 30 s run, which is little, or nothing if the
  workstation is locked (the lock screen isn't tracked). For a full autosave interval,
  `pt-db bench` (in-process, 120 samples then a save) measures 1.3 to 2.2 ms
  ([`2026-12-20-rust-data.md`](2026-12-20-rust-data.md)).
- **The daily backup** is the one save that costs more: the first save of each day
  copies the database first. `pt-db bench` measures that copy at 16.8 / 39.7 / 193 ms
  for 1y / 3y / 10x ([`2026-12-20-rust-data-backup.md`](2026-12-20-rust-data-backup.md),
  a later run in which every step was 30 to 50% slower than in the earlier data-layer
  report, so the machine was probably clocked lower). The black-box runs reuse their
  data folder, so none of them made it. Once a day, it costs less than one autosave of
  the C++ app.
- **Startup** is slower. On the small databases the difference is within the noise of
  process launch: four extra launches on a tiny database used 31 to 125 ms of CPU,
  almost all of it kernel time on the main thread. At 10x it is real. The data layer
  loads day records on up to four extra threads, which keeps the wall time close to
  the C++ app's (+52 ms) but costs about three times the CPU. Startup happens once per
  session, against an autosave every 10 minutes, so over a day the Rust app uses far
  less CPU. Loading is still worth another look in the milestone's last PR.
- **Memory** is higher: the Rust app is 64-bit (the C++ baseline is a 32-bit build),
  and SQLite keeps a page cache. The SQLite file is also bigger than `db.PT` (26 MiB
  against 9.7 MiB at 10x), since it has indexes and doesn't pack its records.
- The UI Automation client that reads Chrome's and Edge's address bars is created the
  first time one of them is in front, not at startup: creating it at startup doubled
  the startup CPU on `1y` in a trial run.
