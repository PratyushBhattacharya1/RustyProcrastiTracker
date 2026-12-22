//! Whole database files other than the app's own: reading one to merge it in, and
//! writing one for the tray menu's "Export database (view)".

use std::fs::{self, File};
use std::io::{self, BufWriter, ErrorKind, Read, Write};
use std::path::Path;
use std::time::Duration;

use pt_core::stats::{
    Filter,
    reports::{self, Format},
};
use pt_core::{Database, Date, Interval};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};

use crate::legacy::{ExportReport, convert_legacy, export_legacy};
use crate::{Error, Store, load_all, read_intervals, remove_with_sidecars, schema, with_suffix};

/// The first bytes of every SQLite database file.
const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";

/// Reads a database file without changing it: a ProcrastiTracker SQLite file, or
/// anything else as a C++ `.PT` file, whatever its name.
///
/// Its intervals come along as unsaved changes of the tree, which is where merging and
/// [`export_database`] look for them.
///
/// Nothing is culled. The C++ app culls a database it merges in with its own culling
/// setting, so that is the caller's to apply ([`pt_core::Tree::cull`]). Damage is
/// repaired the way a load repairs it, and the repairs aren't reported.
///
/// A SQLite file is read on several connections when it is large, and someone else
/// saving to it meanwhile can leave the copy read here somewhere between two saves.
/// That is no worse than a copy taken while the file was being written.
pub fn read_database(path: &Path) -> Result<Database, Error> {
    let mut header = [0u8; 16];
    let mut file = File::open(path)?;
    let read = file.read(&mut header)?;
    drop(file);
    if read == header.len() && &header == SQLITE_HEADER {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        // Even a read-only connection leaves a log and shared-memory file beside a file
        // in write-ahead log mode. Without a log there is nothing to miss by reading the
        // file as it stands, which leaves the folder alone. A log may hold the latest
        // saves, so with one SQLite has to read it.
        let uri = (!with_suffix(path, "-wal").try_exists()?)
            .then(|| immutable_uri(path))
            .flatten();
        let mut conn = match &uri {
            Some(uri) => Connection::open_with_flags(uri, flags | OpenFlags::SQLITE_OPEN_URI)?,
            None => Connection::open_with_flags(path, flags)?,
        };
        conn.busy_timeout(Duration::from_secs(5))?;
        schema::check(&conn)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
        // The connections that help read a large file open it the same way.
        let (mut db, _, _) = load_all(&tx, uri.as_deref())?;
        if schema::has_intervals(&tx)? {
            let every_day = Date::MIN..=Date::MAX;
            let saved = read_intervals(&tx, &every_day)?;
            let tree = &mut db.tree;
            for interval in tree.changes().current_intervals(tree, saved, &every_day) {
                tree.add_interval(interval);
            }
        }
        tx.rollback()?;
        return Ok(db);
    }
    let legacy = pt_legacy::read_file(path)?;
    Ok(convert_legacy(&legacy).0)
}

/// A URI that opens `path` as a file nothing changes while it is open (`immutable=1`),
/// so SQLite reads it without locks or a log. `None` for a path a URI can't name here:
/// one that isn't Unicode, or a Windows device path (`\\?\` or `\\.\`).
fn immutable_uri(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    // Elsewhere a backslash is part of a name, and escaped like any other.
    let text = if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.to_owned()
    };
    if text.starts_with("//?/") || text.starts_with("//./") {
        return None;
    }
    let mut uri = String::from(match text.as_bytes() {
        [drive, b':', ..] if drive.is_ascii_alphabetic() => "file:///",
        // SQLite only takes an empty authority, so a network path (`//server/share`)
        // keeps its server in the path: `file:////server/share`.
        [b'/', ..] => "file://",
        _ => "file:",
    });
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/:".contains(&b) {
            uri.push(char::from(b));
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri.push_str("?immutable=1");
    Some(uri)
}

/// Whether [`export_database`] writes `path` as a C++ `.PT` file.
pub fn is_legacy_name(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pt"))
}

/// Writes `db` to `path`, replacing whatever file is there: as a C++ `.PT` file if the
/// name ends in `.PT` (in any case), which is when the report of what the format
/// couldn't hold comes back, and as a SQLite database otherwise.
///
/// The new file takes the old one's place only once it is complete, so a failure
/// leaves the old one as it was. SQLite's journal and log files beside the old one go
/// once it has: they would otherwise be applied to the new one.
///
/// Clears the tree's changes.
pub fn export_database(path: &Path, db: &mut Database) -> Result<Option<ExportReport>, Error> {
    let tmp = with_suffix(path, ".exporting");
    remove_with_sidecars(&tmp)?;
    let report = if is_legacy_name(path) {
        let (legacy, report) = export_legacy(db);
        pt_legacy::write_file(&legacy, &tmp)?;
        db.tree.clear_changes();
        Some(report)
    } else {
        // Closing the store ends the log, leaving just the file.
        drop(Store::create(&tmp, db)?);
        None
    };
    // The old file's logs are moved aside rather than deleted, so that they can go back
    // if the new file can't take its place: they may hold its latest saves.
    let aside = with_suffix(&tmp, "-old");
    let mut moved = Vec::new();
    let mut replaced = Ok(());
    for suffix in ["-journal", "-wal", "-shm"] {
        let (log, away) = (with_suffix(path, suffix), with_suffix(&aside, suffix));
        match fs::rename(&log, &away) {
            Ok(()) => moved.push((log, away)),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => {
                replaced = Err(e);
                break;
            }
        }
    }
    if let Err(e) = replaced.and_then(|()| fs::rename(&tmp, path)) {
        for (log, away) in moved.iter().rev() {
            let _ = fs::rename(away, log);
        }
        let _ = remove_with_sidecars(&tmp);
        return Err(e.into());
    }
    for (_, away) in &moved {
        let _ = fs::remove_file(away);
    }
    Ok(report)
}

/// Writes a CSV or JSON report beside its destination before publishing it. The timeline
/// is made from `intervals` (see [`reports::write`]).
pub fn export_report(
    path: &Path,
    db: &Database,
    filter: &Filter,
    format: Format,
    intervals: &[Interval],
    overwrite: bool,
) -> io::Result<()> {
    let directory = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut out = BufWriter::new(temporary.as_file_mut());
        reports::write(&mut out, db, filter, format, intervals)?;
        out.flush()?;
    }
    temporary.as_file().sync_all()?;
    let saved = if overwrite {
        temporary.persist(path)
    } else {
        temporary.persist_noclobber(path)
    };
    saved.map(drop).map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::immutable_uri;
    use std::path::Path;

    #[test]
    fn immutable_uris_escape_the_path_and_keep_a_network_server() {
        let uri = |p: &str| immutable_uri(Path::new(p));
        assert_eq!(
            uri("/home/a b/#1%.sqlite").as_deref(),
            Some("file:///home/a%20b/%231%25.sqlite?immutable=1")
        );
        assert_eq!(
            uri("rel/x.sqlite").as_deref(),
            Some("file:rel/x.sqlite?immutable=1")
        );
        if cfg!(windows) {
            assert_eq!(
                uri(r"C:\Data\x.sqlite").as_deref(),
                Some("file:///C:/Data/x.sqlite?immutable=1")
            );
            assert_eq!(
                uri(r"\\server\share$\x.sqlite").as_deref(),
                Some("file:////server/share%24/x.sqlite?immutable=1")
            );
            assert_eq!(uri(r"\\?\C:\x.sqlite"), None);
            assert_eq!(uri(r"\\.\C:\x.sqlite"), None);
        } else {
            assert_eq!(
                uri(r"/home/a\b.sqlite").as_deref(),
                Some("file:///home/a%5Cb.sqlite?immutable=1")
            );
        }
    }
}
