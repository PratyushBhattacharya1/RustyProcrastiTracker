//! The SQLite schema and how a file gets checked and set up.

use pt_core::Tag;
use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior, params};

use crate::Error;

/// `PRAGMA application_id`: the bytes `PTDB`, so tools can tell the file apart from
/// other SQLite databases.
pub const APPLICATION_ID: i64 = 0x5054_4442;

/// `PRAGMA user_version` this crate writes. Bump it with a migration in [`init`] for
/// every schema change.
pub const SCHEMA_VERSION: i64 = 7;

/// The activity tables. Version 2 allowed variable tag counts.
///
/// Foreign keys are declared for documentation and `PRAGMA foreign_key_check`, but the
/// store doesn't turn enforcement on: a bug that broke a constraint would then stop
/// the app from saving at all, which loses more than a stray row does. The tree's own
/// invariants (unique sibling names, one record per node and day) are kept in memory,
/// and loading repairs anything that breaks them.
const SCHEMA: &str = "
-- One row per node. The root is the one row without a parent.
CREATE TABLE nodes (
    id     INTEGER PRIMARY KEY,
    parent INTEGER REFERENCES nodes (id),
    name   TEXT    NOT NULL,
    -- Index into tags; 0 means the node inherits its parent's tag.
    tag    INTEGER NOT NULL DEFAULT 0,
    hidden INTEGER NOT NULL DEFAULT 0,
    -- Minutes a day before the user is told; 0 is no limit. Since version 7.
    daily_limit INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX nodes_by_parent ON nodes (parent, name);

-- What a node collected on one day.
CREATE TABLE days (
    node              INTEGER NOT NULL REFERENCES nodes (id),
    -- The date as the number YYYYMMDD.
    day               INTEGER NOT NULL,
    -- Minutes after the start of the day of the first sample that day.
    first_minute      INTEGER NOT NULL,
    active_seconds    INTEGER NOT NULL,
    semi_idle_seconds INTEGER NOT NULL,
    keys              INTEGER NOT NULL,
    left_clicks       INTEGER NOT NULL,
    right_clicks      INTEGER NOT NULL,
    scroll_wheel      INTEGER NOT NULL,
    PRIMARY KEY (node, day)
) WITHOUT ROWID;

CREATE TABLE tags (
    id    INTEGER PRIMARY KEY,
    name  TEXT NOT NULL,
    -- #rrggbb
    color TEXT NOT NULL,
    -- As in nodes.
    daily_limit INTEGER NOT NULL DEFAULT 0
);

-- Preferences and view settings, by name (see pt_core::SETTING_NAMES).
CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value INTEGER NOT NULL
) WITHOUT ROWID;

-- Where the file came from: which app created it, what it was imported from.
CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;

-- Every node with its full path, as the C++ app's HTML export spells it.
CREATE VIEW node_paths (id, path, depth) AS
WITH RECURSIVE walk (id, path, depth) AS (
    SELECT id, '', 0 FROM nodes WHERE parent IS NULL
    UNION ALL
    SELECT n.id,
           CASE WHEN w.depth = 0 THEN n.name ELSE w.path || ' - ' || n.name END,
           w.depth + 1
    FROM nodes n JOIN walk w ON n.parent = w.id
)
SELECT id, path, depth FROM walk;

-- Day records with readable dates and paths, for querying by hand.
CREATE VIEW day_records AS
SELECT p.path,
       printf('%04d-%02d-%02d', d.day / 10000, d.day / 100 % 100, d.day % 100) AS date,
       d.first_minute, d.active_seconds, d.semi_idle_seconds,
       d.keys, d.left_clicks, d.right_clicks, d.scroll_wheel,
       d.node
FROM days d JOIN node_paths p ON p.id = d.node;

";

/// Ordered tracking rules, including the tag a version 4 rule assigns.
const RULES_SCHEMA: &str = "
CREATE TABLE tracking_rules (
    position    INTEGER PRIMARY KEY,
    kind        TEXT NOT NULL CHECK (kind IN ('rewrite', 'program', 'title', 'tag-substring', 'tag-regex', 'active-program')),
    pattern     TEXT NOT NULL,
    replacement TEXT NOT NULL DEFAULT '',
    tag         INTEGER REFERENCES tags (id)
);
";

/// When time was spent, since version 6.
const INTERVALS_SCHEMA: &str = "
-- When a node was in front. Each row belongs to the days row with the same node and day.
CREATE TABLE intervals (
    day     INTEGER NOT NULL,
    node    INTEGER NOT NULL REFERENCES nodes (id),
    -- Seconds since 1970-01-01 00:00 on the local wall clock, not UTC. The calendar date
    -- can differ from day: days can start after midnight, and away time can begin on the
    -- day before.
    start   INTEGER NOT NULL,
    seconds INTEGER NOT NULL,
    PRIMARY KEY (day, node, start)
) WITHOUT ROWID;

-- Intervals with readable local times and paths, for querying by hand.
CREATE VIEW interval_records AS
SELECT p.path,
       datetime(i.start, 'unixepoch') AS start_time,
       datetime(i.start + i.seconds, 'unixepoch') AS end_time,
       i.seconds,
       i.day,
       i.node
FROM intervals i JOIN node_paths p ON p.id = i.node;
";

/// The version of a database of ours that [`init`] would upgrade.
pub fn outdated(conn: &Connection) -> Result<Option<i64>, Error> {
    // Take the writer lock, as `init` does. A file that another program is writing to then
    // fails here, and not after each try has copied it.
    let tx =
        Transaction::new_unchecked(conn, TransactionBehavior::Immediate).map_err(not_a_database)?;
    let app_id: i64 = tx
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .map_err(not_a_database)?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if app_id != APPLICATION_ID || !(1..SCHEMA_VERSION).contains(&version) {
        return Ok(None);
    }
    // A read-only file gives out the lock all the same. This write, which is rolled back,
    // is what it refuses.
    tx.pragma_update(None, "user_version", version)?;
    Ok(Some(version))
}

/// Checks that `conn` is a database this crate can use, creating the schema in an
/// empty file, and sets the connection up the way the store expects.
pub fn init(conn: &Connection) -> Result<(), Error> {
    // The bundled SQLite enforces foreign keys by default; see SCHEMA for why the
    // store doesn't.
    conn.pragma_update(None, "foreign_keys", false)
        .map_err(not_a_database)?;
    // Take the writer lock before reading the version. Any concurrent opener then
    // reads the result of the previous migration instead of applying it a second time.
    let tx =
        Transaction::new_unchecked(conn, TransactionBehavior::Immediate).map_err(not_a_database)?;
    let app_id: i64 = tx
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .map_err(not_a_database)?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if app_id == 0 && version == 0 {
        let objects: i64 = tx.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
        if objects != 0 {
            return Err(Error::NotOurs);
        }
        tx.execute_batch(SCHEMA)?;
        tx.pragma_update(None, "application_id", APPLICATION_ID)?;
    } else if app_id != APPLICATION_ID {
        return Err(Error::NotOurs);
    } else {
        match version {
            1 => migrate_tags(&tx)?,
            2..=6 => {}
            SCHEMA_VERSION => return Ok(()),
            v if v > SCHEMA_VERSION => return Err(Error::NewerSchema(v)),
            _ => return Err(Error::NotOurs),
        }
    }
    if matches!(version, 3 | 4) {
        tx.execute_batch("ALTER TABLE tracking_rules RENAME TO previous_rules")?;
    }
    if version < 5 {
        tx.execute_batch(RULES_SCHEMA)?;
    }
    if matches!(version, 3 | 4) {
        let source_tag = if version == 4 { "tag" } else { "NULL" };
        tx.execute_batch(&format!(
            "INSERT INTO tracking_rules (position, kind, pattern, replacement, tag)
             SELECT position, kind, pattern, replacement, {source_tag} FROM previous_rules;
             DROP TABLE previous_rules;"
        ))?;
    }
    if version < 6 {
        tx.execute_batch(INTERVALS_SCHEMA)?;
    }
    if version != 0 {
        tx.execute_batch(
            "ALTER TABLE nodes ADD COLUMN daily_limit INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE tags ADD COLUMN daily_limit INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

/// Version 1 always filled missing slots with its defaults when reading them.
/// Materialize those slots inside the migration transaction.
fn migrate_tags(tx: &Transaction<'_>) -> Result<(), Error> {
    for (index, tag) in Tag::defaults().into_iter().enumerate() {
        tx.execute(
            "INSERT OR IGNORE INTO tags (id, name, color) VALUES (?1, ?2, ?3)",
            params![index as i64, tag.name, tag.color.to_string()],
        )?;
    }
    tx.execute(
        "DELETE FROM tags WHERE id < 0 OR id >= ?1",
        [pt_legacy::MAX_TAGS as i64],
    )?;
    tx.execute(
        "UPDATE nodes SET tag = 0 WHERE tag < 0 OR tag >= ?1",
        [pt_legacy::MAX_TAGS as i64],
    )?;
    Ok(())
}

/// Whether the file is of a version that has intervals.
pub fn has_intervals(conn: &Connection) -> Result<bool, Error> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    Ok(version >= 6)
}

/// What to select for a node's or tag's daily limit, which older versions don't have.
pub fn limit_column(conn: &Connection) -> Result<&'static str, Error> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    Ok(if version >= 7 { "daily_limit" } else { "0" })
}

/// Checks that `conn` is a database this crate can read, without writing anything to
/// it: unlike [`init`], an empty file isn't set up but refused.
pub fn check(conn: &Connection) -> Result<(), Error> {
    let app_id: i64 = conn
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .map_err(not_a_database)?;
    if app_id != APPLICATION_ID {
        return Err(Error::NotOurs);
    }
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    match version {
        1..=SCHEMA_VERSION => Ok(()),
        v if v > SCHEMA_VERSION => Err(Error::NewerSchema(v)),
        _ => Err(Error::NotOurs),
    }
}

/// A file that isn't SQLite at all fails on its first read.
fn not_a_database(e: rusqlite::Error) -> Error {
    match e.sqlite_error_code() {
        Some(ErrorCode::NotADatabase) => Error::NotOurs,
        _ => Error::Sqlite(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delayed_migrator_leaves_custom_tags_alone() {
        let conn = Connection::open_in_memory().unwrap();
        init(&conn).unwrap();
        conn.execute_batch(
            "DROP TABLE tracking_rules; DROP VIEW interval_records; DROP TABLE intervals;
             ALTER TABLE nodes DROP COLUMN daily_limit;
             ALTER TABLE tags DROP COLUMN daily_limit;",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        init(&conn).unwrap();
        conn.execute("INSERT INTO tags VALUES (15, 'custom', '#010203', 0)", [])
            .unwrap();
        conn.execute("INSERT INTO nodes VALUES (1, NULL, '', 15, 0, 0)", [])
            .unwrap();

        init(&conn).unwrap();

        let custom: String = conn
            .query_row("SELECT name FROM tags WHERE id = 15", [], |r| r.get(0))
            .unwrap();
        let tag: i64 = conn
            .query_row("SELECT tag FROM nodes WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(custom, "custom");
        assert_eq!(tag, 15);
    }
}
