# Milestone 2 manual test

CI already runs the tests in [`tests/ui`](../tests/ui/README.md) in light and dark mode. This
list has what they can't check: real programs, real hardware, several days of use, and how
things look.

## Before you start

**Use a copy of your database.** Milestone 2 upgrades `db.sqlite` when it opens it, and
milestone 1 can't open the file after that. A copy from before the upgrade stays beside it
(`db_BEFORE_UPGRADE_1.sqlite`), but don't point this build at a folder that another version
still uses.

1. In the repository folder, build into a folder of its own, so that this can't replace a
   build you are using:

   ```powershell
   cargo build --release -p pt-win --target-dir target\m2
   ```

2. Close the app you use now with Exit in its tray menu, so that it saves everything. Copy
   its database into a new folder, `$HOME\pt-m2-test`, then start that app again the way
   you usually do. The database is `db.PT` for the C++ app and `db.sqlite`
   for the Rust app. If there is a `db.sqlite-wal` beside it even after Exit, copy that too:
   it holds the latest changes.
3. Start the test build in a new PowerShell window, in the repository folder:

   ```powershell
   $env:PT_DATA_DIR = "$HOME\pt-m2-test"; $env:PT_WINDOW_CLASS = "PT_M2_TEST"; .\target\m2\release\procrastitracker.exe
   ```

**Always start it with that whole line**, also after a restart of Windows. Without the first
two parts it would use the installed app's data folder and upgrade the database there. Use
that PowerShell window for nothing else.

The two apps have the same tray icon. Only the test build's menu has Pause Tracking. Edit,
merge and delete only in that one.

## First start

- [ ] Totals for All Time are the same as in the older version.
- [ ] `db_BEFORE_UPGRADE_1.sqlite` is in the folder if the copy was a milestone 1 database.
- [ ] Statistics opens and closes quickly with your real data.
- [ ] Rows open and close with the mouse, also those beside the graph in Time View, and
      reopened rows show what was in them.
- [ ] With a row selected, `*` on the number pad opens every row under it without a long wait.

## A few days of normal use

- [ ] Each day's total is close to the older version's, if both run.
- [ ] Chrome and Edge show the site. No stutter while browsing (#89, #118).
- [ ] The Timeline of yesterday looks like your day, including pauses and away time.
- [ ] Sleep and resume, locking the screen, and a restart leave no wrong or missing time.
- [ ] After midnight, or your day start hour, time counts for the new day.
- [ ] Nothing is lost after ending the app from Task Manager, except the last minutes (#67, #73, #109, #115).

## Tracking

- [ ] A program run as administrator is recorded. Are its keys and clicks counted? (#36)
- [ ] A rule keeps a video player active while you watch (#86).
- [ ] With the camera and microphone setting on, a call without input isn't idle (#90).
- [ ] With "Discard time since the last activity when idle" on, a break doesn't count (#42).
- [ ] A game controller keeps you active, and the away question doesn't appear (#39).
- [ ] Pausing for 15 minutes shows on the icon and ends by itself (#3).

## Tray icon

- [ ] Left, right and quick double clicks, also many in a row (#55, #59).
- [ ] The icon comes back after restarting Windows Explorer from Task Manager (#46).
- [ ] A daily limit of a minute or two on a program you use shows one notification, and a
      click on it opens Statistics (#79).
- [ ] A limit reached during a fullscreen game or video, or with Do Not Disturb on: when does
      the notification show, or does it at least wait in the notification center?

## Look

- [ ] Light, dark and a High Contrast theme, and changing between them while windows are open (#107).
- [ ] A second monitor with another scale: text and columns in Statistics, Timeline and Daily Limits.
- [ ] Every dialog can be used with the keyboard alone.

## Data

- [ ] CSV exports open correctly in your spreadsheet program, also with accents or other scripts (#19, #53).
- [ ] Merging a second database adds its time once (#116). Merging it twice doubles it;
      halving the date range puts it right (#112).

## Installer

Only when you are ready to replace the installed app, because the installer does that.

- [ ] It keeps the existing data, and the app starts with Windows.
- [ ] What does your antivirus say? (#20, #63)

## Benchmark

Still to do, with the computer left alone while it runs. See [`bench/README.md`](../bench/README.md).

- [ ] Milestone 2 against milestone 1 and the C++ app, back to back.
- [ ] Opening and closing Statistics at the 10x size, and memory after loading.
- [ ] How much larger recorded intervals make the database.
- [ ] Refreshing Statistics with a time of day set, on a database with many intervals.
