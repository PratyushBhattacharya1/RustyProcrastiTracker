# Read or export your activity data

On Windows, the app stores its data in `%APPDATA%\procrastitrackerdbs\db.sqlite`
unless `PT_DATA_DIR` points to another folder. An imported C++ `db.PT` is left in
place. SQLite tools can read the current database directly in read-only mode.
If you copy a running database, use a SQLite backup tool or close the app first.
The `db.sqlite-wal` file can hold changes that have yet to reach the main file.

The application ID is `0x50544442` (`PTDB`). `PRAGMA user_version` reports the
storage schema version. The current version is 5.

| Table or view | Contents |
| --- | --- |
| `nodes` | One node per row. `id` is its persistent identifier. `parent` points to another node, or is NULL for the root. `name` is the local name and `hidden` is a flag. `tag = 0` inherits the nearest assigned ancestor tag. |
| `days` | One row per node and date, keyed by `(node, day)`. `day` is the integer YYYYMMDD. `first_minute` counts from the configured start of the tracking day. Activity, semi-idle time, key presses, left and right clicks, and wheel notches are stored separately. |
| `tags` | Tag slots, display names, and RGB colors in `#rrggbb` format. Slot 0 supplies the fallback label. |
| `settings` | Numeric preferences keyed by name. Booleans are 0 or 1. |
| `tracking_rules` | Private rules in `position` order. Each row has a kind and pattern. Rewrites also have a replacement. Auto-tag rules refer to a tag slot. |
| `meta` | Text keys that describe the file's creation or import. |
| `node_paths` | Each node ID, its display path joined with ` - `, and its depth from the root. |
| `day_records` | The day rows joined with their readable ISO dates and paths. |

This query lists time and key presses by date. Time belongs to the node where it
was recorded, so summing each day row once avoids counting parent totals again.

```sql
SELECT date, SUM(active_seconds), SUM(keys)
FROM day_records
GROUP BY date
ORDER BY date;
```

## Reports from the tray

The three data export commands use the date, text, program, tag, and hidden-branch
filters in the last Statistics view. Collapsed branches are still included.

- **Export Paths as CSV** writes one row per recorded path with own time and input
  counts. `node_id` distinguishes paths whose display text happens to match.
- **Export Tags by Day as CSV** writes one row per tracked date and effective tag,
  with active seconds. Tag inheritance matches Statistics.
- **Export Activity as JSON** writes UTF-8 JSON with `version`, `tags`, and `nodes`.
  Each node has its ID, parent ID, name, explicit and effective tag IDs, hidden flag,
  and selected day records. The root's parent is null. Nodes appear with parents
  first. The referenced tags include their IDs, names, and colors. JSON version 1
  is independent of the SQLite schema version.

CSV files are UTF-8 and quote text where needed. Text that could be read as a
spreadsheet formula is prefixed with an apostrophe. Use JSON when you need exact
unmodified titles or tag names. [OWASP on CSV formula handling](https://owasp.org/www-community/attacks/CSV_Injection)

## Reports from pt-db

```text
pt-db export-csv db.sqlite activity.csv --from 2026-01-01 --through 2026-01-31
pt-db export-tags-csv db.sqlite tags.csv --include-tag Work
pt-db export-json db.sqlite activity.json --exclude-hidden
```

The commands also read `.PT` input and refuse to overwrite an output file. With
no flags they use all dates and tags. Dates are inclusive. `--text` searches names
as the Statistics text filter does. `--program` takes an exact top-level name.
Repeat `--include-tag` and `--exclude-tag` to match several exact tag names.
Exclusion takes precedence. `--exclude-hidden` omits hidden branches and their time.