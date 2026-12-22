# Milestone 1 parity checklist

Milestone 1 ports the C++ app at upstream commit `6400c8f` to Rust, for 64-bit Windows 10
and newer. This lists what the C++ app does and where the Rust app does it.

The C++ column names files of that commit, which are no longer in this branch: read one with
`git show 6400c8f:src/<file>` (`pt.nsi` is at the top level: `git show 6400c8f:pt.nsi`).

- ✅ means it behaves the same.
- ≈ means it is ported with a deliberate difference, numbered in
  [Deliberate differences](#deliberate-differences).
- ✗ means it is not ported, for the reason given.

## Tracking

| Feature | C++ | Rust | Status |
|---|---|---|---|
| Sample the foreground window every few seconds (the sample setting) | `procrastitracker.cpp`, `timercallback.h` | `pt-win`: `window`, `sampler` | ≈ 1 |
| Process name, looking through UWP host windows (`ApplicationFrameHost`, `WWAHost`) | `timercallback.h` | `sampler`, `pt_core::track` | ≈ 2 |
| Window title | `timercallback.h` | `sampler` | ✅ |
| Nothing recorded while the lock screen (`LockApp`) is in front | `timercallback.h` | `pt_core::track::is_ignored` | ✅ |
| Browser address: Firefox, Opera and IE over DDE, Chrome through an event hook | `ddeutil.h` | `address_bar` (Chrome and Edge through UI Automation) | ≈ 3 |
| The site cut from the address (no scheme, no `www.`, up to the first `/`) | `timercallback.h` | `pt_core::track` | ✅ |
| Sample text split into a path (`" - "`, `" \| "`, `" : "`, …) | `nodedb.h` `addtodatabase` | `pt_core::split` | ✅ |
| Day start hour | `nodedb.h` | `pt_core::track` | ✅ |
| Idle and semi-idle time | `timercallback.h`, `IdleTracker.cpp` | `pt_core::track`, `activity` | ✅ |
| A fullscreen window counts as input (setting) | `timercallback.h` | `sampler`, `pt_core::track::idle_seconds` | ✅ |
| Game controller activity (XInput, two settings) | `xinputactivity.h` | `controller` | ≈ 4 |
| Key, click and scroll wheel counts | `IdleTracker.cpp` | `activity` | ≈ 5 |
| Away time recorded as "Away : Other" (setting) or asked about (setting) | `away.h` | `dialogs`, `pt_core::track::away_action` | ✅ |
| Autosave, and saving at logoff and exit | `procrastitracker.cpp` | `app` | ≈ 6 |
| Backups | `nodedb.h` `save` | `pt_store::backup` | ≈ 7 |
| One copy at a time; starting a second one shows the first one's statistics | `WinMain` | `app::run` | ≈ 8 |
| Tray icon, put back when Explorer restarts | `procrastitracker.cpp` | `window` | ≈ 9 |

## Data

| Feature | C++ | Rust | Status |
|---|---|---|---|
| The database in `%APPDATA%\procrastitrackerdbs` | `WinMain` | `util::Config` | ≈ 10 |
| Reading `.PT` files, versions 1 to 14 | `nodedb.h` `load`, `node.h` | `pt-legacy`, `pt_store::import_legacy` | ✅ |
| Culling short leaf days on every load (setting) | `node.h` `load` | `pt_core::Tree::cull` | ≈ 11 |
| Saving | `nodedb.h` `save` | `pt_store::Store::save` | ≈ 10 |
| Export HTML (view) | `nodedb.h` `exporthtml`, `node.h` `print` | `pt_core::stats::export::html`, `exports` | ≈ 12 |
| Export database (view) | `nodedb.h` `save(true, …)` | `pt_core::stats::export::view_tree`, `pt_store::export_database` | ≈ 13 |
| Merge in database, several files at once | `nodedb.h` `mergedb`, `node.h` `merge` | `pt_store::read_database`, `pt_core::Tree::merge_tree`, `exports` | ≈ 14 |

## Statistics window

| Feature | C++ (`statview.h`) | Rust | Status |
|---|---|---|---|
| Tree of time per node, with a bar of its tag colours | `treeview`, custom draw | `pt_core::stats`, `pt-win` `stats` | ≈ 15, 16 |
| Expanded level slider, "Filter < Minutes", "Filter on sub-string" | `Stats` | `stats` | ✅ |
| Date range, and the eleven *Quick Set* ranges | `Stats` | `stats`, `pt_core::stats::quick_range` | ≈ 17 |
| Per-node info tip (% of parent, semi-idle, input counts, start time) | `formatstats` | `pt_core::stats::format_stats` | ≈ 18 |
| Tagging: filter on a tag, apply a tag, rename a tag | `Stats` | `stats`, `pt_core::stats::edit::apply_tag` | ✅ |
| Selecting several nodes (Ctrl and Shift click, Shift with arrows, Ctrl+A) | `TreeViewProc` | `stats` | ✅ |
| Edit menu: Manual Override | `changetime` | `pt_core::stats::edit::scale_time`, `dialogs::input` | ≈ 19 |
| Edit menu: Hide, Unhide, Merge Substring Siblings, Merge Nodes, Delete | `Stats`, `node.h` | `pt_core::stats::edit` | ✅ |
| Keyboard shortcuts (Ctrl+C, H, U, P, M and T) | `TreeViewProc` | `stats` | ✅ |
| Time View: bars per day, week, month or year; *Normalized*; a period's tree and tag times | `timegraph`, `buildgraphbars` | `pt_core::stats::graph`, `stats` | ≈ 20 |
| Window layout and resizing | `layout` | `stats` | ≈ 20 |

## Dialogs and distribution

| Feature | C++ | Rust | Status |
|---|---|---|---|
| Advanced Settings, all eleven settings, applied as they are typed | `prefview.h` | `dialogs` | ≈ 11 |
| About box | `procrastitracker.cpp` | `dialogs` | ✅ |
| Away dialog | `away.h` | `dialogs` | ✅ |
| Input box | `inputdlg.cpp` | `dialogs::input` | ✅ |
| Tray menu: the same seven commands, in the same order | `WndProc` | `window` | ✅ |
| Installer | `pt.nsi` | `installer/` | ≈ 21 |

## Not ported

- **Windows XP, 2000 and 32-bit Windows.** That includes the `EnumProcessModules`
  fallback for finding a process's name.
- **DDE address capture** (see 3).
- **The C++ save files `db_BACKUP.PT` and `db_TEMP.~PT`** (see 7).

## Performance

The milestone 1 benchmark compares the Rust app with the C++ baseline on the same
synthetic databases: [`bench/results/2026-12-21-rust-m1.md`](../bench/results/2026-12-21-rust-m1.md).
In short:
- Startup time is the same. An autosave takes 1.1 to 1.5 ms, where the C++ app takes 9
  to 179 ms, because only the changed rows are written.
- Startup CPU at the 10x size is 2.2 times the C++ app's, because loading reads on
  several threads; the first autosave pays it back.
- Memory is higher, partly from the 64-bit build. About 7.6 MiB at 10x is spare
  capacity in the loaded day lists, which can be returned.
- The statistics window is slower to open and, at 10x, to close.

Milestone 2 works on the last two, and its benchmark is still to come. Day lists are
loaded at their exact size. The statistics tree gets the rows under a closed row when it
is opened, not all of them at once. The time-of-day filter reads the recorded intervals
again only when the tree or the dates changed.

## Deliberate differences

- Milestone 2 follows the Windows app theme in the statistics window and app dialogs.
  Windows High Contrast takes precedence.

Tracking and saving:

1. **The sample timer restarts when the sample setting changes.** The C++ app applies
   a new interval only after a restart.
2. **Elevated apps are tracked.** The process is opened with
   `PROCESS_QUERY_LIMITED_INFORMATION`; the C++ app skipped those samples.
3. **No DDE.** Firefox, Opera and IE no longer answer DDE, and a request can stall for
   seconds. Chrome and Edge are read through UI Automation, with time limits, on the
   sampler thread. More browsers come in milestone 3.
4. **Keyboard, mouse and controllers share one "last input" time,** so away detection
   sees controller input too.
5. **Input hooks that Windows removes are put back.** The app compares its hooks with
   `GetLastInputInfo`, and hooks that fail to reinstall are retried.
6. **A save that fails at exit is shown** rather than lost silently, and the app exits
   with a failure code.
7. **One backup per day** (`db_BACKUP_YYYY_MM_DD.sqlite`), made before the first save of
   the day and kept across restarts that day. The C++ app copies the whole database on
   the first save of every run and also keeps `db_BACKUP.PT`, a copy of the previous
   save. SQLite's write-ahead log already protects against a save cut short. A damaged
   database offers to restore the latest backup.
8. **A named mutex backs up the window class check,** so two copies started at once
   can't both run.
9. **The tray icon is retried on a timer,** instead of a blocking `Sleep(10000)`.

Data:

10. **The database is `db.sqlite`, saved by writing only what changed.** The first run
    imports `db.PT` from the same folder and never changes it.
11. **Settings are clamped to the dialog's ranges when loaded,** before the load-time
    cull, so a damaged culling setting can't cull nearly everything.
12. **The HTML report escapes names** and leaves hidden nodes out. The C++ app prints
    names as they are, so a title with `<` in it breaks the page. It also prints a hidden
    node's time beside an empty name. A node whose only child has no time in the view
    gets its numbers, where the C++ app prints just its name. Writing the report over
    the database in use, or the `db.PT` it was imported from, is refused.
13. **A database export is a SQLite file,** which this app can open or merge, unless its
    name ends in `.PT`, which writes a file for the C++ app. The new file replaces the
    old one only once it is complete. Exporting over the database in use, or the `db.PT`
    it was imported from, is refused.
14. **Merging takes `.PT` and SQLite files,** refuses the database in use and the `db.PT`
    it was imported from (that would double everything), and saves straight away. A
    SQLite file is read without changing it or leaving files beside it. As in the C++
    app, the merged database is culled with this one's setting, and new nodes start
    untagged and visible. Its tag numbers may mean different tags.

Statistics window:

15. **Folding goes by how many children a node has now.** A node with one child and no
    time of its own shares a row with that child. The C++ app stops folding a node for
    good once it has had a second child.
16. **Bars show the tags the time came from.** The C++ app draws a node whose time all
    came from one other tag in the node's own colour.
17. **The start of the date range is kept** between openings in one run, unless a click
    on a bar of the graph set it. The C++ app goes back to the oldest day. A range that
    ends before it starts shows nothing, as in the C++ app.
18. **Totals are 64-bit,** so long ranges' percentages don't wrap around, and **a start
    time of exactly midnight is shown,** where the C++ app took minute 0 to mean none.
19. **Manual Override ignores text that isn't a whole percentage** (0 to 10,000). The
    C++ app's `atoi` scaled the time to nothing.
    The Edit menu also offers date-range override and deletion for selected branches
    in the filtered view.
20. **Sizes in pixels scale with the monitor's DPI:** the minimum bar width and the
    window's minimum size.

Milestone 2 uses Unicode case folding for the statistics substring filter. It matches
Cyrillic and other scripts regardless of case, including folds such as `ß` to `ss`.

Milestone 2 stores a variable number of tags in SQLite and matches their names when
merging databases. The default untagged slot remains in the first position. Legacy
`.PT` exports keep the first fifteen slots, so use SQLite to retain every tag.

Statistics Filters can include and exclude tags, limit the view to a program, and
exclude hidden branches from totals and graphs. Time View can focus on one branch.

Installer:

21. **The installer is for 64-bit Windows 10 and newer,** and a new install goes to
    Program Files. It installs under the C++ app's name, registry keys and shortcuts, so
    it replaces an installed C++ app in its folder. The finish page starts the app as
    the user, not elevated like the installer. Starting with Windows is an option of its
    own, and unticking it removes the startup shortcut an earlier install made.
    Uninstalling removes the installed files and then the folder only if it is empty,
    where the C++ uninstaller deletes the whole folder.

Tracking Rules in the tray menu can exclude original program names or titles and
rewrite titles before new samples are recorded. Saved rules are kept in SQLite.

Auto-tag rules can assign tags to new nodes or to existing nodes without a tag.
Substring matching ignores case. The first matching rule assigns the tag.

A Tracking Rule can keep a foreground program active. Advanced Settings can
count camera or microphone use as activity and discard time before an idle timeout.
With idle-time removal on, recent time during a pause appears after activity resumes.

The app also records when time was spent, as intervals beside each day's totals, unless
Advanced Settings turns that off. They move, merge and go away with the day records they
belong to. `.PT` files can't hold them.

The Timeline tab shows one day in order, coloured by tag, by program, window or tag. It
starts at the last day of the date range, or at the day being tracked if that is earlier,
and follows the Statistics filters. Filters can also limit the statistics to a time of
day, such as 9:00 to 17:00 or 22:00 to 6:00. That counts only time recorded with its
start, and turns the date-range edits off, since those change whole days.

A node or a tag can have a daily limit, set from a right-click or the Edit menu in
Statistics. A notification tells the user once a day when tracked time reaches it, and a
click on it opens Statistics. A node's limit counts everything below it, and a tag's all
nodes with that tag, inherited or not. Daily Limits in the tray menu lists them with
today's time. Load-time culling keeps a node that has a limit. `.PT` files, view exports
and merges leave limits out, and an export to `.PT` says how many it left out.

A database from an older version is upgraded when it is opened, and a copy of it as it
was stays in the same folder.

A left click on the tray icon opens Statistics. The right-click menu can pause
tracking for 15 minutes, an hour, or until resumed. The paused icon has two bars.

The tray also exports the current view as path CSV, daily tag CSV, timeline CSV, or a
JSON tree.
The same formats are available from pt-db. See the [database guide](database.md).

Time View can leave gaps on empty weekdays or all empty days. Hover shows tag times.
A bar click changes the Statistics date range while keeping the overview, and
double-click zooms to the first recorded day of the bar. Changing the period after a
click moves the range to the bar that then holds the selected day. Restore Range returns
to the earlier dates and period. That, Quick Set or a new date also ends the selection of
the bar.
