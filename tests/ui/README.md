# Windows UI tests

Run these on a Windows desktop you can leave alone briefly. The test takes focus, opens
two synthetic away prompts and several file dialogs, and adds a tray icon until it exits.
It needs Windows PowerShell 5.1 and Python 3.10 or later with its standard SQLite module.

```powershell
cargo build --locked -p pt-win -p pt-gen -p pt-store --bins
powershell.exe -NoProfile -ExecutionPolicy Bypass -File tests\ui\run.ps1
```

Use `-BinDir` to test binaries from another build directory. The Windows CI job runs the
same script with the runner's usual theme and again in dark mode. Pass `-ExpectDark` when the
Windows app theme is already Dark to check the tree and tag list backgrounds. The driver
creates its own app instance, window class and temporary database from `pt-gen` fixtures.
It stops only the process it started and removes its scratch folder.
Let the test finish without interacting with its windows so it can clean up.

Pass `-ScreenshotDir` to save pictures of some of the windows. CI keeps them with its run.

The driver samples a window with a generated title and checks the saved time. It posts
the app's away message so there is no need to wait for the idle timer. It uses MSAA to read
the Statistics tree and locate tabs, then checks the date, text and time-of-day filters and
the timeline, also in the smallest window. The export and merge cases drive the file dialogs
and verify the saved results through SQLite.
