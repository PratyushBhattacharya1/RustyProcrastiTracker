# Milestone 2 plan

Milestone 2 takes on upstream's open issues and its TODO list ([`TODO.txt`](TODO.txt)). This
plan covers the 56 issues open on aardappel/procrastitracker on 2026-12-21. Upstream has no
commits after `6400c8f`, the milestone 1 parity commit, so no upstream change is left to port.

Each PR goes from a `m2/<topic>` branch into `milestone-2`, gets a code review, and is merged
once CI passes. Milestone 2 ends with a benchmark against milestone 1 and the C++ app, and a
manual test.

## What the issues come down to

| Theme | Issues | Where |
|---|---:|---|
| Data loss, corruption and miscounted time | 11 | Settled by milestone 1's SQLite store and tracker; checked in the manual test |
| Tagging: more tags, colours, bulk and automatic tagging | 10 | PRs 4, 8; bulk tagging is already in milestone 1 |
| Tracking controls: pausing, tray clicks, what counts as idle | 6 | PRs 9, 10; controllers are already in milestone 1 |
| Seeing time: timeline, time of day, filters | 5 | PRs 5, 13, 14 (and PR 12 for the TODO's graph items) |
| Getting data out: reading the database, SQLite, CSV, JSON | 4 | PR 11; `db.sqlite` is already readable |
| Quick Set date ranges across a month or year boundary | 4 | Settled; regression tests in PR 3 |
| Browsers' URLs | 2 | Chrome and Edge in milestone 1; Firefox in milestone 3 |
| Fixing mistakes: a double merge, deleting | 2 | PR 6 |
| Rewriting window titles before they are stored | 1, plus TODO | PR 7 |
| Reminders and time limits | 1, plus #37 | PR 15 |
| Other: antivirus warnings, dark mode, password, Unicode, niche requests | 10 | PR 3, not planned, or your call |

Most requests are about the statistics window: tagging is slow and limited, and the
tree alone doesn't show *when* time was spent. The bug reports are mostly about lost or
miscounted time, which the C++ app's file format and DDE caused and milestone 1 replaced.

## Settled by milestone 1

These need no new feature. PR 3 adds regression tests where a test can show the fix, and
the manual test at the end of milestone 2 checks the rest.

| Issue | What milestone 1 changed |
|---|---|
| #60 Use SQLite | The database is `db.sqlite`; `node_paths` and the other views make it readable from any SQLite tool. |
| #67, #73, #109, #115, #116 Database corrupt or lost, days gone | Saves are SQLite transactions in WAL mode and write only what changed; a daily backup; a damaged file offers the latest backup. No more `db_TEMP.~PT` rename sequence. |
| #118 Undercounting, #89 statistics window hangs | DDE is gone (the cause the #118 reporter found). Chrome and Edge are read through UI Automation with time limits, on the sampler thread. |
| #105 Disk full: an error every two seconds | A failing save warns once. |
| #62, #72, #76, #101 Quick Set ranges wrong across a month or year | Ranges use calendar dates. PR 3 covers rolling ranges, Yesterday on January 1 and Since Monday Morning across a month boundary. |
| #28, #104, #114 Select several nodes and tag them | Multi-select (Ctrl, Shift, Ctrl+A) and the T key, from upstream's last commits. |
| #4 Delete a record | Edit > Delete. Deleting only a date range's time is PR 6. |
| #39 Controller input resets the away timer | Controllers share the "last input" time. |
| #46 Can't recreate the tray icon | The icon is retried on a timer, with no blocking popup. |
| #22 Scroll wheel not counted | Counted (fixed upstream before `6400c8f`). |
| #36 Elevated apps tracked partly | Elevated apps' samples are kept. Whether their input counts are seen is a manual-test check. |
| #55 Double-clicking the tray icon freezes the system | Never reproduced upstream. PR 10 changes the tray clicks; the manual test checks it. |
| #19, #54, #77 Reading the database | Partly: `db.sqlite` is a documented, open format. PR 11 adds the schema document and CSV and JSON exports. |
| #53 Non-English text | The HTML export declares UTF-8. PR 3 makes the substring filter ignore case in Unicode text. |

## Not planned

| Issue | Why |
|---|---|
| #16 mIRC's inner windows | The app tracks window titles; app-specific code for one IRC client isn't worth it. |
| #34 Sysinternals Desktops | That tool makes separate Windows desktops, which input hooks can't see. Windows' own virtual desktops work. |
| #49 Donate button | Not a feature for this fork. |
| #50 Contexts from network and system state | Niche, and a large rules UI. Could join milestone 3's data interop if wanted. |
| #20, #63 Antivirus warnings | Input hooks look like keyloggers to scanners. The fix is a signed installer, which needs a code-signing certificate: **your call**. |
| #57 Password protection | Without encrypting the database a password only hides the window, and the Windows account already guards the files: **your call**. |

Milestone 3 has #8 and #110 (Firefox's URL; Chrome and Edge already work), more browsers,
and the TODO's multi-user and client-server ideas.

## The PRs

In order. Each line gives the issues it closes, then what it does.

1. **`m2/ui-tests`: a UI test harness.** No issues. Turns the PowerShell drivers used in
   milestone 1 into [tests in CI's Windows job](../tests/ui/README.md). They check the tracker
   and away dialog, the statistics window through MSAA, filtered HTML and SQLite exports,
   and merging .PT and SQLite files. Every later PR that changes the UI adds to them.
2. **`m2/stats-split`: restructure the statistics window, no behaviour change.** No issues.
   The statistics window's code lives in [`pt-win/src/stats/`](../crates/pt-win/src/stats/).
   The dialog, trees, Edit menu and Time View have their own modules. Handlers that used
   to post their own retries share a helper and keep the same retry rules.
3. **`m2/fixes`: small fixes and regression tests.** #53. The statistics substring filter
   uses Unicode case folding. The Windows UI test filters a Cyrillic title and checks the
   exports. Core tests cover the reported Quick Set dates for #62, #72, #76 and #101.
4. **`m2/tags`: tags without the legacy limit.** #97, #111, #26, and the add button from
   #37. Add and rename tags in Statistics. The tag-list menu can pick or swap colors and
   remove tags. The tree menu applies a tag to the selection. Merges match exact tag names
   and keep local assignments and colors. SQLite upgrades version 1 in place. A `.PT`
   export keeps the first 15 slots and lists the omitted tags. Statistics store totals only
   for tags with time.
5. **`m2/filters`: more filters.** #117 and #85. Statistics Filters can include and exclude
   multiple tags, select a program, and omit hidden branches from totals and graphs.
   The tree menu can focus the Time View graph and period tree on a single branch.
6. **`m2/range-edits`: edits limited to the date range.** #112 and #4. Manual Override and
   Delete can act on the date range shown instead of all time, so a double merge can be
   halved for the months it doubled. Added separate Edit commands for the selected
   branches and inclusive dates that match the view filters. Scaling preserves other
   counters. Deleting removes
   day records and keeps the nodes and tags.
7. **`m2/rules`: rewrite and exclude rules.** #18, and the TODO's "exclude certain
   activities" and "strings filtered out of the title". A rules dialog: a regular
   expression with a replacement, applied to a sample before it is split into a path, so
   `.* - YouTube` becomes `YouTube`, and exclude rules by program or title. Rules are
   stored in a new table (schema version 3, migrated from 2 and tested on a prior
   file). The tray's Tracking Rules editor tests patterns on sample values before
   saving. Exclusions use the original program or title, then ordered rewrites
   modify the title before the tracker builds its path. Program patterns match the
   lowercase executable name without its extension. View exports omit private rules.
8. **`m2/auto-tag`: tag by rule.** #48, #74, #96, and the TODO's persistent substring
   tagging. A rule (substring or regular expression) tags matching nodes now and as they
   appear. Tracking Rules offers case-insensitive substring and regex auto-tags.
   The first matching rule wins. Applying rules to existing nodes preserves explicit
   tags. New tracked, away, and merged nodes use the same rule matching. Rule targets
   follow renamed tags, and deleting a tag removes its rules.
   SQLite schema 4 migrates existing tracking rules from schema 3.
9. **`m2/idle`: what counts as active.** #86, #90, #42. Programs that never count as idle
   while in front (video players), the webcam or microphone being in use (Windows records
   this in the registry), and an option to take back the minutes before going idle
   instead of counting them. Tracking Rules can keep a matching foreground program
   active. Advanced Settings can count camera or microphone use and discard time
   during pauses that reach the idle threshold. Both settings default to off.
   SQLite schema 5 keeps earlier tracking rules and tag targets.
10. **`m2/tray`: pausing and tray clicks.** #3 and #59, and the TODO's left click. Pause
    tracking from the tray menu (15 minutes, an hour, until resumed) with the icon showing
    it. A left click opens Statistics and a right click opens the menu. Pause
   prevents new samples and away prompts, and timed pauses resume automatically.
11. **`m2/exports`: CSV, JSON and the schema.** #19, #54, #77, and the TODO's CSV export
    and per-tag per-day CSV for billing. Exports of the view as CSV (one row per path),
    tags per day as CSV, and the tree as JSON, from the tray menu and from `pt-db` so they
    can be scripted. The tray reports use the active Statistics filters and the CLI
    accepts equivalent data filter options. The [database guide](database.md)
    documents the schema, readable views, and report formats.
12. **`m2/graph`: a better time graph.** TODO items: gaps for days without use (optional,
    weekends too), clicking a bar sets the date range to it, double-clicking zooms to that
    day, and per-tag times on hover. Daily spacing can show weekday gaps or all
    empty days between recorded bars. Clicking filters Statistics while keeping
    the graph overview, and changing the period then keeps the range on the selected bar.
    Double-clicking a grouped bar zooms to its first recorded day. Restore Range brings
    back the previous dates and period, and closing the window forgets the click.
13. **`m2/intervals`: record when time was spent.** #91 and the start and end times of #8.
    A new table of intervals (node, start, end), written by the tracker as it samples, with
    a run of samples on one node kept as one interval. Day totals stay as they are, so
    everything else keeps working. An import of a `.PT` file has none. Upgrading an older
    database keeps a copy of it first.
14. **`m2/timeline`: a timeline view.** #15 and #27, and the TODO's day view. A tab of the
    statistics window that shows one day's intervals in order, coloured by tag, and a
    time-of-day filter for the tree. The tray and `pt-db` export the timeline as CSV.
15. **`m2/limits`: time limits.** #79 and #37's timer. A daily limit on a tag or node, and
    a tray notification when it is reached. Daily Limits in the tray menu lists them.
16. **`m2/dark-mode`: dark mode.** #107. Statistics, Time View and the app's own dialogs
    follow the Windows app theme. High Contrast takes precedence. File dialogs and menus
    use Windows' appearance. The Windows UI suite also runs in dark mode.
17. **`m2/perf`: performance follow-ups.** From the milestone 1 benchmark: about 7.6 MiB of
    spare capacity in day lists at the 10x size, and the statistics window being slow to
    open and close at 10x. Also whatever PRs 4, 13 and 14 cost. Done without a benchmark:
    exact day lists, tree rows added when their parent opens, and no reading of unchanged
    intervals for the time-of-day filter. What it gains is measured in item 18.
    Then **`m2/followups`**, what the reviews of these PRs left open: dialogs that are closed
    under another one can open again, and what was entered in them counts at once or goes to
    what it was asked about.
18. **`m2/report`: benchmark and manual test.** The milestone 2 benchmark against
    milestone 1 and the C++ baseline, the manual test (including the settled issues'
    checks above), and [`m2-features.md`](m2-features.md) listing each issue's outcome.
    The outcomes and the [manual test](m2-manual-test.md) are written. Running that test and
    the benchmark is still to do.

## Across all PRs

- **Your `db.sqlite` must keep working.** Every schema change is a migration from the
  version before, tested on a file that milestone 1 wrote. A file from a newer version is
  refused, as it is now.
- **`.PT` stays an export and import format only.** What it can't hold (more than 15 tags,
  intervals, rules) is left out of a `.PT` export, with a message.
- **The data crates stay portable.** Rules, tags, filters, intervals and exports are
  `pt-core` and `pt-store` code with unit tests; `pt-win` only shows them.
- **This plan stays current.** Each PR updates its entry here. The outcomes are in
  [`m2-features.md`](m2-features.md).

## Your call

1. #57 password protection: not planned unless you want a simple lock on the statistics
   window.
2. #20 and #63: whether to get a code-signing certificate for the installer.
3. Interval recording (PR 13) is on by default, with a setting to turn it off. Intervals
   make the database larger; the benchmark will say by how much. Say if it should be off.
