//! Daily backups next to the database, and restoring one.
//!
//! The C++ app copies its database to `db_BACKUP_YYYY_MM_DD.PT` the first time it
//! saves on each run, and keeps the file from the save before as `db_BACKUP.PT`. When
//! it finds its database damaged, it offers to restore the latter. Here the SQLite
//! write-ahead log already protects against a save cut short, so only the daily copies
//! remain, as `db_BACKUP_YYYY_MM_DD.sqlite`. Like the C++ app's, they are never deleted.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use pt_core::Date;
use rusqlite::Connection;

use crate::{DB_FILE, Error, Store};

const PREFIX: &str = "db_BACKUP_";
const SUFFIX: &str = ".sqlite";

/// The daily backup for `date` in the data folder `dir`.
pub fn daily_backup_path(dir: &Path, date: Date) -> PathBuf {
    let (y, m, d) = date.ymd();
    dir.join(format!("{PREFIX}{y:04}_{m:02}_{d:02}{SUFFIX}"))
}

/// The date in a daily backup's file name.
fn backup_date(file_name: &str) -> Option<Date> {
    let stamp = file_name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let mut parts = stamp.split('_');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || [y.len(), m.len(), d.len()] != [4, 2, 2] {
        return None;
    }
    Date::from_ymd(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?)
}

/// Writes the daily backup for `date` into `dir`, replacing one written earlier that
/// day. The old one stays until the new one is complete. Returns its path.
pub fn write_daily_backup(store: &Store, dir: &Path, date: Date) -> Result<PathBuf, Error> {
    let path = daily_backup_path(dir, date);
    write_copy(store.connection(), &path)?;
    Ok(path)
}

/// The newest daily backup in `dir`, by the date in its name.
pub fn latest_backup(dir: &Path) -> io::Result<Option<(Date, PathBuf)>> {
    let mut latest: Option<(Date, PathBuf)> = None;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Some(date) = entry.file_name().to_str().and_then(backup_date) else {
            continue;
        };
        if latest.as_ref().is_none_or(|(newest, _)| date > *newest) && entry.file_type()?.is_file()
        {
            latest = Some((date, entry.path()));
        }
    }
    Ok(latest)
}

/// Copies the database `conn` has open at `path`, of schema `version`, to a free name
/// beside it before it is upgraded.
pub(crate) fn keep_old_version(conn: &Connection, path: &Path, version: i64) -> Result<(), Error> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let copy = (1..)
        .map(|n| match n {
            1 => format!("{stem}_BEFORE_UPGRADE_{version}{SUFFIX}"),
            n => format!("{stem}_BEFORE_UPGRADE_{version}_{n}{SUFFIX}"),
        })
        .map(|name| path.with_file_name(name))
        .find(|p| !p.exists())
        .expect("some name is free");
    write_copy(conn, &copy)
}

/// Writes a consistent copy of the database `conn` has open to `path`, replacing what is
/// there. Only a complete copy gets that name. What there is of a failed one is deleted,
/// since the disk may be full.
fn write_copy(conn: &Connection, path: &Path) -> Result<(), Error> {
    let tmp = path.with_extension("sqlite.tmp");
    remove_if_present(&tmp)?;
    let result = copy_database(conn, &tmp).and_then(|()| Ok(fs::rename(&tmp, path)?));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Writes a consistent copy of the database `conn` has open to `path`, which must not
/// exist yet.
pub(crate) fn copy_database(conn: &Connection, path: &Path) -> Result<(), Error> {
    let target = path
        .to_str()
        .ok_or_else(|| io::Error::other("backup path isn't valid Unicode"))?;
    conn.execute("VACUUM INTO ?1", [target])?;
    Ok(())
}

/// Puts a copy of `backup` in place of the database in `dir`. The database that was
/// there, with its write-ahead log, is renamed to `db_DAMAGED.sqlite` (or
/// `db_DAMAGED_2.sqlite` and so on, if that exists), never deleted. So is a write-ahead
/// log left without its database, which SQLite would otherwise replay into the copy.
/// Returns that name, or `None` if there was nothing to move.
///
/// If a step fails, the files moved so far are moved back, so the folder is left as it
/// was and the next start finds the same database again.
pub fn restore_backup(dir: &Path, backup: &Path) -> Result<Option<PathBuf>, Error> {
    let db = dir.join(DB_FILE);
    let tmp = dir.join(format!("{DB_FILE}.restoring"));
    remove_if_present(&tmp)?;
    fs::copy(backup, &tmp)?;
    let mut moved = Vec::new();
    let result = move_aside(dir, &db, &mut moved).and_then(|target| {
        fs::rename(&tmp, &db)?;
        Ok(target)
    });
    if result.is_err() {
        for (from, to) in moved.iter().rev() {
            let _ = fs::rename(to, from);
        }
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Renames the database `db` and SQLite's files beside it, whichever are there, to the
/// first free `db_DAMAGED` name, noting each rename in `moved`.
fn move_aside(
    dir: &Path,
    db: &Path,
    moved: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<Option<PathBuf>, Error> {
    if !sidecars(db).iter().any(|p| p.exists()) {
        return Ok(None);
    }
    let target = (1..)
        .map(|n| match n {
            1 => dir.join("db_DAMAGED.sqlite"),
            n => dir.join(format!("db_DAMAGED_{n}.sqlite")),
        })
        .find(|p| !sidecars(p).iter().any(|s| s.exists()))
        .expect("some name is free");
    for (from, to) in sidecars(db).into_iter().zip(sidecars(&target)) {
        match fs::rename(&from, &to) {
            Ok(()) => moved.push((from, to)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(Some(target))
}

/// The database file and SQLite's files beside it.
fn sidecars(path: &Path) -> [PathBuf; 3] {
    let name = path.as_os_str();
    let with = |suffix: &str| {
        let mut s = name.to_owned();
        s.push(suffix);
        PathBuf::from(s)
    };
    [path.to_owned(), with("-wal"), with("-shm")]
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_names_round_trip() {
        let date = Date::from_ymd(2026, 3, 7).unwrap();
        let path = daily_backup_path(Path::new("dir"), date);
        assert_eq!(path.file_name().unwrap(), "db_BACKUP_2026_03_07.sqlite");
        assert_eq!(backup_date("db_BACKUP_2026_03_07.sqlite"), Some(date));
        for other in [
            "db_BACKUP_2026_3_07.sqlite",
            "db_BACKUP_2026_02_30.sqlite",
            "db_BACKUP_2026_03_07_1.sqlite",
            "db_BACKUP_2026_03_07.PT",
            "db_BACKUP_2026_03_07.sqlite.tmp",
            "db_BACKUP.PT",
        ] {
            assert_eq!(backup_date(other), None, "{other}");
        }
    }
}
