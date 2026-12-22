"""Seed and check disposable databases for the Windows UI tests."""

import csv
import json
import sqlite3
import sys
from contextlib import closing
from datetime import date, timedelta
from pathlib import Path


def seconds(db, condition, values=()):
    return db.execute(
        "SELECT coalesce(sum(active_seconds), 0) FROM day_records WHERE " + condition,
        values,
    ).fetchone()[0]


def check_intervals(db, path, expected=None):
    """Intervals must add up to the time of a path, within the slack of the timer."""
    count, total, recent = db.execute(
        "SELECT count(*), sum(seconds), min(start_time > datetime('now', 'localtime', '-3 hours')"
        " AND end_time < datetime('now', 'localtime', '+1 minute'))"
        " FROM interval_records WHERE path = ?",
        (path,),
    ).fetchone()
    active = seconds(db, "path = ?", (path,))
    if not count or not recent or not active / 2 <= total <= active * 2:
        raise SystemExit("The intervals did not match the recorded time")
    if expected is not None and (count, total) != (1, expected):
        raise SystemExit("Away time was not one interval of its length")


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
        today = date.today()
        fixtures = (
            ("UI fixture СЕБЕ", date(2020, 1, 2)),
            ("UI fixture filtered", date(2020, 1, 2)),
            ("UI graph Monday", date(2020, 1, 6)),
            ("UI graph Friday", date(2020, 1, 10)),
            ("UI fixture this day", today),
            ("UI fixture prior day", today - timedelta(days=1)),
        )
        for name, day in fixtures:
            node = db.execute(
                "INSERT INTO nodes (parent, name) "
                "SELECT id, ? FROM nodes WHERE parent IS NULL",
                (name,),
            ).lastrowid
            db.execute(
                "INSERT INTO days VALUES (?, ?, 0, 600, 0, 0, 0, 0, 0)",
                (node, int(day.strftime("%Y%m%d"))),
            )
            db.execute(
                "INSERT INTO intervals VALUES (?, ?, unixepoch(?) + 36000, 600)",
                (int(day.strftime("%Y%m%d")), node, day.isoformat()),
            )
            if name == "UI fixture this day":
                db.execute(
                    "INSERT INTO days VALUES (?, ?, 0, 600, 0, 0, 0, 0, 0)",
                    (node, int((today - timedelta(days=2)).strftime("%Y%m%d"))),
                )


def main():
    action, filename, *args = sys.argv[1:]
    if action == "reports":
        filenames = [filename, *args]
        with Path(filenames[0]).open(encoding="utf-8", newline="") as file:
            paths = list(csv.DictReader(file))
        with Path(filenames[1]).open(encoding="utf-8", newline="") as file:
            tags = list(csv.DictReader(file))
        tree = json.loads(Path(filenames[2]).read_text(encoding="utf-8"))
        if [(row["path"], row["tag"], row["active_seconds"]) for row in paths] != [
            ("UI fixture СЕБЕ", "UI custom tag", "600")
        ]:
            raise SystemExit("Path CSV did not preserve the filtered view")
        if [(row["date"], row["tag"], row["active_seconds"]) for row in tags] != [
            ("2020-01-02", "UI custom tag", "600")
        ]:
            raise SystemExit("Daily tag CSV did not preserve the filtered view")
        nodes = tree["nodes"]
        if (len(nodes) != 2 or nodes[1]["name"] != "UI fixture СЕБЕ"
                or nodes[1]["parent"] != nodes[0]["id"]
                or nodes[1]["days"][0]["active_seconds"] != 600):
            raise SystemExit("JSON did not preserve the filtered tree")
        if "tracking_rules" in tree:
            raise SystemExit("JSON disclosed private tracking rules")
        with Path(filenames[3]).open(encoding="utf-8", newline="") as file:
            timeline = [
                (row["start"], row["end"], row["seconds"], row["path"], row["tag"])
                for row in csv.DictReader(file)
            ]
        if timeline != [
            ("2020-01-02 10:00:00", "2020-01-02 10:10:00", "600", "UI fixture СЕБЕ", "UI custom tag")
        ]:
            raise SystemExit("Timeline CSV did not preserve the filtered interval")
        return
    path = Path(filename)
    with closing(sqlite3.connect(path.as_uri() + "?mode=" + (
        "rw" if action == "seed" else "ro"
    ), uri=True)) as db:
        if action == "seed":
            seed(db)
        elif action == "sample":
            # Check that the sampler kept both the executable and synthetic title.
            print(seconds(db, "path = ?", (args[0],)))
        elif action == "rules":
            process, token = args
            expected = [
                ("rewrite", "^PT UI rewrite .*$", f"PT UI grouped {token}", None),
                ("title", "^PT UI exclude .*$", "", None),
                ("tag-regex", "^PT UI (sample|grouped) ", "", 1),
            ]
            if db.execute(
                "SELECT kind, pattern, replacement, tag FROM tracking_rules ORDER BY position"
            ).fetchall() != expected:
                raise SystemExit("Tracking rules were not saved in the configured order")
            if not seconds(db, "path = ?", (f"{process} - PT UI grouped {token}",)):
                raise SystemExit("The rewritten title was not recorded")
            tags = db.execute(
                "SELECT nodes.tag FROM node_paths JOIN nodes ON nodes.id = node_paths.id "
                "WHERE path IN (?, ?) ORDER BY path",
                (f"{process} - PT UI sample {token}", f"{process} - PT UI grouped {token}"),
            ).fetchall()
            if tags != [(1,), (1,)]:
                raise SystemExit("Auto-tagging did not cover the existing and new nodes")
            if seconds(db, "path IN (?, ?)", (
                f"{process} - PT UI rewrite {token}", f"{process} - PT UI exclude {token}"
            )):
                raise SystemExit("A raw or excluded title was recorded")
            check_intervals(db, f"{process} - PT UI grouped {token}")
        elif action == "away":
            if (seconds(db, "path = ?", ("Away - Commute or Travel",)) != 4900
                    or seconds(db, "path LIKE 'Away - %'") != 4900):
                raise SystemExit("Saved away time differed from the accepted duration")
            check_intervals(db, "Away - Commute or Travel", 4900)
        elif action == "limits":
            name, minutes = args
            if db.execute(
                "SELECT name, daily_limit FROM nodes WHERE daily_limit <> 0"
            ).fetchall() != [(name, int(minutes))]:
                raise SystemExit("The daily limit was not saved with its node")
        elif action == "hidden":
            print(db.execute(
                "SELECT count(*) FROM nodes WHERE hidden AND name = ?", (args[0],)
            ).fetchone()[0])
        elif action == "export":
            # Verify that the export kept the selected row and its time.
            rows = db.execute("SELECT path, active_seconds FROM day_records").fetchall()
            if rows != [("UI fixture СЕБЕ", 600)]:
                raise SystemExit("SQLite export did not contain exactly the filtered 600 seconds")
            rows = db.execute("SELECT path, start_time, end_time FROM interval_records").fetchall()
            if rows != [("UI fixture СЕБЕ", "2020-01-02 10:00:00", "2020-01-02 10:10:00")]:
                raise SystemExit("SQLite export did not keep when the filtered time was spent")
            tag = db.execute(
                "SELECT tags.name FROM day_records JOIN nodes ON nodes.id = day_records.node "
                "JOIN tags ON tags.id = nodes.tag WHERE day_records.path = ?",
                ("UI fixture СЕБЕ",),
            ).fetchone()
            if tag != ("UI custom tag",):
                raise SystemExit("SQLite export did not keep the applied custom tag")
            if db.execute("SELECT COUNT(*) FROM tracking_rules").fetchone() != (0,):
                raise SystemExit("SQLite view export disclosed private tracking rules")
            if db.execute("PRAGMA integrity_check").fetchone() != ("ok",):
                raise SystemExit("SQLite export is damaged")
        elif action in ("range-scale", "range-delete"):
            actual = db.execute(
                "SELECT date, active_seconds FROM day_records WHERE path = ? ORDER BY date",
                ("UI fixture this day",),
            ).fetchall()
            today = date.today()
            expected = [((today - timedelta(days=2)).isoformat(), 600)]
            if action == "range-scale":
                expected.append((today.isoformat(), 300))
            if actual != expected:
                raise SystemExit("Date range edit did not preserve the time outside Today")
            intervals = db.execute(
                "SELECT count(*) FROM interval_records WHERE path = ?", ("UI fixture this day",)
            ).fetchone()
            if intervals != (len(expected) - 1,):
                raise SystemExit("Date range edit did not treat today's interval like its time")
        elif action == "merge":
            # Distinct dates make opening either file twice fail this check.
            query = (
                "SELECT path, sum(active_seconds) FROM day_records "
                "WHERE date = ? GROUP BY path"
            )
            for label, merge_date, filename in zip(
                (".PT", "SQLite"), ("2020-02-03", "2020-03-02"), args, strict=True
            ):
                with closing(sqlite3.connect(Path(filename).as_uri() + "?mode=ro", uri=True)) as source:
                    expected = dict(source.execute(query, (merge_date,)))
                if not expected or dict(db.execute(query, (merge_date,))) != expected:
                    raise SystemExit(f"Saved merge did not match the {label} input")
            if seconds(db, "path = ?", ("UI fixture СЕБЕ",)) != 600:
                raise SystemExit("Merge did not preserve the original fixture")
        else:
            raise SystemExit("Unknown database check")


if __name__ == "__main__":
    main()
