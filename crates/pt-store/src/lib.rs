//! ProcrastiTracker's storage: a SQLite file holding a [`pt_core::Database`], plus
//! import from and export to the C++ app's `.PT` files.
//!
//! The app keeps the whole database in memory, as the C++ app does, and saves by
//! writing only what changed since the last save ([`pt_core::Changes`]), in one
//! transaction. The file uses SQLite's write-ahead log, so a crash or power cut at any
//! point leaves the last completed save intact.
//!
//! [`open_or_import`] is how the app starts: it opens `db.sqlite`, or creates it from
//! the C++ app's `db.PT` in the same folder the first time (leaving `db.PT` alone), or
//! starts empty. [`backup`] keeps a copy of the database for each day the app runs, and
//! restores one. [`files`] reads other databases to merge in and writes exports.
//!
//! The schema is in [`schema`]. Besides the tables the app reads, it has three views for
//! querying by hand: `node_paths`, `day_records` and `interval_records`.

pub mod backup;
pub mod files;
pub mod legacy;
pub mod schema;

use std::fmt;
use std::fs;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::Duration;

use pt_core::rules::{Field, Rule, TagMatch};
use pt_core::{
    BuildReport, CullStats, Database, Date, Day, Interval, Rgb, Settings, Span, Tag, Tree,
    TreeBuilder,
};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};

pub use files::{export_database, export_report, is_legacy_name, read_database};
pub use legacy::{ExportReport, ImportReport, export_legacy, import_legacy};

/// The database file the app keeps in its data folder.
pub const DB_FILE: &str = "db.sqlite";
/// The C++ app's database, imported from the same folder on first run.
pub const LEGACY_FILE: &str = "db.PT";

/// What can go wrong with a store.
#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
    /// A `.PT` file that couldn't be read.
    Legacy(pt_legacy::ReadError),
    /// The file isn't a ProcrastiTracker database (another SQLite database, or not
    /// SQLite at all).
    NotOurs,
    /// The file was written by a newer version, with this schema version.
    NewerSchema(i64),
    /// Refused to overwrite this file.
    Exists(PathBuf),
    /// A row holds something no version of this crate writes.
    Corrupt(String),
    /// SQLite's write-ahead log for the database is there, but the database isn't. It
    /// may hold the latest changes, and a new database next to it would make SQLite
    /// delete or replay it, so nothing is created until it is moved away.
    OrphanedLog(PathBuf),
    /// The database is of an older version, and copying it before the upgrade failed.
    KeepingOld(Box<Error>),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Sqlite(e) => write!(f, "database error: {e}"),
            Error::Io(e) => write!(f, "{e}"),
            Error::Legacy(e) => write!(f, "reading the .PT database: {e}"),
            Error::NotOurs => f.write_str("not a ProcrastiTracker database"),
            Error::NewerSchema(v) => write!(
                f,
                "the database was written by a newer ProcrastiTracker (schema version {v}, \
                 this one knows up to {})",
                schema::SCHEMA_VERSION
            ),
            Error::Exists(p) => write!(f, "{} already exists", p.display()),
            Error::Corrupt(what) => write!(f, "the database is damaged: {what}"),
            Error::OrphanedLog(p) => write!(
                f,
                "{} is there without the database it belongs to",
                p.display()
            ),
            Error::KeepingOld(e) => write!(
                f,
                "this version has to upgrade the database, but couldn't keep a copy of the \
                 old one first: {e}"
            ),
        }
    }
}

impl Error {
    /// Whether the file is damaged, or isn't a database at all, so that restoring a
    /// backup is the way out. A full disk or a file another program has locked is not.
    pub fn is_damage(&self) -> bool {
        match self {
            Error::Corrupt(_) | Error::NotOurs | Error::OrphanedLog(_) => true,
            Error::Sqlite(e) => matches!(
                e.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
            ),
            // The copy reads the whole file, so it is what finds the damage in an old one.
            Error::KeepingOld(e) => e.is_damage(),
            _ => false,
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Sqlite(e) => Some(e),
            Error::Io(e) => Some(e),
            Error::Legacy(e) => Some(e),
            Error::KeepingOld(e) => Some(e),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        Error::Sqlite(e)
    }
}

/// A column holding the wrong type, such as a name that isn't text.
impl From<rusqlite::types::FromSqlError> for Error {
    fn from(e: rusqlite::types::FromSqlError) -> Error {
        Error::Corrupt(e.to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error::Io(e)
    }
}

impl From<pt_legacy::ReadError> for Error {
    fn from(e: pt_legacy::ReadError) -> Error {
        Error::Legacy(e)
    }
}

/// What [`Store::load`] found that it had to work around.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoadReport {
    /// Repairs to the tree, which the next save writes back.
    pub repairs: BuildReport,
    /// Day records with a date that isn't a real day. They were left out.
    pub bad_dates: usize,
    /// Node tags with missing or renumbered slots.
    pub bad_tags: usize,
}

impl LoadReport {
    pub fn is_clean(&self) -> bool {
        self.repairs.is_clean() && self.bad_dates == 0 && self.bad_tags == 0
    }
}

/// What a save wrote.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SaveStats {
    pub nodes_written: usize,
    pub nodes_deleted: usize,
    pub days_written: usize,
    pub days_deleted: usize,
    pub intervals_written: usize,
    pub settings_written: bool,
}

/// An open database file.
pub struct Store {
    conn: Connection,
    /// The settings as last saved or loaded; `None` until then, or if the file lacked
    /// some, so the next save writes them all.
    saved_settings: Option<Settings>,
}

impl Store {
    /// Opens a database file, creating an empty one if there is none.
    ///
    /// One that an earlier version of this crate wrote is upgraded in place, which that
    /// version can't open afterwards. A copy of it as it was stays beside it, named after
    /// its version: `db_BEFORE_UPGRADE_1.sqlite` for version 1 of `db.sqlite`.
    pub fn open(path: &Path) -> Result<Store, Error> {
        // NO_MUTEX: a rusqlite connection is only ever used by one thread at a time, so
        // SQLite's per-call locking would only cost time (it doubles load times).
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_secs(5))?;
        if let Some(version) = schema::outdated(&conn)? {
            backup::keep_old_version(&conn, path, version)
                .map_err(|e| Error::KeepingOld(Box::new(e)))?;
        }
        schema::init(&conn)?;
        // WAL: saves don't block readers, and a crash mid-save rolls back cleanly.
        // NORMAL sync is safe with WAL; at worst a power cut loses the last save.
        let mode: String =
            conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(Error::Corrupt(format!(
                "can't use the write-ahead log (got {mode})"
            )));
        }
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Ok(Store {
            conn,
            saved_settings: None,
        })
    }

    /// Writes `db` to a new file at `path`, which must not exist yet. The file only
    /// appears once it is complete, so a crash half way leaves nothing behind (except a
    /// `.tmp` file, which the next attempt replaces).
    ///
    /// Clears the tree's changes: everything in it is saved.
    pub fn create(path: &Path, db: &mut Database) -> Result<Store, Error> {
        if path.try_exists()? {
            return Err(Error::Exists(path.to_owned()));
        }
        let tmp = with_suffix(path, ".tmp");
        remove_with_sidecars(&tmp)?;
        {
            let mut conn = Connection::open(&tmp)?;
            schema::init(&conn)?;
            // Nothing in the temporary file matters until it is complete.
            conn.pragma_update(None, "synchronous", "OFF")?;
            let tx = conn.transaction()?;
            let mut stats = SaveStats::default();
            write_everything(&tx, &db.tree, &mut stats)?;
            write_intervals(&tx, &db.tree, true, &mut stats)?;
            write_settings(&tx, &db.settings)?;
            tx.execute(
                "INSERT INTO meta (key, value) VALUES ('created_by', ?1)",
                [concat!("pt-store ", env!("CARGO_PKG_VERSION"))],
            )?;
            tx.commit()?;
        }
        // Flushing needs write access on Windows.
        fs::OpenOptions::new().write(true).open(&tmp)?.sync_all()?;
        // Stale log files from an earlier file of this name would confuse SQLite. They
        // only belong to no one while that file is still missing.
        if path.try_exists()? {
            return Err(Error::Exists(path.to_owned()));
        }
        remove_suffixed(path, &["-journal", "-wal", "-shm"])?;
        // Linking fails if the file appeared in the meantime, where renaming would
        // replace it.
        match fs::hard_link(&tmp, path) {
            Ok(()) => {
                // A leftover link is harmless: the next create removes it first.
                let _ = fs::remove_file(&tmp);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(Error::Exists(path.to_owned()));
            }
            // Some filesystems (FAT, some network shares) have no hard links.
            Err(_) => {
                if path.try_exists()? {
                    return Err(Error::Exists(path.to_owned()));
                }
                fs::rename(&tmp, path)?;
            }
        }
        db.tree.clear_changes();
        let mut store = Store::open(path)?;
        store.saved_settings = Some(db.settings.clone());
        Ok(store)
    }

    /// Reads the whole database.
    pub fn load(&mut self) -> Result<(Database, LoadReport), Error> {
        // Holding the write lock while reading keeps anyone else from committing, so
        // the helper connections reading day records alongside this one all see the
        // same state it does.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (db, report, complete) = load_all(&tx, None)?;
        tx.rollback()?;
        self.saved_settings = complete.then(|| db.settings.clone());
        Ok((db, report))
    }

    /// Writes what changed since the last save or load, in one transaction, and clears
    /// the tree's changes once it is committed. If anything fails nothing is written,
    /// and the changes stay for the next try.
    pub fn save(&mut self, db: &mut Database) -> Result<SaveStats, Error> {
        let changes = db.tree.changes();
        let settings_changed = self.saved_settings.as_ref() != Some(&db.settings);
        let mut stats = SaveStats::default();
        if !self.has_unsaved(db) {
            return Ok(stats);
        }
        let tx = self.conn.transaction()?;
        if changes.everything() {
            write_everything(&tx, &db.tree, &mut stats)?;
        } else {
            write_changes(&tx, &db.tree, &mut stats)?;
        }
        write_intervals(&tx, &db.tree, changes.everything(), &mut stats)?;
        if settings_changed {
            write_settings(&tx, &db.settings)?;
            stats.settings_written = true;
        }
        tx.commit()?;
        db.tree.clear_changes();
        self.saved_settings = Some(db.settings.clone());
        Ok(stats)
    }

    /// Whether `db` holds anything [`Store::save`] would write: changes to the tree, or
    /// settings that differ from the saved ones.
    pub fn has_unsaved(&self, db: &Database) -> bool {
        !db.tree.changes().is_empty() || self.saved_settings.as_ref() != Some(&db.settings)
    }

    /// Writes a consistent copy of the database to `path`, which must not exist yet.
    /// Safe to run while the app keeps saving.
    pub fn backup_to(&self, path: &Path) -> Result<(), Error> {
        if path.exists() {
            return Err(Error::Exists(path.to_owned()));
        }
        backup::copy_database(&self.conn, path)
    }

    /// When time was spent on `days`: the saved intervals and `tree`'s unsaved ones, as
    /// the tree's edits have left them, in order of their start. `tree` must be the one
    /// this store saves.
    pub fn intervals(
        &self,
        tree: &Tree,
        days: &RangeInclusive<Date>,
    ) -> Result<Vec<Interval>, Error> {
        let saved = read_intervals(&self.conn, days)?;
        Ok(tree.changes().current_intervals(tree, saved, days))
    }

    /// Records where the file came from, for anyone reading it later.
    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), Error> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    /// The SQLite connection, for tools and tests.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }
}

/// Day records past this span of node keys are read by several threads at once.
/// Below it one thread is faster: on Windows the first query of a second connection
/// to a file takes about 20 ms, which reading a few years of records in one go beats.
const PARALLEL_KEY_SPAN: i64 = 16_384;
/// Most threads reading day records. Past four the gain is small.
const MAX_READERS: usize = 4;

/// Reads everything [`Store::load`] returns, plus whether the file had every setting.
///
/// `uri` is the URI `conn` was opened with, if it was, so that the helper connections
/// open the file the same way ([`files::read_database`] opens one as immutable, which
/// leaves nothing beside it). Otherwise they open the file `conn` has open by name.
fn load_all(conn: &Connection, uri: Option<&str>) -> Result<(Database, LoadReport, bool), Error> {
    let mut report = LoadReport::default();
    let (settings, slots, complete) = load_settings(conn)?;
    let limit_column = schema::limit_column(conn)?;
    let root = conn
        .query_row(
            &format!(
                "SELECT id, name, tag, hidden, {limit_column}
                 FROM nodes WHERE parent IS NULL ORDER BY id LIMIT 1"
            ),
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?;
    let (mut builder, root_id) = match root {
        Some((root_id, root_name, root_tag, root_hidden, root_limit)) => {
            let mut builder = TreeBuilder::new(key(root_id)?, &root_name, false);
            builder.root_flags(tag(root_tag), root_hidden != 0);
            builder.daily_limit(key(root_id)?, daily_limit(root_limit));
            (builder, Some(root_id))
        }
        None => {
            let any_nodes: bool =
                conn.query_row("SELECT EXISTS (SELECT 1 FROM nodes)", [], |r| r.get(0))?;
            if !any_nodes {
                // A file with no nodes yet holds an empty tree.
                let db = Database {
                    settings,
                    tree: Tree::new(),
                };
                return Ok((db, report, complete));
            }
            // The root row is gone but its nodes aren't: they get a new root.
            (TreeBuilder::without_root(), None)
        }
    };

    // Day records are most of the work, so helper connections read them, a range of
    // node keys each, while this one reads the nodes. An in-memory database has no
    // file to open again, so it reads everything here.
    let source = match uri {
        Some(uri) => Some((uri, OpenFlags::SQLITE_OPEN_URI)),
        None => conn
            .path()
            .filter(|p| !p.is_empty())
            .map(|p| (p, OpenFlags::empty())),
    };
    let readers = if source.is_some() {
        std::thread::available_parallelism().map_or(1, |n| n.get().min(MAX_READERS))
    } else {
        1
    };
    let ranges = day_ranges(conn, readers)?;
    let days: Vec<DayRows> = std::thread::scope(|s| -> Result<_, Error> {
        let helpers: Vec<_> = match source {
            Some((name, flags)) if ranges.len() > 1 => ranges
                .iter()
                .map(|&range| s.spawn(move || read_days(&open_reader(name, flags)?, range)))
                .collect(),
            _ => Vec::new(),
        };
        read_nodes(conn, root_id, &mut builder)?;
        if helpers.is_empty() {
            return ranges.iter().map(|&range| read_days(conn, range)).collect();
        }
        helpers
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    })?;
    for rows in days {
        report.bad_dates += rows.bad_dates;
        for (key, days) in rows.nodes {
            builder.days(key, days);
        }
    }

    let (mut tree, repairs) = builder.build();
    report.repairs = repairs;
    let contiguous = slots.iter().copied().eq(0..slots.len());
    tree.remap_tags(|tag| {
        let mapped = if contiguous {
            if tag < slots.len() { tag } else { 0 }
        } else {
            slots.binary_search(&tag).unwrap_or(0)
        };
        report.bad_tags += usize::from(tag != mapped);
        mapped
    });
    Ok((Database { settings, tree }, report, complete))
}

/// A stored daily limit, brought into range.
fn daily_limit(raw: i64) -> u16 {
    raw.clamp(0, pt_core::limits::MAX_DAILY_LIMIT.into()) as u16
}

fn read_nodes(
    conn: &Connection,
    root_id: Option<i64>,
    builder: &mut TreeBuilder,
) -> Result<(), Error> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id, parent, name, tag, hidden, {} FROM nodes",
        schema::limit_column(conn)?
    ))?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        if Some(id) == root_id {
            continue;
        }
        // A parent id out of range can't be any node's, so the node is an orphan.
        let parent = r
            .get::<_, Option<i64>>(1)?
            .and_then(|p| u32::try_from(p).ok());
        let name = r.get_ref(2)?.as_str()?;
        builder.node(
            key(id)?,
            parent,
            name,
            tag(r.get(3)?),
            r.get::<_, i64>(4)? != 0,
        );
        let limit = daily_limit(r.get(5)?);
        if limit != 0 {
            builder.daily_limit(key(id)?, limit);
        }
    }
    Ok(())
}

/// Splits the node keys that have day records into up to `parts` ranges of equal
/// span. Keys are handed out in order, so the ranges hold similar numbers of records.
fn day_ranges(conn: &Connection, parts: usize) -> Result<Vec<(i64, i64)>, Error> {
    // Separate subqueries: SQLite finds a lone min() or max() in the primary key, but
    // scans the whole table for both in one query.
    let (lo, hi): (Option<i64>, Option<i64>) = conn.query_row(
        "SELECT (SELECT min(node) FROM days), (SELECT max(node) FROM days)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let (Some(lo), Some(hi)) = (lo, hi) else {
        return Ok(Vec::new());
    };
    let parts = if i128::from(hi) - i128::from(lo) < i128::from(PARALLEL_KEY_SPAN) {
        1
    } else {
        parts
    };
    Ok(split_keys(lo, hi, parts))
}

/// Splits `lo..=hi` into `parts` contiguous ranges of near equal span (fewer if the
/// span is smaller than `parts`).
fn split_keys(lo: i64, hi: i64, parts: usize) -> Vec<(i64, i64)> {
    let span = i128::from(hi) - i128::from(lo) + 1;
    let parts = i128::try_from(parts.max(1)).unwrap_or(1).min(span.max(1));
    // Range i starts at bound(i). Only bound(parts) = hi + 1 can fall outside i64, and
    // it only ever appears less one.
    let bound = |i: i128| i128::from(lo) + span * i / parts;
    (0..parts)
        .map(|i| (bound(i) as i64, (bound(i + 1) - 1) as i64))
        .collect()
}

/// A connection for reading day records alongside the main one: `name` is a file name,
/// or a URI with [`OpenFlags::SQLITE_OPEN_URI`] in `flags`.
fn open_reader(name: &str, flags: OpenFlags) -> Result<Connection, Error> {
    let conn = Connection::open_with_flags(
        name,
        flags | OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(5))?;
    Ok(conn)
}

/// Day records for a range of node keys, grouped by node.
#[derive(Default)]
struct DayRows {
    nodes: Vec<(u32, Vec<Day>)>,
    bad_dates: usize,
}

fn read_days(conn: &Connection, (first, last): (i64, i64)) -> Result<DayRows, Error> {
    let mut stmt = conn.prepare(
        "SELECT node, day, first_minute, active_seconds, semi_idle_seconds,
                keys, left_clicks, right_clicks, scroll_wheel
         FROM days WHERE node BETWEEN ?1 AND ?2 ORDER BY node, day",
    )?;
    let mut rows = stmt.query([first, last])?;
    let mut out = DayRows::default();
    // One node's days at a time, so that its own list is allocated once at its exact
    // size. Growing a list per node leaves megabytes unused in a big database.
    let mut days: Vec<Day> = Vec::new();
    let mut current = None;
    while let Some(r) = rows.next()? {
        let node = key(r.get(0)?)?;
        let Some(date) = u32::try_from(r.get::<_, i64>(1)?)
            .ok()
            .and_then(Date::from_yyyymmdd)
        else {
            out.bad_dates += 1;
            continue;
        };
        let count = |i: usize| -> rusqlite::Result<u32> { Ok(clamp_u32(r.get(i)?)) };
        let day = Day {
            date,
            first_minute: u16::try_from(r.get::<_, i64>(2)?.max(0)).unwrap_or(u16::MAX),
            active_seconds: count(3)?,
            semi_idle_seconds: count(4)?,
            keys: count(5)?,
            left_clicks: count(6)?,
            right_clicks: count(7)?,
            scroll_wheel: count(8)?,
        };
        if let Some(done) = current.replace(node).filter(|&k| k != node) {
            out.nodes.push((done, days.as_slice().into()));
            days.clear();
        }
        days.push(day);
    }
    if let Some(last) = current {
        out.nodes.push((last, days.as_slice().into()));
    }
    Ok(out)
}

/// The intervals of `days` by node key. Rows that make no sense are left out.
fn read_intervals(
    conn: &Connection,
    days: &RangeInclusive<Date>,
) -> Result<Vec<(u32, Date, Span)>, Error> {
    let mut stmt = conn
        .prepare("SELECT day, node, start, seconds FROM intervals WHERE day BETWEEN ?1 AND ?2")?;
    let mut rows = stmt.query([days.start().to_yyyymmdd(), days.end().to_yyyymmdd()])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let day = u32::try_from(r.get::<_, i64>(0)?)
            .ok()
            .and_then(Date::from_yyyymmdd);
        let (Some(day), Ok(key)) = (day, u32::try_from(r.get::<_, i64>(1)?)) else {
            continue;
        };
        let span = Span {
            start: r.get(2)?,
            seconds: clamp_u32(r.get(3)?),
        };
        out.push((key, day, span));
    }
    Ok(out)
}

fn load_settings(conn: &Connection) -> Result<(Settings, Vec<usize>, bool), Error> {
    let mut settings = Settings::default();
    let mut found = 0;
    let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        if settings.set_value(r.get_ref(0)?.as_str()?, clamp_u32(r.get(1)?)) {
            found += 1;
        }
    }
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let old = version == 1;
    let mut tags = vec![settings.tags[0].clone()];
    let mut slots = vec![0];
    let mut complete = found == pt_core::SETTING_NAMES.len();
    let mut saw_zero = false;
    let mut stmt = conn.prepare(&format!(
        "SELECT id, name, color, {} FROM tags ORDER BY id",
        schema::limit_column(conn)?
    ))?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let Ok(id) = usize::try_from(r.get::<_, i64>(0)?) else {
            complete = false;
            continue;
        };
        if old {
            // A read-only v1 source still uses its fifteen default slots.
            if let Some(tag) = settings.tags.get_mut(id) {
                tag.name = r.get(1)?;
                if let Ok(color) = r.get_ref(2)?.as_str()?.parse::<Rgb>() {
                    tag.color = color;
                }
            }
            continue;
        }
        let color = r.get_ref(2)?.as_str()?.parse::<Rgb>().unwrap_or_else(|_| {
            complete = false;
            settings.tags.get(id).unwrap_or(&settings.tags[0]).color
        });
        let tag = Tag {
            name: r.get(1)?,
            color,
            daily_limit: daily_limit(r.get(3)?),
        };
        if id == 0 {
            tags[0] = tag;
            saw_zero = true;
        } else {
            complete &= id == tags.len();
            tags.push(tag);
            slots.push(id);
        }
    }
    if old {
        slots = (0..settings.tags.len()).collect();
    } else if saw_zero || tags.len() > 1 {
        settings.tags = tags;
    }
    if version >= 3 {
        let query = if version == 3 {
            "SELECT kind, pattern, replacement, NULL FROM tracking_rules ORDER BY position"
        } else {
            "SELECT kind, pattern, replacement, tag FROM tracking_rules ORDER BY position"
        };
        let mut rules = conn.prepare(query)?;
        let mut rows = rules.query([])?;
        while let Some(row) = rows.next()? {
            let pattern = row.get(1)?;
            let kind = row.get_ref(0)?.as_str()?;
            let rule = match kind {
                "rewrite" => Rule::Rewrite {
                    pattern,
                    replacement: row.get(2)?,
                },
                "program" => Rule::Exclude {
                    pattern,
                    field: Field::Program,
                },
                "title" => Rule::Exclude {
                    pattern,
                    field: Field::Title,
                },
                "active-program" => Rule::ActiveProgram { pattern },
                "tag-substring" | "tag-regex" => {
                    let raw: Option<i64> = row.get(3)?;
                    let slot = raw
                        .and_then(|value| usize::try_from(value).ok())
                        .and_then(|value| slots.binary_search(&value).ok());
                    let Some(slot) = slot.filter(|&slot| slot != 0) else {
                        complete = false;
                        continue;
                    };
                    let mode = if kind == "tag-substring" {
                        TagMatch::Substring
                    } else {
                        TagMatch::Regex
                    };
                    Rule::Tag {
                        mode,
                        pattern,
                        slot,
                    }
                }
                kind => return Err(Error::Corrupt(format!("unknown tracking rule: {kind}"))),
            };
            settings.rules.push(rule);
        }
    }
    Ok((settings, slots, complete && (old || saw_zero)))
}

const INSERT_NODE: &str = "INSERT INTO nodes (id, parent, name, tag, hidden, daily_limit)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
const UPSERT_NODE: &str = "INSERT INTO nodes (id, parent, name, tag, hidden, daily_limit)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6)
    ON CONFLICT (id) DO UPDATE SET parent = excluded.parent, name = excluded.name,
        tag = excluded.tag, hidden = excluded.hidden, daily_limit = excluded.daily_limit";
const INSERT_DAY: &str = "INSERT INTO days (node, day, first_minute, active_seconds,
        semi_idle_seconds, keys, left_clicks, right_clicks, scroll_wheel)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";
const UPSERT_DAY: &str = "INSERT INTO days (node, day, first_minute, active_seconds,
        semi_idle_seconds, keys, left_clicks, right_clicks, scroll_wheel)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
    ON CONFLICT (node, day) DO UPDATE SET first_minute = excluded.first_minute,
        active_seconds = excluded.active_seconds, semi_idle_seconds = excluded.semi_idle_seconds,
        keys = excluded.keys, left_clicks = excluded.left_clicks,
        right_clicks = excluded.right_clicks, scroll_wheel = excluded.scroll_wheel";

fn write_node(
    stmt: &mut rusqlite::CachedStatement<'_>,
    tree: &Tree,
    id: pt_core::NodeId,
) -> rusqlite::Result<()> {
    let node = tree.node(id);
    let parent = node.parent().map(|p| tree.node(p).key());
    stmt.execute(params![
        node.key(),
        parent,
        node.name(),
        i64::try_from(node.tag())
            .map_err(|err| rusqlite::Error::ToSqlConversionFailure(Box::new(err)))?,
        node.is_hidden(),
        node.daily_limit()
    ])?;
    Ok(())
}

fn write_day(stmt: &mut rusqlite::CachedStatement<'_>, key: u32, d: &Day) -> rusqlite::Result<()> {
    stmt.execute(params![
        key,
        d.date.to_yyyymmdd(),
        d.first_minute,
        d.active_seconds,
        d.semi_idle_seconds,
        d.keys,
        d.left_clicks,
        d.right_clicks,
        d.scroll_wheel,
    ])?;
    Ok(())
}

/// Brings the intervals up to date: first what happened to the saved ones, then those
/// that are new or longer. `replaced` says that the nodes were just written anew, which
/// can leave intervals without theirs.
fn write_intervals(
    tx: &Transaction<'_>,
    tree: &Tree,
    replaced: bool,
    stats: &mut SaveStats,
) -> rusqlite::Result<()> {
    let changes = tree.changes();
    {
        // Two nodes can only have intervals with the same start if the clock went back;
        // then the one that moves replaces the other.
        let mut moved = tx.prepare_cached(
            "UPDATE OR REPLACE intervals SET node = ?3 WHERE day = ?1 AND node = ?2",
        )?;
        let mut deleted =
            tx.prepare_cached("DELETE FROM intervals WHERE day = ?1 AND node = ?2")?;
        for edit in changes.interval_edits() {
            let day = edit.day.to_yyyymmdd();
            match edit.to {
                Some(to) => moved.execute(params![day, edit.node, to])?,
                None => deleted.execute(params![day, edit.node])?,
            };
        }
    }
    if replaced {
        tx.execute(
            "DELETE FROM intervals WHERE node NOT IN (SELECT id FROM nodes)",
            [],
        )?;
    }
    let mut stmt = tx.prepare_cached(
        "INSERT INTO intervals (day, node, start, seconds) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (day, node, start) DO UPDATE SET seconds = excluded.seconds",
    )?;
    for Interval { node, day, span } in changes.intervals() {
        stmt.execute(params![
            day.to_yyyymmdd(),
            tree.node(node).key(),
            span.start,
            span.seconds
        ])?;
        stats.intervals_written += 1;
    }
    Ok(())
}

/// Replaces every node and day row with the tree's.
fn write_everything(
    tx: &Transaction<'_>,
    tree: &Tree,
    stats: &mut SaveStats,
) -> rusqlite::Result<()> {
    stats.days_deleted += tx.execute("DELETE FROM days", [])?;
    stats.nodes_deleted += tx.execute("DELETE FROM nodes", [])?;
    let mut node_stmt = tx.prepare_cached(INSERT_NODE)?;
    let mut day_stmt = tx.prepare_cached(INSERT_DAY)?;
    for id in tree.ids() {
        write_node(&mut node_stmt, tree, id)?;
        stats.nodes_written += 1;
        let node = tree.node(id);
        for d in node.days() {
            write_day(&mut day_stmt, node.key(), d)?;
        }
        stats.days_written += node.days().len();
    }
    Ok(())
}

/// Writes just the tree's changes.
fn write_changes(tx: &Transaction<'_>, tree: &Tree, stats: &mut SaveStats) -> rusqlite::Result<()> {
    let changes = tree.changes();
    {
        let mut days = tx.prepare_cached("DELETE FROM days WHERE node = ?1")?;
        let mut nodes = tx.prepare_cached("DELETE FROM nodes WHERE id = ?1")?;
        for key in changes.removed_nodes() {
            stats.days_deleted += days.execute([key])?;
            stats.nodes_deleted += nodes.execute([key])?;
        }
    }
    {
        let mut stmt = tx.prepare_cached("DELETE FROM days WHERE node = ?1 AND day = ?2")?;
        for (id, date) in changes.removed_days() {
            stats.days_deleted += stmt.execute(params![tree.node(id).key(), date.to_yyyymmdd()])?;
        }
    }
    {
        let mut stmt = tx.prepare_cached(UPSERT_NODE)?;
        for id in changes.nodes() {
            write_node(&mut stmt, tree, id)?;
            stats.nodes_written += 1;
        }
    }
    {
        let mut stmt = tx.prepare_cached(UPSERT_DAY)?;
        for (id, date) in changes.days() {
            let node = tree.node(id);
            if let Some(d) = node.day(date) {
                write_day(&mut stmt, node.key(), d)?;
                stats.days_written += 1;
            }
        }
    }
    Ok(())
}

fn write_settings(tx: &Transaction<'_>, settings: &Settings) -> rusqlite::Result<()> {
    let mut stmt = tx.prepare_cached(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
    )?;
    for (name, value) in settings.values() {
        stmt.execute(params![name, value])?;
    }
    tx.execute("DELETE FROM tags", [])?;
    let mut stmt = tx.prepare_cached(
        "INSERT INTO tags (id, name, color, daily_limit) VALUES (?1, ?2, ?3, ?4)",
    )?;
    for (i, tag) in settings.tags.iter().enumerate() {
        let color = tag.color.to_string();
        stmt.execute(params![i as i64, tag.name, color, tag.daily_limit])?;
    }
    tx.execute("DELETE FROM tracking_rules", [])?;
    let mut stmt = tx.prepare_cached(
        "INSERT INTO tracking_rules (position, kind, pattern, replacement, tag)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for (i, rule) in settings.rules.iter().enumerate() {
        let (kind, pattern, replacement, slot) = match rule {
            Rule::ActiveProgram { pattern } => ("active-program", pattern, "", None),
            Rule::Rewrite {
                pattern,
                replacement,
            } => ("rewrite", pattern, replacement.as_str(), None),
            Rule::Exclude {
                field: Field::Program,
                pattern,
            } => ("program", pattern, "", None),
            Rule::Exclude {
                field: Field::Title,
                pattern,
            } => ("title", pattern, "", None),
            Rule::Tag {
                mode,
                pattern,
                slot,
            } => {
                let kind = match mode {
                    TagMatch::Substring => "tag-substring",
                    TagMatch::Regex => "tag-regex",
                };
                (kind, pattern, "", Some(*slot as i64))
            }
        };
        stmt.execute(params![i as i64, kind, pattern, replacement, slot])?;
    }
    Ok(())
}

fn key(id: i64) -> Result<u32, Error> {
    u32::try_from(id).map_err(|_| Error::Corrupt(format!("node id {id} is out of range")))
}

/// Keep an invalid slot distinct from zero so loading can repair it on save.
fn tag(value: i64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

fn clamp_u32(value: i64) -> u32 {
    value.clamp(0, i64::from(u32::MAX)) as u32
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Deletes a database file and the journal and log files SQLite keeps beside it.
fn remove_with_sidecars(path: &Path) -> std::io::Result<()> {
    remove_suffixed(path, &["", "-journal", "-wal", "-shm"])
}

/// Deletes whichever of the files named `path` plus one of the suffixes exist.
fn remove_suffixed(path: &Path, suffixes: &[&str]) -> std::io::Result<()> {
    for suffix in suffixes {
        match fs::remove_file(with_suffix(path, suffix)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// How [`open_or_import`] got its database.
#[derive(Clone, Debug)]
pub enum Origin {
    /// Opened the existing `db.sqlite`.
    Opened(LoadReport),
    /// Created `db.sqlite` from the C++ app's `db.PT`.
    Imported(ImportReport),
    /// Neither existed: started empty.
    Created,
}

/// What [`open_or_import`] returns.
pub struct Opened {
    pub store: Store,
    pub db: Database,
    pub origin: Origin,
    /// What load-time culling moved, which is already saved.
    pub culled: CullStats,
}

/// Opens the database in the app's data folder the way the app starts up:
///
/// * If `db.sqlite` exists, loads it, culls short leaf days as the C++ app does on
///   every load (see [`pt_core::Tree::cull`]), and saves that.
/// * Otherwise, if the C++ app's `db.PT` is there, imports it into a new `db.sqlite`,
///   with the same culling. `db.PT` itself is never changed.
/// * Otherwise creates an empty `db.sqlite`.
///
/// Settings out of their ranges are clamped before culling (the C++ app takes them as
/// they are, so a damaged culling setting there can cull nearly everything).
///
/// A `db.PT` that can't be read is an error, not a reason to start empty, and so is a
/// write-ahead log without its database ([`Error::OrphanedLog`]).
pub fn open_or_import(dir: &Path) -> Result<Opened, Error> {
    let path = dir.join(DB_FILE);
    if path.exists() {
        let mut store = Store::open(&path)?;
        let (mut db, report) = store.load()?;
        db.settings.clamp_to_ranges();
        let culled = db.tree.cull(db.settings.cull_seconds);
        store.save(&mut db)?;
        return Ok(Opened {
            store,
            db,
            origin: Origin::Opened(report),
            culled,
        });
    }
    let log = dir.join(format!("{DB_FILE}-wal"));
    if log.exists() {
        return Err(Error::OrphanedLog(log));
    }
    let legacy_path = dir.join(LEGACY_FILE);
    if legacy_path.exists() {
        let legacy = pt_legacy::read_file(&legacy_path)?;
        let (mut db, report) = import_legacy(&legacy);
        let store = Store::create(&path, &mut db)?;
        store.set_meta("imported_from", LEGACY_FILE)?;
        store.set_meta("imported_version", &legacy.version.to_string())?;
        let culled = report.culled;
        return Ok(Opened {
            store,
            db,
            origin: Origin::Imported(report),
            culled,
        });
    }
    let mut db = Database::default();
    let store = Store::create(&path, &mut db)?;
    Ok(Opened {
        store,
        db,
        origin: Origin::Created,
        culled: CullStats::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::{SaveStats, read_days, schema, split_keys, write_everything};
    use pt_core::{Date, Day, Tree};
    use rusqlite::Connection;

    #[test]
    fn days_are_read_in_order_into_lists_without_spare_room() {
        let mut tree = Tree::new();
        let mut expected = Vec::new();
        for (name, count) in [("one", 1), ("five", 5), ("none", 0), ("nine", 9)] {
            let id = tree.insert_path(&[name]);
            for day in 1..=count {
                let day = Day::new(Date::from_yyyymmdd(20_261_200 + day).unwrap());
                tree.add_day(id, day);
            }
            if name == "nine" {
                tree.add_day(id, Day::new(Date::from_yyyymmdd(20_270_101).unwrap()));
            }
            if count > 0 {
                expected.push((tree.node(id).key(), tree.node(id).days().to_vec()));
            }
        }
        let mut conn = Connection::open_in_memory().unwrap();
        schema::init(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        write_everything(&tx, &tree, &mut SaveStats::default()).unwrap();
        // Rows whose date isn't one, as a node's first, last or only row, or in between.
        let bad = [
            ("one", 0),
            ("one", 20_261_301),
            ("five", 20_261_200),
            ("none", 20_269_999),
            ("nine", 20_261_232),
            ("nine", -1),
        ];
        for (name, day) in bad {
            let key = tree.node(tree.find_path(&[name]).unwrap()).key();
            tx.execute(
                "INSERT INTO days VALUES (?1, ?2, 0, 60, 0, 0, 0, 0, 0)",
                [i64::from(key), day],
            )
            .unwrap();
        }
        tx.commit().unwrap();
        let read = read_days(&conn, (0, i64::from(u32::MAX))).unwrap();
        assert_eq!(read.nodes, expected);
        assert_eq!(read.bad_dates, bad.len());
        for (_, days) in &read.nodes {
            assert_eq!(days.capacity(), days.len());
        }
    }

    #[test]
    fn key_ranges_cover_everything_once() {
        for (lo, hi, parts) in [
            (1, 1, 4),
            (1, 3, 4),
            (1, 114_597, 4),
            (5, 100, 3),
            (0, i64::from(u32::MAX), 4),
            (i64::MIN, i64::MAX, 4),
            (7, 7, 1),
        ] {
            let ranges = split_keys(lo, hi, parts);
            assert!(!ranges.is_empty() && ranges.len() <= parts);
            assert_eq!(ranges[0].0, lo);
            assert_eq!(ranges[ranges.len() - 1].1, hi);
            for pair in ranges.windows(2) {
                assert_eq!(pair[0].1.checked_add(1), Some(pair[1].0), "{ranges:?}");
            }
            assert!(ranges.iter().all(|(a, b)| a <= b), "{ranges:?}");
        }
        assert_eq!(split_keys(1, 8, 4), [(1, 2), (3, 4), (5, 6), (7, 8)]);
    }
}
