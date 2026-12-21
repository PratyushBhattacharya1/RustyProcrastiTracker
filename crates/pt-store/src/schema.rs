//! The SQLite schema and how a file gets checked and set up.

use pt_core::Tag;
use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior, params};

use crate::Error;

/// `PRAGMA application_id`: the bytes `PTDB`, so tools can tell the file apart from
/// other SQLite databases.
pub const APPLICATION_ID: i64 = 0x5054_4442;

/// `PRAGMA user_version` this crate writes. Bump it with a migration in [`init`] for
/// every schema change.
pub const SCHEMA_VERSION: i64 = 2;

/// Version 2 keeps the tables from version 1 and allows variable tag counts.
///
/// Foreign keys are declared for documentation and `PRAGMA foreign_key_check`, but the
/// store doesn't turn enforcement on: a bug that broke a constraint would then stop
/// the app from saving at all, which loses more than a stray row does. The tree's own
/// invariants (unique sibling names, one record per node and day) are kept in memory,
/// and loading repairs anything that breaks them.
const SCHEMA: &str = "
BEGIN;

-- One row per node. The root is the one row without a parent.
CREATE TABLE nodes (
    id     INTEGER PRIMARY KEY,
    parent INTEGER REFERENCES nodes (id),
    name   TEXT    NOT NULL,
    -- Index into tags; 0 means the node inherits its parent's tag.
    tag    INTEGER NOT NULL DEFAULT 0,
    hidden INTEGER NOT NULL DEFAULT 0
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
    color TEXT NOT NULL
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

PRAGMA application_id = 1347699778;
PRAGMA user_version = 2;

COMMIT;
";

/// Checks that `conn` is a database this crate can use, creating the schema in an
/// empty file, and sets the connection up the way the store expects.
pub fn init(conn: &Connection) -> Result<(), Error> {
    debug_assert_eq!(APPLICATION_ID, 1_347_699_778, "SCHEMA spells it out");
    // The bundled SQLite enforces foreign keys by default; see SCHEMA for why the
    // store doesn't. (Saves also write in an order that only adds up at the end, such
    // as deleting a merged node before re-parenting its children.)
    conn.pragma_update(None, "foreign_keys", false)
        .map_err(not_a_database)?;
    let app_id: i64 = conn
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .map_err(not_a_database)?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if app_id == 0 && version == 0 {
        let objects: i64 =
            conn.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
        if objects != 0 {
            return Err(Error::NotOurs);
        }
        conn.execute_batch(SCHEMA)?;
        return Ok(());
    }
    if app_id != APPLICATION_ID {
        return Err(Error::NotOurs);
    }
    match version {
        1 => migrate_tags(conn),
        SCHEMA_VERSION => Ok(()),
        v if v > SCHEMA_VERSION => Err(Error::NewerSchema(v)),
        _ => Err(Error::NotOurs),
    }
}

/// Version 1 always filled missing slots with its defaults when reading them.
/// Materialize those slots before switching to the new, variable tag count.
fn migrate_tags(conn: &Connection) -> Result<(), Error> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    // The version may have changed while this connection waited for the lock.
    let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    match version {
        SCHEMA_VERSION => return Ok(()),
        v if v > SCHEMA_VERSION => return Err(Error::NewerSchema(v)),
        1 => {}
        _ => return Err(Error::NotOurs),
    }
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
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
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
        1 | SCHEMA_VERSION => Ok(()),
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
        conn.pragma_update(None, "user_version", 1).unwrap();
        migrate_tags(&conn).unwrap();
        conn.execute("INSERT INTO tags VALUES (15, 'custom', '#010203')", [])
            .unwrap();
        conn.execute("INSERT INTO nodes VALUES (1, NULL, '', 15, 0)", [])
            .unwrap();

        migrate_tags(&conn).unwrap();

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
