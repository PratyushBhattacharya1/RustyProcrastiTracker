"""Seed and check disposable databases for the Windows UI tests."""

import sqlite3
import sys
from contextlib import closing
from pathlib import Path


def seconds(db, condition, values=()):
    return db.execute(
        "SELECT coalesce(sum(active_seconds), 0) FROM day_records WHERE " + condition,
        values,
    ).fetchone()[0]


def seed(db):
    with db:
        db.executemany(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)",
            [
                ("sample_seconds", 1),
                ("idle_seconds", 3600),
                ("away_dialog_minutes", 100),
                ("away_auto_minutes", 0),
                ("cull_seconds", 0),
                ("min_filter_minutes", 0),
            ],
        )
        for name in ("UI fixture visible", "UI fixture filtered"):
            node = db.execute(
                "INSERT INTO nodes (parent, name) "
                "SELECT id, ? FROM nodes WHERE parent IS NULL",
                (name,),
            ).lastrowid
            db.execute(
                "INSERT INTO days VALUES (?, 20200102, 0, 600, 0, 0, 0, 0, 0)",
                (node,),
            )


def main():
    action, filename, *args = sys.argv[1:]
    path = Path(filename)
    with closing(sqlite3.connect(path.as_uri() + "?mode=" + (
        "rw" if action == "seed" else "ro"
    ), uri=True)) as db:
        if action == "seed":
            seed(db)
        elif action == "sample":
            # Check that the sampler kept both the executable and synthetic title.
            print(seconds(db, "path = ?", (args[0],)))
        elif action == "away":
            if (seconds(db, "path = ?", ("Away - Commute or Travel",)) != 4900
                    or seconds(db, "path LIKE 'Away - %'") != 4900):
                raise SystemExit("Saved away time differed from the accepted duration")
        elif action == "export":
            # Verify that the export kept the selected row and its time.
            rows = db.execute("SELECT path, active_seconds FROM day_records").fetchall()
            if rows != [("UI fixture visible", 600)]:
                raise SystemExit("SQLite export did not contain exactly the filtered 600 seconds")
            if db.execute("PRAGMA integrity_check").fetchone() != ("ok",):
                raise SystemExit("SQLite export is damaged")
        elif action == "merge":
            # The two inputs are the same fixture in different formats, on a date
            # absent from the starting database. Group by path to ignore node IDs.
            query = (
                "SELECT path, sum(active_seconds) FROM day_records "
                "WHERE date = '2020-02-03' GROUP BY path"
            )
            with closing(sqlite3.connect(Path(args[0]).as_uri() + "?mode=ro", uri=True)) as source:
                expected = {path: total * 2 for path, total in source.execute(query)}
            if not expected or dict(db.execute(query)) != expected:
                raise SystemExit("Saved merge did not contain the data from both formats")
        else:
            raise SystemExit("Unknown database check")


if __name__ == "__main__":
    main()
