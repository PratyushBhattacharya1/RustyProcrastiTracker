# Milestone 2: what became of each issue

This lists the 56 upstream issues that were open on 2026-12-21, and the outcome of each.
How each feature was planned and built is in [`m2-plan.md`](m2-plan.md).

- ✅ Done: in the app.
- ☑ Settled: milestone 1 already had it.
- ◐ Partly done or not certain: the row says what is open.

The last table lists what isn't planned, and why.

Statistics is the window that a left click on the tray icon opens. Its tabs are Statistics,
Time View and Timeline, and the Filters button is on the first one. A right click on the
icon opens the tray menu, which has Advanced Settings, Tracking Rules and Daily Limits.

The [manual test](m2-manual-test.md) has the checks that automated tests can't do. The
milestone 2 benchmark hasn't been run yet.

## Seeing where time went

| Issue | Outcome | How to use it |
|---|---|---|
| #15 Timeline view | ✅ | Statistics > Timeline shows one day in order, in the colours of the tags. List it by program, by window or by tag. |
| #27 Filter by time of day | ✅ | Statistics > Filters: choose a start and end time. Night hours such as 22:00 to 6:00 work too. Only time with recorded hours counts. |
| #91 Store when each interval happened | ✅ | On by default: Advanced Settings > "Record when time is spent, not just how much". Time recorded before this has no hours. |
| #117 More filters | ✅ | Statistics > Filters: include or exclude several tags, choose a program, leave out hidden branches. For a website, type its name in "Filter on sub-string". |
| #85 Hide a record in the bar graph | ✅ | Hide the row with Ctrl+H, then turn on "Exclude hidden branches from totals and graphs" in Filters. |
| #53 Languages other than English | ✅ | The text filter ignores case in all scripts, and HTML exports declare UTF-8. |
| #62, #72, #76, #101 Quick Set gives wrong dates | ☑ | Tests cover the reported month and year boundaries. |

From the TODO list, Time View can leave gaps for days without use. A click on a bar sets the
date range, a double-click zooms to a day, and Restore Range goes back. Pointing at a bar
lists the time per tag.

## Tags

| Issue | Outcome | How to use it |
|---|---|---|
| #97 Custom tags | ✅ | "+ Tag" in Statistics. There is no limit of 15 any more; only `.PT` exports still have it. |
| #26 Context menus and tag colours | ✅ | Right-click a row to tag it, or a tag to rename, recolour or remove it. |
| #111 Change and swap tag colours | ✅ | Right-click a tag > Change Color, or Swap Color With. |
| #48, #74, #96 Tag automatically | ✅ | Tray menu > Tracking Rules: tag by a piece of text or a regular expression. It can also tag untagged rows that exist already. |
| #28, #104, #114 Tag many rows at once | ☑ | Click a tag in the list, select rows with Ctrl, Shift or Ctrl+A, then press T. |
| #37 Filter out apps and tags, a "+" button, a timer | ✅ | Filters can exclude tags. To leave out a program, hide its row and exclude hidden branches. "+ Tag" adds a tag, and a daily limit is the timer. |

## What gets tracked

| Issue | Outcome | How to use it |
|---|---|---|
| #3 Pause tracking | ✅ | Tray menu > Pause Tracking: 15 minutes, an hour, or until resumed. The icon shows it. |
| #18 Regular expressions | ✅ | Tray menu > Tracking Rules: rewrite titles before they are stored, or leave programs and titles out. Rows recorded earlier stay as they are. |
| #79 Time limits | ✅ | Right-click a row or a tag > Set Daily Limit. Daily Limits in the tray menu lists them. A notification tells you when it is reached, but Windows doesn't pop it up while Do Not Disturb is on. The app doesn't block anything. |
| #86 Video players count as active | ✅ | Tracking Rules > "Keep program active", with the program's name, such as `vlc`: it stays active while it is in front. |
| #90 Not idle while the webcam is on | ✅ | Advanced Settings > "Stay active while a camera or microphone is in use". Off by default. |
| #42 Take back the time before going idle | ✅ | Advanced Settings > "Discard time since the last activity when idle". Off by default. |
| #39 Controller input and the away timer | ☑ | Advanced Settings > "Not idle if Xbox Controller activity detected". Off by default. |
| #22 Scroll wheel not counted | ☑ | Point at a row in Statistics to see its keys, clicks and scroll wheel count. |
| #36 Programs run as administrator tracked partly | ◐ | Their time is recorded. Whether their key and click counts are seen is a manual check. |
| #8 Browser addresses, start and end times | ◐ | For Chrome and Edge the site is recorded, such as `github.com`, but not the full address. Firefox comes in milestone 3. Timeline shows start and end times. |
| #110 Firefox windows aren't grouped by site | ◐ | Not yet: Firefox's sites come in milestone 3. Until then a rewrite rule can group its titles. |

## Correcting and exporting

| Issue | Outcome | How to use it |
|---|---|---|
| #4 Delete a record | ✅ | In Statistics, Edit > Delete Nodes, or Delete Time in Date Range for only the days shown. |
| #112 Remove duplicates after a double merge | ✅ | Show the days that doubled, select the top row, then Edit > Manual Override in Date Range and enter 50. Key and click counts stay doubled. |
| #19, #54, #77 Read the data elsewhere | ✅ | CSV and JSON exports in the tray menu and in `pt-db`. [`database.md`](database.md) documents the SQLite file. There is no MySQL export; import the CSV instead. |
| #60 Use SQLite | ☑ | The database is `db.sqlite`. |

## Reliability and Windows

| Issue | Outcome | Notes |
|---|---|---|
| #67, #73, #109, #115, #116 Database corrupt, days gone | ☑ | A save is one transaction that either happens completely or not at all. There is a daily backup, a copy before each upgrade, and an offer to restore when the file is damaged. |
| #89, #118 Hangs, and far too little time counted | ☑ | The old way of asking browsers for addresses is gone. The reporter of #118 traced both problems to it. |
| #105 A message every two seconds when the disk is full | ☑ | It warns once. |
| #46 Tray icon doesn't come back | ☑ | The app tries again on a timer. |
| #59 Clicks on the tray icon | ✅ | Left click opens Statistics, right click opens the menu. |
| #55 System freeze on a double-click on the icon | ◐ | Never reproduced. The click handling is new; the manual test checks it. |
| #107 Dark mode | ✅ | Follows the Windows app theme. Menus, message boxes and Windows' own dialogs keep the look Windows gives them. |

## Not planned

| Issue | Why |
|---|---|
| #20, #63 Antivirus warnings | Counting keys and clicks looks like a keylogger to scanners. A signed installer helps, which needs a paid certificate. **Open decision.** |
| #57 Password protection | A password would only hide the window, not protect the file, and the Windows account already does that. **Open decision.** |
| #16 mIRC's inner windows | Special code for one program. |
| #34 Sysinternals Desktops | That tool makes desktops the app can't see. Windows' own virtual desktops work. |
| #49 Donate button | Not for this fork. |
| #50 Contexts from network and system state | A large rules window for a rare need. |
