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
   you usually do. The database is `db.PT` for the C++ app and `db.sqlite` for the Rust
   app. If there is a `db.sqlite-wal` beside it even after Exit, copy that too: it holds the
   latest changes.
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

- [ ] Totals for All Time are the same as in the older version, with the end date set to
      yesterday in both. The older version has gone on counting today.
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
- [ ] Nothing is lost after ending the app from Task Manager, except the last minutes
      (#67, #73, #109, #115). End the right one: on the Details tab, the "Image path name"
      column shows `target\m2`.

## Tracking

- [ ] A program run as administrator is recorded. Are its keys and clicks counted? Point at
      its row in Statistics to see them (#36).
- [ ] The scroll wheel is counted there too (#22).
- [ ] A "Keep program active" rule keeps a video player active while you watch, in a window
      and not fullscreen, which counts as active anyway (#86).
- [ ] With "Stay active while a camera or microphone is in use" on, a call without input
      isn't idle (#90).
- [ ] With "Discard time since the last activity when idle" on, a break longer than "Idle
      Time (Seconds)" doesn't count at all (#42).
- [ ] A game controller keeps you active, and the away question doesn't appear (#39). Both
      are off by default: turn on "Not idle if Xbox Controller activity detected", and set
      "Show dialog when away less than (Minutes)" to 60.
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
- [ ] Click a tag in Statistics, select several rows with Ctrl or Shift, and press T: all
      get the tag (#28, #104, #114).
- [ ] Merging the test folder's backup of today (`db_BACKUP_...`, with today's date) doubles
      the days before today and loses nothing (#116). To undo that, show All Time up to
      yesterday, select the top row, and enter 50 in Edit > Manual Override in Date Range
      (#112). Don't use an older backup: that would also halve the days after it.
- [ ] A full disk gives one warning, not one at every save, and saving works again once
      there is room (#105). To try it, exit the test build, start it with `PT_DATA_DIR` set
      to a folder on a small USB stick, set "Autosave interval (Minutes)" to 1, and fill the
      stick.
- [ ] A damaged database brings an offer to restore the newest daily backup (#67). Do this
      last, because the test folder loses what came after that backup: exit the test build,
      replace the folder's `db.sqlite` with any text file of that name, and start it again.

## Installer

Only when you are ready to replace the installed app, because the installer does that. Exit
the app and copy its data folder, `%APPDATA%\procrastitrackerdbs`, somewhere safe first.

- [ ] It keeps the existing data, and the app starts with Windows.
- [ ] What does your antivirus say? (#20, #63)

## Benchmark

Still to do, with the computer left alone while it runs. See [`bench/README.md`](../bench/README.md).

- [ ] Milestone 2 against milestone 1 and the C++ app, back to back.
- [ ] Opening and closing Statistics at the 10x size, and memory after loading.
- [ ] How much larger recorded intervals make the database.
- [ ] Refreshing Statistics with a time of day set, on a database with many intervals.
