# AGENTS.md

Context for Codex. The project guide is [`CLAUDE.md`](CLAUDE.md): despite its name it is
written for any agent. Read it in full before any task; all of it applies to you. This file
only adds what `CLAUDE.md` doesn't cover: working next to Claude Code, this machine's real
data, the PR routine and test-driving notes. If the two seem to disagree, ask the user.

Keep the two files apart: facts about the code, commands and rules go in `CLAUDE.md`;
this file holds only coordination and machine notes.

## Where things stand

- Milestone 1 is done and lives on `milestone-1`. Milestone 2 is in progress on
  `milestone-2`. Its plan, in PR order, is [`docs/m2-plan.md`](docs/m2-plan.md): work on
  what it lists unless the user asks for something else.
- Upstream's issues are on aardappel/procrastitracker. The fork has issues turned off.

## Working next to Claude Code

Claude Code works in this repository too, sometimes at the same time and in the same
folder.

- Before starting a PR from the plan, check that nobody else has it: look for an open PR
  (`gh pr list --repo PratyushBhattacharya1/RustyProcrastiTracker --base milestone-2`) and
  for an `m2/<topic>` branch (`git branch -a`).
- Work in a worktree of your own:
  `git worktree add ..\rpt-<topic> -b m2/<topic> origin/milestone-2`.
- In a folder someone else uses, never stash, reset, clean or switch branches, and commit
  only files you changed. Two agents never edit the same files at once.

## Real data on this machine

This adds to `CLAUDE.md`'s "Never touch real data":

- The installed C++ app runs all the time. Never stop a `procrastitracker.exe` you didn't
  start.
- The user also runs the Rust app on a copy of their real database, in
  `%USERPROFILE%\pt-rust-test` with window class `PT_RUST_DOGFOOD`. Treat that folder like
  `%APPDATA%\procrastitrackerdbs`: don't read it, list it or run tools on it, and never use
  that folder or window class for a build of yours.
- A copy of the app you start records the real windows in front while it runs, so its
  scratch database holds real titles. Delete the scratch folder afterwards, and print
  counts, never node names.

## Pull requests

- Branch `m2/<topic>` from `origin/milestone-2` and open the PR into `milestone-2`
  (`gh pr create --repo PratyushBhattacharya1/RustyProcrastiTracker --base milestone-2`).
  Never push to `master`, `milestone-1` or `milestone-2` directly.
- The network here drops out: retry `git push` and `gh` a few times before giving up.
- CI has four checks: Windows (fmt, clippy, test), Windows installer, ubuntu-latest and
  macos-15-intel. All four must pass.
- Every PR gets a code review before it is merged. Don't merge unless the user tells you to.
- A PR updates its entry in `docs/m2-plan.md`.

## Benchmarks

Run one only when the user asks for it in that request; the results have been unreliable.
Then, before starting, tell the user and wait until they have stopped using the computer.
Ask them to set the power mode to "Best performance" (don't change it yourself), keep the
display on for the run with `SetThreadExecutionState`, and run the C++ baseline and the
Rust app back to back.

## Driving the Win32 UI in tests

The committed suite is in [`tests/ui`](tests/ui/README.md): add to it whenever a PR changes
the UI. It takes the focus and opens windows, so run it here only when the user agrees, and
never while they compare the Rust app with the C++ one: both would record its windows. CI
runs it on every PR. The tricks it uses, for writing new cases:

- UI Automation sees the statistics window's tree view as an empty pane. Use MSAA:
  `AccessibleObjectFromWindow(hwnd, OBJID_CLIENT, IID_IAccessible)` and
  `AccessibleChildren`. Row names are the labels; `accState & 0x8000` means the row is in a
  collapsed parent; `accSelect(3, child)` selects one row. Rows under a closed row are only
  there once it has been opened. Tabs have no default action:
  click them at `accLocation` with posted `WM_LBUTTONDOWN` and `WM_LBUTTONUP`.
- Call `SetProcessDPIAware()` before capturing a window, or the capture is cut short.
- Combo boxes: `CB_SETCURSEL`, then post `WM_COMMAND` with `CBN_SELENDOK` (9) in the high
  word. Edit boxes: `WM_SETTEXT` fires `EN_CHANGE`.
- A message box with only OK gives the button the id `IDCANCEL` (2). Its text is the
  `Static` with id 0xFFFF.
- File dialogs: the save dialog's name box is the `Edit` with id 0x3E9; in the open dialog
  it is the `Edit` inside the combo with id 0x47C. Set it with `WM_SETTEXT`, then
  `BM_CLICK` button 1. For several files, enter the folder first, then `"a" "b"`. The
  "Confirm Save As" question is a task dialog: click the `Button` whose text is `&Yes`.
- Find dialogs by the class `#32770`. `FindWindow` ignores case, so the app's hidden
  `procrastitracker` window also matches "ProcrastiTracker".
- An export finishes a moment after its dialog closes: wait for the file.

## Small things

- `core.autocrlf` is on here while the repository stores LF, so git's CRLF warnings are
  expected. Don't renormalize files.
- `docs/TODO.txt` is upstream's file in Windows-1252, not UTF-8: edit it with something
  that keeps its bytes.
- `cargo` needs crates.io and `gh` needs GitHub. If your sandbox blocks the network, ask
  the user instead of working around it.
- Write docs, comments and commit messages like the existing ones: plain words, short
  sentences, what changed and why.
