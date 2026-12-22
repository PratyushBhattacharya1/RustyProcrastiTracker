//! Daily limits: the question for one, and the list of them all. What they count and
//! when one is reached is in [`pt_core::limits`].

use std::cell::{Cell, RefCell};

use pt_core::limits::{self, Target};
use pt_core::stats::format_duration;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::{LVN_ITEMACTIVATE, LVS_EX_FULLROWSELECT, NMHDR};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    EndDialog, GetDlgItem, IDCANCEL, IDOK, MB_ICONEXCLAMATION, MB_OK, PostMessageW, SendMessageW,
    WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_COMMAND, WM_INITDIALOG, WM_NEXTDLGCTL, WM_NOTIFY,
};

use crate::app;
use crate::controls::{
    list_add_column, list_clear, list_focused, list_insert, list_select, list_set_style,
    list_set_text,
};
use crate::dialogs;
use crate::stats::dpi_scale;
use crate::theme;
use crate::util::message;

const IDD_LIMITS: u16 = 113;
const LIST: i32 = 1090;
const CHANGE: i32 = 1091;
const REMOVE: i32 = 1092;

/// The columns of the list, in pixels at 96 dots per inch.
const COLUMNS: [(&str, i32); 3] = [("For", 340), ("Daily limit", 80), ("Today", 80)];
/// The longest name that leaves the question its second line.
const MAX_NAME: usize = 45;
/// Posted to the list when it comes to the front.
const WM_REFRESH: u32 = WM_APP;

thread_local! {
    static OPEN: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    /// What the rows of the open list are for, and their texts. Statistics can be open
    /// at the same time, so what a row is for can change or go away.
    static ROWS: RefCell<Vec<(Target, [String; 3])>> = const { RefCell::new(Vec::new()) };
}

/// Asks for the daily limit of all `targets`, and sets it unless the user cancels.
pub fn ask(owner: HWND, targets: &[Target]) {
    let question = app::with(|app| {
        let db = app.db();
        let name = match targets {
            [target] => limits::short_name(db, *target, MAX_NAME),
            _ => format!("{} selected nodes", targets.len()),
        };
        // Several can start from a limit only if they all have it.
        let first = limits::minutes(db, *targets.first()?);
        let same = targets.iter().all(|&t| limits::minutes(db, t) == first);
        let current = if same {
            first.to_string()
        } else {
            String::new()
        };
        let names = targets.iter().map(|&target| limits::name(db, target));
        Some((name, current, names.collect::<Vec<_>>()))
    });
    let Some((name, current, names)) = question.flatten() else {
        return;
    };
    let prompt = format!("{name}\r\nTime a day, such as 90 (minutes) or 1:30. 0 is no limit.");
    let Some(text) = dialogs::input(owner, "Daily Limit", &prompt, &current) else {
        return;
    };
    let Some(minutes) = limits::parse_minutes(&text) else {
        message(
            Some(owner),
            "Enter minutes, or hours and minutes such as 1:30, up to 24 hours.",
            MB_OK | MB_ICONEXCLAMATION,
        );
        return;
    };
    app::with(|app| {
        for (&target, name) in targets.iter().zip(&names) {
            // Statistics can remove a tag while the list asks this.
            if let Some(target) = limits::find(app.db(), target, name) {
                limits::set(app.db_mut(), target, minutes);
            }
        }
    });
}

/// Shows every limit with the time that counts towards it today.
pub fn show(owner: HWND) {
    dialogs::modal(owner, IDD_LIMITS, Some(limits_proc), &OPEN);
}

fn control(dialog: HWND, id: i32) -> HWND {
    // SAFETY: looks up a control of this dialog.
    unsafe { GetDlgItem(Some(dialog), id) }.unwrap_or_default()
}

/// Fills the list anew and selects a row in it. If only the times differ from what it
/// shows, the rest stays as it is, scrolled to where it was.
fn fill(dialog: HWND, selected: usize) {
    let rows = app::with(|app| {
        let db = app.db();
        let limits = limits::limits(db, app::today(&db.settings));
        let rows = limits.into_iter().map(|limit| {
            let texts = [
                limits::name(db, limit.target),
                format_duration(u64::from(limit.minutes) * 60, 2),
                format_duration(limit.used_seconds, 2),
            ];
            (limit.target, texts)
        });
        rows.collect::<Vec<_>>()
    });
    let Some(rows) = rows else {
        return;
    };
    let list = control(dialog, LIST);
    let same = ROWS.with_borrow(|old| {
        let mut pairs = old.iter().zip(&rows);
        old.len() == rows.len() && pairs.all(|(a, b)| a.0 == b.0 && a.1[..2] == b.1[..2])
    });
    if same && !rows.is_empty() {
        for (i, (_, [.., today])) in rows.iter().enumerate() {
            list_set_text(list, i, 2, today, None);
        }
        return;
    }
    list_clear(list);
    for (i, (_, [name, limit, today])) in rows.iter().enumerate() {
        list_insert(list, i, name, -1);
        list_set_text(list, i, 1, limit, None);
        list_set_text(list, i, 2, today, None);
    }
    if !rows.is_empty() {
        list_select(list, selected.min(rows.len() - 1));
    } else {
        // A disabled button would keep the focus, and the keyboard with it.
        let close = control(dialog, IDCANCEL.0);
        // SAFETY: plain messages to our own dialog and its controls.
        unsafe {
            SendMessageW(
                dialog,
                WM_NEXTDLGCTL,
                Some(WPARAM(close.0 as usize)),
                Some(LPARAM(1)),
            )
        };
    }
    for id in [CHANGE, REMOVE] {
        // SAFETY: a control of this dialog.
        let _ = unsafe { EnableWindow(control(dialog, id), !rows.is_empty()) };
    }
    ROWS.set(rows);
}

/// Changes or removes the limit in the selected row.
fn edit_selected(dialog: HWND, remove: bool) {
    let Some(row) = list_focused(control(dialog, LIST)) else {
        return;
    };
    let Some((target, [name, ..])) = ROWS.with_borrow(|rows| rows.get(row).cloned()) else {
        return;
    };
    // What the row is for may be gone, or in another slot, since the list was filled.
    let target = app::with(|app| {
        let target = limits::find(app.db(), target, &name)?;
        if remove {
            limits::set(app.db_mut(), target, 0);
        }
        Some(target)
    });
    if let Some(target) = target.flatten()
        && !remove
    {
        ask(dialog, &[target]);
    }
    fill(dialog, row);
}

extern "system" fn limits_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    match message {
        WM_INITDIALOG => {
            dialogs::opened(dialog, &OPEN);
            let list = control(dialog, LIST);
            list_set_style(list, LVS_EX_FULLROWSELECT);
            for (i, (name, width)) in COLUMNS.into_iter().enumerate() {
                list_add_column(list, i as i32, name, dpi_scale(dialog, width));
            }
            theme::attach(dialog);
            ROWS.set(Vec::new());
            fill(dialog, 0);
            1
        }
        WM_ACTIVATE => {
            if u32::from(wparam.0 as u16) != WA_INACTIVE {
                // Not before the dialog has given the focus back to one of its controls.
                // SAFETY: queues a message for this dialog.
                let _ = unsafe { PostMessageW(Some(dialog), WM_REFRESH, WPARAM(0), LPARAM(0)) };
            }
            0
        }
        WM_REFRESH => {
            fill(dialog, list_focused(control(dialog, LIST)).unwrap_or(0));
            1
        }
        WM_COMMAND => {
            match i32::from(wparam.0 as u16) {
                CHANGE => edit_selected(dialog, false),
                REMOVE => edit_selected(dialog, true),
                id if id == IDCANCEL.0 || id == IDOK.0 => {
                    // If Statistics was opened after this, Windows only hides this dialog
                    // until that closes. Daily Limits can open anew meanwhile.
                    OPEN.set(HWND::default());
                    // SAFETY: ends this dialog.
                    let _ = unsafe { EndDialog(dialog, id as isize) };
                }
                _ => {}
            }
            1
        }
        WM_NOTIFY => {
            // SAFETY: WM_NOTIFY comes with an NMHDR.
            let header = unsafe { &*(lparam.0 as *const NMHDR) };
            if header.idFrom == LIST as usize && header.code == LVN_ITEMACTIVATE {
                edit_selected(dialog, false);
            }
            0
        }
        _ => 0,
    }
}
