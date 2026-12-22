//! The dialogs: Advanced Settings, the away question, About and the input box. Their
//! layouts are the C++ app's, in `res/procrastitracker.rc`; their behaviour follows
//! `src/prefview.h`, `src/away.h`, the About box in `src/procrastitracker.cpp` and
//! `src/inputdlg.cpp`.

use std::cell::Cell;
use std::thread::LocalKey;

use pt_core::track::away_text;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::{
    BST_CHECKED, BST_UNCHECKED, CheckDlgButton, EM_SETSEL, IsDlgButtonChecked,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateDialogParamW, DLGPROC, DestroyWindow, DialogBoxParamW, EndDialog, GWLP_USERDATA,
    GetDlgItem, GetDlgItemTextW, GetWindowLongPtrW, GetWindowTextW, HWND_TOPMOST, ICON_BIG,
    ICON_SMALL, IDCANCEL, IDOK, SWP_NOMOVE, SWP_NOSIZE, SendMessageW, SetDlgItemTextW,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, WM_COMMAND, WM_DESTROY,
    WM_INITDIALOG, WM_SETICON,
};
use windows::core::HSTRING;

use crate::app;
use crate::theme;
use crate::util::{from_wide, instance, resource, tick_ms};
use crate::window::icon;

const IDD_AWAY: u16 = 102;
const IDD_ABOUT: u16 = 103;
const IDD_SETTINGS: u16 = 106;
const IDD_INPUT: u16 = 108;
const IDC_INPUT_PROMPT: i32 = 1047;
const IDC_INPUT_TEXT: i32 = 1048;
/// The first static text of a dialog: the question in the away dialog.
const IDC_STATIC: i32 = -1;
/// The version line in the About box.
const IDC_VERSION: i32 = 1040;
/// "Don't Track This Time" in the away dialog.
const IDC_DONT_TRACK: i32 = 1011;

/// The Advanced Settings controls and the setting each one edits.
const SETTING_CONTROLS: [(i32, &str); 14] = [
    (1027, "sample_seconds"),
    (1028, "idle_seconds"),
    (1029, "semi_idle_seconds"),
    (1030, "autosave_minutes"),
    (1031, "cull_seconds"),
    (1032, "away_dialog_minutes"),
    (1034, "controller_polls_per_second"),
    (1033, "controller_counts_as_input"),
    (1041, "fullscreen_counts_as_input"),
    (1035, "away_auto_minutes"),
    (1036, "day_start_hour"),
    (1075, "capture_counts_as_input"),
    (1076, "discard_idle_tail"),
    (1080, "record_intervals"),
];

/// The settings shown as check boxes; the rest are number boxes.
fn is_check_box(setting: &str) -> bool {
    setting.ends_with("_counts_as_input")
        || matches!(setting, "discard_idle_tail" | "record_intervals")
}

thread_local! {
    static SETTINGS_OPEN: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static ABOUT_OPEN: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static AWAY_OPEN: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    /// When the away time that the open away dialog asks about ended.
    static AWAY_ENDED_MS: Cell<u64> = const { Cell::new(0) };
}

/// The away dialog, if it is open, for the message loop's keyboard handling.
pub fn away_dialog() -> HWND {
    AWAY_OPEN.get()
}

/// Shows Advanced Settings. Changes apply as they are typed, as in the C++ app.
pub fn settings(owner: HWND) {
    modal(owner, IDD_SETTINGS, Some(settings_proc), &SETTINGS_OPEN);
}

pub fn about(owner: HWND) {
    modal(owner, IDD_ABOUT, Some(about_proc), &ABOUT_OPEN);
}

/// Brings the dialog recorded in `open` to the front, and says whether there is one.
pub fn bring_to_front(open: &'static LocalKey<Cell<HWND>>) -> bool {
    let already = open.get();
    if already.is_invalid() {
        return false;
    }
    // SAFETY: the dialog is still open, or this fails harmlessly.
    let _ = unsafe { SetForegroundWindow(already) };
    true
}

/// Ends a dialog that `opened` recorded, and forgets it so that it can open again. If
/// another dialog was opened after it, Windows only hides it until that one closes too,
/// and until then the call that runs it doesn't return.
pub fn close(dialog: HWND, result: isize, open: &'static LocalKey<Cell<HWND>>) {
    if open.get() == dialog {
        open.set(HWND::default());
    }
    // SAFETY: ends a dialog of this app.
    let _ = unsafe { EndDialog(dialog, result) };
}

/// Runs a modal dialog, or brings it to the front if it is already open: the tray menu
/// still works while one is.
pub fn modal(owner: HWND, template: u16, proc: DLGPROC, open: &'static LocalKey<Cell<HWND>>) {
    if bring_to_front(open) {
        return;
    }
    // SAFETY: the template is a resource of this executable and the procedure one of
    // its functions. The procedure records the dialog in `open` when it starts.
    unsafe {
        DialogBoxParamW(
            Some(instance()),
            resource(template),
            Some(owner),
            proc,
            LPARAM(0),
        )
    };
    open.set(HWND::default());
}

/// Starts a dialog: gives it the app's icon and brings it to the front.
pub fn opened(dialog: HWND, open: &'static LocalKey<Cell<HWND>>) {
    open.set(dialog);
    // SAFETY: plain messages to a dialog that exists.
    unsafe {
        SendMessageW(
            dialog,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(icon(false).0 as isize)),
        );
        SendMessageW(
            dialog,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(icon(true).0 as isize)),
        );
        let _ = SetForegroundWindow(dialog);
    }
}

fn set_text(dialog: HWND, control: i32, text: &str) {
    // SAFETY: the string outlives the call.
    let _ = unsafe { SetDlgItemTextW(dialog, control, &HSTRING::from(text)) };
}

fn command_id(wparam: WPARAM) -> i32 {
    i32::from(wparam.0 as u16)
}

extern "system" fn settings_proc(dialog: HWND, message: u32, wparam: WPARAM, _: LPARAM) -> isize {
    match message {
        WM_INITDIALOG => {
            opened(dialog, &SETTINGS_OPEN);
            theme::attach(dialog);
            let Some(values) = app::with(|app| app.settings().values()) else {
                return 1;
            };
            for (control, setting) in SETTING_CONTROLS {
                let value = values
                    .iter()
                    .find(|(name, _)| *name == setting)
                    .map(|v| v.1);
                let value = value.unwrap_or_default();
                if is_check_box(setting) {
                    let state = if value != 0 {
                        BST_CHECKED
                    } else {
                        BST_UNCHECKED
                    };
                    // SAFETY: a control of this dialog.
                    let _ = unsafe { CheckDlgButton(dialog, control, state) };
                } else {
                    set_text(dialog, control, &value.to_string());
                }
            }
            1
        }
        WM_COMMAND => {
            let id = command_id(wparam);
            if id == IDCANCEL.0 {
                close(dialog, id as isize, &SETTINGS_OPEN);
                return 1;
            }
            let Some(&(control, setting)) = SETTING_CONTROLS.iter().find(|c| c.0 == id) else {
                return 1;
            };
            let value = if is_check_box(setting) {
                // SAFETY: a control of this dialog.
                let state = unsafe { IsDlgButtonChecked(dialog, control) };
                u32::from(state == BST_CHECKED.0)
            } else {
                let mut text = [0u16; 32];
                // SAFETY: text is a valid buffer of the length passed.
                unsafe { GetDlgItemTextW(dialog, control, &mut text) };
                let text = from_wide(&text);
                // The box is empty while the user retypes it: keep the setting.
                if text.is_empty() {
                    return 1;
                }
                leading_number(&text)
            };
            app::with(|app| app.change_setting(setting, value));
            1
        }
        _ => 0,
    }
}

/// The number at the start of `text`, like C's `atoi` for the digits a number box
/// allows: 0 if there is none, and as large as fits if there are too many.
pub fn leading_number(text: &str) -> u32 {
    text.trim_start()
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0u32, |n, digit| {
            n.saturating_mul(10).saturating_add(u32::from(digit - b'0'))
        })
}

/// What the input box shows, and what was typed into it.
struct Input<'a> {
    title: &'a str,
    prompt: &'a str,
    text: String,
    ok: bool,
}

/// Asks for a line of text, starting with `initial`. Returns `None` if the user
/// cancelled.
pub fn input(owner: HWND, title: &str, prompt: &str, initial: &str) -> Option<String> {
    let mut input = Input {
        title,
        prompt,
        text: initial.to_owned(),
        ok: false,
    };
    // SAFETY: the template is a resource of this executable and the procedure one of its
    // functions. `input` outlives the dialog, which keeps a pointer to it.
    unsafe {
        DialogBoxParamW(
            Some(instance()),
            resource(IDD_INPUT),
            Some(owner),
            Some(input_proc),
            LPARAM(&mut input as *mut Input as isize),
        )
    };
    input.ok.then_some(input.text)
}

extern "system" fn input_proc(dialog: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    match message {
        WM_INITDIALOG => {
            // SAFETY: `input` passed this a pointer to its Input, which outlives the
            // dialog.
            let input = unsafe {
                SetWindowLongPtrW(dialog, GWLP_USERDATA, lparam.0);
                &*(lparam.0 as *const Input)
            };
            // SAFETY: the string outlives the call.
            let _ = unsafe { SetWindowTextW(dialog, &HSTRING::from(input.title)) };
            set_text(dialog, IDC_INPUT_PROMPT, input.prompt);
            set_text(dialog, IDC_INPUT_TEXT, &input.text);
            // SAFETY: a control of this dialog.
            unsafe {
                if let Ok(edit) = GetDlgItem(Some(dialog), IDC_INPUT_TEXT) {
                    SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    let _ = SetFocus(Some(edit));
                }
            }
            theme::attach(dialog);
            // The focus was set here.
            0
        }
        WM_COMMAND => {
            let id = command_id(wparam);
            if id == IDOK.0 {
                let mut text = [0u16; 256];
                // SAFETY: text is a valid buffer of the length passed; the pointer in the
                // dialog's user data is the Input `input` passed.
                unsafe {
                    GetDlgItemTextW(dialog, IDC_INPUT_TEXT, &mut text);
                    let input = &mut *(GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut Input);
                    input.text = from_wide(&text);
                    input.ok = true;
                }
            }
            if id == IDOK.0 || id == IDCANCEL.0 {
                // SAFETY: ends this dialog.
                let _ = unsafe { EndDialog(dialog, id as isize) };
            }
            1
        }
        _ => 0,
    }
}

extern "system" fn about_proc(dialog: HWND, message: u32, wparam: WPARAM, _: LPARAM) -> isize {
    match message {
        WM_INITDIALOG => {
            opened(dialog, &ABOUT_OPEN);
            theme::attach(dialog);
            let version = format!("ProcrastiTracker Version {}", env!("CARGO_PKG_VERSION"));
            set_text(dialog, IDC_VERSION, &version);
            1
        }
        WM_COMMAND => {
            let id = command_id(wparam);
            if id == IDOK.0 || id == IDCANCEL.0 {
                close(dialog, id as isize, &ABOUT_OPEN);
            }
            1
        }
        _ => 0,
    }
}

/// Asks what the user did while away for `seconds`. The dialog doesn't block: if it is
/// still open when the next away period ends, it is replaced.
pub fn ask_away(owner: HWND, seconds: u32) {
    let unanswered = AWAY_OPEN.get();
    if !unanswered.is_invalid() {
        // SAFETY: the dialog is still open, or this fails harmlessly.
        let _ = unsafe { DestroyWindow(unanswered) };
    }
    AWAY_ENDED_MS.set(tick_ms());
    // SAFETY: the template is a resource of this executable and the procedure one of
    // its functions.
    let created = unsafe {
        CreateDialogParamW(
            Some(instance()),
            resource(IDD_AWAY),
            Some(owner),
            Some(away_proc),
            LPARAM(seconds as isize),
        )
    };
    if created.is_ok() {
        // The dialog belongs to the main window: this keeps it above other windows.
        // SAFETY: our own window.
        let _ = unsafe {
            SetWindowPos(
                owner,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE,
            )
        };
    }
}

extern "system" fn away_proc(dialog: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    match message {
        WM_INITDIALOG => {
            opened(dialog, &AWAY_OPEN);
            theme::attach(dialog);
            // SAFETY: keeps the away time with the dialog it belongs to.
            unsafe { SetWindowLongPtrW(dialog, GWLP_USERDATA, lparam.0) };
            let minutes = lparam.0 / 60;
            let question =
                format!("You were away for {minutes} minutes, what was your primary activity?");
            set_text(dialog, IDC_STATIC, &question);
            1
        }
        WM_COMMAND => {
            let id = command_id(wparam);
            // Any activity button records the time; "Don't Track This Time", Escape and
            // closing the dialog don't.
            let button = if id == IDC_DONT_TRACK {
                None
            } else {
                // SAFETY: looks up a control of this dialog.
                unsafe { GetDlgItem(Some(dialog), id) }.ok()
            };
            if let Some(button) = button {
                let mut label = [0u16; 100];
                // SAFETY: label is a valid buffer of the length passed.
                unsafe { GetWindowTextW(button, &mut label) };
                // SAFETY: reads back what WM_INITDIALOG stored.
                let seconds = unsafe { GetWindowLongPtrW(dialog, GWLP_USERDATA) };
                let seconds = u32::try_from(seconds).unwrap_or(0);
                let text = away_text(&from_wide(&label));
                let ended_ago = tick_ms().saturating_sub(AWAY_ENDED_MS.get()) / 1000;
                let ended_ago = u32::try_from(ended_ago).unwrap_or(u32::MAX);
                app::with(|app| app.record_away(&text, seconds, ended_ago));
            }
            // SAFETY: closes this dialog.
            let _ = unsafe { DestroyWindow(dialog) };
            1
        }
        WM_DESTROY => {
            if AWAY_OPEN.get() == dialog {
                AWAY_OPEN.set(HWND::default());
            }
            0
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_boxes_read_like_atoi() {
        assert_eq!(leading_number("180"), 180);
        assert_eq!(leading_number(" 42abc"), 42);
        assert_eq!(leading_number("abc"), 0);
        assert_eq!(leading_number("99999999999"), u32::MAX);
    }

    #[test]
    fn every_setting_control_names_a_setting() {
        for (_, setting) in SETTING_CONTROLS {
            let range = pt_core::Settings::range(setting).expect(setting);
            assert_eq!(is_check_box(setting), range == (0, 1), "{setting}");
        }
    }
}
