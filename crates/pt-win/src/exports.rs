//! The tray menu's "Export HTML (view)..", "Export database (view) .." and "Merge in
//! database.." (C++ `WndProc`, `exporthtml`, `save(true, ...)` and `mergedb`). What
//! gets written and read is in [`pt_core::stats::export`] and [`pt_store::files`]; this
//! is the file dialogs and the messages around them.
//!
//! The exports take what the statistics window last showed ([`stats::view_filter`]).
//! A database export is a SQLite file the app can open or merge, unless its name ends in
//! `.PT`, which makes it a file for the C++ app. Merging takes either kind, several at
//! once, and refuses the database the app has open and the C++ `db.PT` it started from:
//! that would double everything. No export writes over either of them.

use std::cell::Cell;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use pt_core::stats::{self as core_stats, export, reports::Format};
use pt_core::{Database, limits};
use pt_store::{ExportReport, export_database, export_report, is_legacy_name, read_database};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetOpenFileNameW, GetSaveFileNameW, OFN_ALLOWMULTISELECT,
    OFN_ENABLESIZING, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONWARNING, MB_OK};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use crate::app::{self, App};
use crate::stats;
use crate::util::message;

const CSV_FILES: &str = "CSV Files\0*.csv\0All Files\0*.*\0";
const JSON_FILES: &str = "JSON Files\0*.json\0All Files\0*.*\0";
const HTML_FILES: &str = "HTML Files\0*.html;*.htm\0All Files\0*.*\0";
const EXPORT_FILES: &str = "ProcrastiTracker Database Files\0*.sqlite\0\
    ProcrastiTracker C++ Database Files\0*.PT\0All Files\0*.*\0";
const MERGE_FILES: &str = "ProcrastiTracker Database Files\0*.sqlite;*.PT\0All Files\0*.*\0";

/// Why a file isn't merged in ([`app::App::is_own_database`]).
const OWN_DATABASE: &str =
    "that is the database ProcrastiTracker is using, or the C++ database it started from";

thread_local! {
    /// Set while one of these commands runs. Its file dialog lets the tray menu start
    /// another one, which would only pile dialogs up.
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` unless another of these commands is running.
fn one_at_a_time(f: impl FnOnce()) {
    if BUSY.replace(true) {
        return;
    }
    f();
    BUSY.set(false);
}

/// Writes the statistics of the last view as an HTML page.
pub fn export_html(owner: HWND) {
    one_at_a_time(|| {
        let Some(path) = save_file_name(
            owner,
            "Save Exported HTML File As...",
            "procrastitracker_report.html",
            HTML_FILES,
            "html",
        ) else {
            return;
        };
        let page = app::with(|app| {
            // Writing over the database would destroy it.
            if app.is_own_database(&path) {
                return None;
            }
            let tree = &app.db().tree;
            let page = stats::view_filter(app)
                .map(|filter| export::html(tree, &core_stats::accumulate(tree, &filter)));
            Some(page.map_err(|e| e.to_string()))
        });
        let Some(page) = page else {
            return;
        };
        let Some(page) = page else {
            refused(owner);
            return;
        };
        let written = page.and_then(|page| std::fs::write(&path, page).map_err(|e| e.to_string()));
        if let Err(e) = written {
            failed(owner, &format!("Couldn't write {}: {e}", path.display()));
        }
    });
}

/// Writes a data report using the last Statistics filter, including its dates.
pub fn report(owner: HWND, format: Format) {
    one_at_a_time(|| {
        let (title, name, files, extension) = match format {
            Format::PathsCsv => ("Save Path CSV As...", "activity.csv", CSV_FILES, "csv"),
            Format::TagsCsv => (
                "Save Daily Tag CSV As...",
                "tags_by_day.csv",
                CSV_FILES,
                "csv",
            ),
            Format::TreeJson => (
                "Save Activity JSON As...",
                "activity.json",
                JSON_FILES,
                "json",
            ),
            Format::TimelineCsv => ("Save Timeline CSV As...", "timeline.csv", CSV_FILES, "csv"),
        };
        let Some(path) = save_file_name(owner, title, name, files, extension) else {
            return;
        };
        let saved = app::with(|app| {
            if app.is_own_database(&path) {
                return None;
            }
            Some(write_report(app, &path, format))
        });
        match saved {
            Some(Some(Ok(()))) | None => {}
            Some(None) => refused(owner),
            Some(Some(Err(error))) => failed(
                owner,
                &format!("Couldn't write {}: {error}", path.display()),
            ),
        }
    });
}

fn write_report(app: &App, path: &Path, format: Format) -> Result<(), String> {
    let db = app.db();
    let filter = stats::view_filter(app).map_err(|e| e.to_string())?;
    let intervals = match format {
        Format::TimelineCsv => app
            .store()
            .intervals(&db.tree, &(filter.first..=filter.last))
            .map_err(|e| e.to_string())?,
        _ => Vec::new(),
    };
    export_report(path, db, &filter, format, &intervals, true).map_err(|e| e.to_string())
}

/// Writes the database cut down to the last view, for another copy of the app.
pub fn export_view(owner: HWND) {
    one_at_a_time(|| {
        let Some(path) = save_file_name(
            owner,
            "Save Exported Database View As...",
            "exported_view.sqlite",
            EXPORT_FILES,
            "sqlite",
        ) else {
            return;
        };
        let view = app::with(|app| {
            if app.is_own_database(&path) {
                return None;
            }
            Some(view_database(app, is_legacy_name(&path)))
        });
        let Some(view) = view else {
            return;
        };
        let Some(view) = view else {
            refused(owner);
            return;
        };
        let couldnt_export = |e| {
            failed(
                owner,
                &format!("Couldn't export to {}: {e}", path.display()),
            )
        };
        let (mut view, skipped_limits) = match view {
            Ok(view) => view,
            Err(e) => {
                couldnt_export(e);
                return;
            }
        };
        // These rules can contain private names that never appeared in the view.
        let skipped_rules = view.settings.rules.len();
        view.settings.rules.clear();
        match export_database(&path, &mut view) {
            Ok(Some(mut report)) => {
                report.skipped_rules = skipped_rules;
                report.skipped_limits = skipped_limits;
                if let Some(text) = lost_in_export(&report) {
                    message(Some(owner), &text, MB_ICONWARNING | MB_OK);
                }
            }
            Ok(None) => {}
            Err(e) => couldnt_export(e),
        }
    });
}

/// The database cut down to the last view, without daily limits, and how many of those
/// it would have.
fn view_database(app: &App, legacy: bool) -> Result<(Database, usize), pt_store::Error> {
    let tree = &app.db().tree;
    let filter = stats::view_filter(app)?;
    let acc = core_stats::accumulate(tree, &filter);
    let limits = limits::count_in_view(app.db(), &acc);
    // No `.PT` file has intervals.
    let intervals = if legacy {
        Vec::new()
    } else {
        app.store().intervals(tree, &(filter.first..=filter.last))?
    };
    let mut settings = app.settings().clone();
    // The limits on nodes don't come along either: they are about this copy's use.
    for tag in &mut settings.tags {
        tag.daily_limit = 0;
    }
    let view = Database {
        settings,
        tree: export::view_tree(tree, &filter, &acc, &intervals),
    };
    Ok((view, limits))
}

/// What the `.PT` format couldn't hold, if anything. That it has no intervals goes
/// without saying: every export would say so.
fn lost_in_export(report: &ExportReport) -> Option<String> {
    let mut lost = Vec::new();
    if report.skipped_days > 0 {
        lost.push(format!(
            "{} days outside the years 2000 to 2127 were left out.",
            report.skipped_days
        ));
    }
    if !report.skipped_tags.is_empty() {
        lost.push(format!(
            "Tags past the fifteenth were left out: {}.",
            report.skipped_tags.join(", ")
        ));
    }
    if report.shortened_tag_names > 0 {
        lost.push(format!(
            "{} tag names were cut to 31 bytes.",
            report.shortened_tag_names
        ));
    }
    if report.skipped_rules > 0 {
        lost.push(format!(
            "Tracking rules were left out ({}).",
            report.skipped_rules
        ));
    }
    if report.skipped_limits > 0 {
        lost.push(format!(
            "Daily limits were left out ({}).",
            report.skipped_limits
        ));
    }
    (!lost.is_empty()).then(|| {
        format!(
            "The export is done, but a .PT file can't hold everything:\n\n{}",
            lost.join("\n")
        )
    })
}

/// Adds other databases into this one: `.PT` files from the C++ app, or exports and
/// copies from this one.
pub fn merge(owner: HWND) {
    one_at_a_time(|| {
        let paths = open_file_names(
            owner,
            "Merge Database File Into Current Database...",
            MERGE_FILES,
        );
        if paths.is_empty() {
            return;
        }
        let mut problems = Vec::new();
        let mut merged = 0;
        for path in &paths {
            if app::with(|app| app.is_own_database(path)) == Some(true) {
                problems.push(format!("{}: {OWN_DATABASE}.", path.display()));
                continue;
            }
            // Reading can take a moment; the app isn't borrowed meanwhile.
            match read_database(path) {
                Ok(other) => match app::with(|app| app.merge_in(other)) {
                    Some(()) => merged += 1,
                    None => problems.push(format!(
                        "{}: ProcrastiTracker was busy; try again.",
                        path.display()
                    )),
                },
                Err(e) => problems.push(format!("{}: {e}", path.display())),
            }
        }
        if merged > 0 {
            // A merge is a big change; save it now rather than at the next autosave.
            app::with(app::App::save);
            stats::data_changed();
        }
        if !problems.is_empty() {
            failed(
                owner,
                &format!(
                    "Couldn't merge in {} of the {} files:\n\n{}",
                    problems.len(),
                    paths.len(),
                    problems.join("\n")
                ),
            );
        }
    });
}

fn failed(owner: HWND, text: &str) {
    message(Some(owner), text, MB_ICONERROR | MB_OK);
}

/// An export chose one of the app's own database files.
fn refused(owner: HWND) {
    failed(
        owner,
        "That is the database ProcrastiTracker is using, or the C++ database it started \
         from. Export to another file.",
    );
}

/// A filter list for the file dialogs: pairs of name and pattern, each ending in a
/// null, and one more null at the end.
fn filter_list(pairs: &str) -> Vec<u16> {
    pairs.encode_utf16().chain([0]).collect()
}

/// Asks where to save a file, offering `default` as its name. `None` if the user
/// cancelled.
fn save_file_name(
    owner: HWND,
    title: &str,
    default: &str,
    filters: &str,
    extension: &str,
) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32_768];
    for (to, from) in buffer.iter_mut().zip(default.encode_utf16()) {
        *to = from;
    }
    let filters = filter_list(filters);
    let (title, extension) = (HSTRING::from(title), HSTRING::from(extension));
    let mut dialog = file_dialog(owner, &filters, &title, &mut buffer);
    dialog.lpstrDefExt = PCWSTR(extension.as_ptr());
    dialog.Flags |= OFN_OVERWRITEPROMPT;
    // SAFETY: every pointer in `dialog` points into a buffer that outlives the call, and
    // the file name buffer is as long as it says.
    let chosen = unsafe { GetSaveFileNameW(&mut dialog) }.as_bool();
    if !chosen {
        dialog_failed(owner);
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(PathBuf::from(OsString::from_wide(&buffer[..len])))
}

/// Asks for files to open, several at once if the user likes. Empty if the user
/// cancelled.
fn open_file_names(owner: HWND, title: &str, filters: &str) -> Vec<PathBuf> {
    let mut buffer = vec![0u16; 65_536];
    let filters = filter_list(filters);
    let title = HSTRING::from(title);
    let mut dialog = file_dialog(owner, &filters, &title, &mut buffer);
    dialog.Flags |= OFN_FILEMUSTEXIST | OFN_ALLOWMULTISELECT;
    // SAFETY: as in `save_file_name`.
    let chosen = unsafe { GetOpenFileNameW(&mut dialog) }.as_bool();
    if !chosen {
        dialog_failed(owner);
        return Vec::new();
    }
    picked_files(&buffer)
}

/// The files a multiple-selection dialog returned: the folder and then each name, each
/// ending in a null, and one more null at the end; or, for one file, its whole path.
fn picked_files(buffer: &[u16]) -> Vec<PathBuf> {
    let parts: Vec<&[u16]> = buffer
        .split(|&c| c == 0)
        .take_while(|part| !part.is_empty())
        .collect();
    let path = |part: &[u16]| PathBuf::from(OsString::from_wide(part));
    match parts.as_slice() {
        [] => Vec::new(),
        [one] => vec![path(one)],
        [folder, names @ ..] => {
            let folder = path(folder);
            names.iter().map(|name| folder.join(path(name))).collect()
        }
    }
}

/// The settings both dialogs share. The structure points into the arguments, which
/// must outlive its use.
fn file_dialog(owner: HWND, filters: &[u16], title: &HSTRING, buffer: &mut [u16]) -> OPENFILENAMEW {
    OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filters.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: u32::try_from(buffer.len()).unwrap_or(u32::MAX),
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_ENABLESIZING
            | OFN_PATHMUSTEXIST
            | OFN_HIDEREADONLY,
        ..Default::default()
    }
}

/// A file dialog that returned nothing was cancelled, or failed, which is worth saying:
/// for one, a selection of more files than fit the buffer fails.
fn dialog_failed(owner: HWND) {
    // SAFETY: no arguments; reads the calling thread's last dialog error.
    let error = unsafe { CommDlgExtendedError() };
    if error.0 != 0 {
        failed(
            owner,
            &format!(
                "The file dialog failed (error {:#x}). If many files were selected, try \
                 fewer at a time.",
                error.0
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(parts: &[&str]) -> Vec<u16> {
        let mut buffer: Vec<u16> = parts.join("\0").encode_utf16().collect();
        buffer.extend([0, 0, 0, 0]);
        buffer
    }

    #[test]
    fn picked_files_read_one_path_or_a_folder_and_names() {
        assert_eq!(picked_files(&wide(&[])), Vec::<PathBuf>::new());
        assert_eq!(
            picked_files(&wide(&[r"C:\data\one.PT"])),
            [PathBuf::from(r"C:\data\one.PT")]
        );
        assert_eq!(
            picked_files(&wide(&[r"C:\data", "one.PT", "two.sqlite"])),
            [
                PathBuf::from(r"C:\data\one.PT"),
                PathBuf::from(r"C:\data\two.sqlite")
            ]
        );
    }

    #[test]
    fn filter_lists_end_in_two_nulls() {
        for filters in [HTML_FILES, EXPORT_FILES, MERGE_FILES] {
            let list = filter_list(filters);
            assert_eq!(&list[list.len() - 2..], [0, 0]);
            // Name and pattern pairs.
            let parts = list
                .split(|&c| c == 0)
                .take_while(|p| !p.is_empty())
                .count();
            assert_eq!(parts % 2, 0, "{filters:?}");
        }
    }

    #[test]
    fn only_what_the_format_lost_is_reported() {
        assert_eq!(lost_in_export(&ExportReport::default()), None);
        let report = ExportReport {
            skipped_days: 3,
            skipped_limits: 2,
            ..ExportReport::default()
        };
        let text = lost_in_export(&report).unwrap();
        assert!(text.contains("3 days"));
        assert!(text.contains("limits were left out (2)"));
        assert!(!text.contains("tags"));
    }
}
