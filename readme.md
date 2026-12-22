ProcrastiTracker
================

> **RustyProcrastiTracker**: this fork is rewriting ProcrastiTracker in Rust.
>
> - **Milestone 1:** a Windows port at feature parity with upstream commit `6400c8f`,
>   storing data in SQLite and importing existing `.PT` databases.
> - **Milestone 2:** upstream's open issues and its [TODO list](docs/TODO.txt).
> - **Milestone 3:** Linux and macOS, more browsers, and data interop.
>
> Each milestone is benchmarked against the C++ app; see [`bench/`](bench/README.md).
> This branch holds only the Rust code. The C++ sources are on `master` (upstream commit
> `6400c8f`), and the text after this box is upstream's description of the C++ app.
>
> | Rust crate | Purpose |
> |---|---|
> | [`pt-core`](crates/pt-core) | The time tree, days, settings and dates, with no platform code |
> | [`pt-store`](crates/pt-store) | The SQLite database, `.PT` import and export, and the `pt-db` tool |
> | [`pt-legacy`](crates/pt-legacy) | Reads and writes the legacy `.PT` database format |
> | [`pt-gen`](crates/pt-gen) | Generates deterministic synthetic databases |
> | [`pt-bench`](crates/pt-bench) | Black-box benchmark harness for any build |
> | [`pt-win`](crates/pt-win) | The Windows app (`procrastitracker.exe`) |
>
> Build and test with `cargo test --workspace` (Rust 1.88 or newer). The Rust app keeps
> its database as `db.sqlite` in the same folder as the C++ app's `db.PT`
> (`%APPDATA%\procrastitrackerdbs`) and imports `db.PT` the first time, leaving it as
> it is. Both apps use the same window class to find a running copy, so only one of
> them runs at a time.
>
> The [database guide](docs/database.md) explains SQLite, CSV, and JSON exports.
>
> [`docs/m1-parity.md`](docs/m1-parity.md) lists each C++ feature, where the Rust app
> has it, and every deliberate difference. [`docs/m2-features.md`](docs/m2-features.md)
> lists what milestone 2 adds, by upstream issue. `installer\build-installer.ps1` builds the
> Rust app's installer (it needs [NSIS](https://nsis.sourceforge.io) 3), which replaces
> an installed C++ app in place; CI builds it too.

This is the source code repository for ProcrastiTracker, a Windows time tracking
application available at
[http://strlen.com/procrastitracker/](<http://strlen.com/procrastitracker/>)

It is a small application that sits in your tray and checks which
application/url you’re on every 10 seconds, and then collects that into a custom
tree-database that allows you to view statistics on your computer use.

For more information on how it works, see
[http://strlen.com/procrastitracker/](<http://strlen.com/procrastitracker/>)

Source code
-----------

While pretty much all code I’ve ever written is portable, this is an exception.
It makes use of Windows specifics such as hooks and DDE to gather its
information, and for some reason, to keep the app small and fast, I decided to
write its UI directly using Win32 controls (ugh!), so it is very much
non-portable. Would be a fair bit of work to change that, you’re welcome to try
:)

Code is generally old and crufty, didn’t feel like cleaning it up for its open
source release, sorry. That said, this code has been running on quite a few
peoples computers for many years, it appears to be at least very stable.

The code uses some features that are available only from Windows Vista onwards.

Licence
-------

The code and all their associated files are released under the [Apache v2
license](<http://www.apache.org/licenses/LICENSE-2.0>).

