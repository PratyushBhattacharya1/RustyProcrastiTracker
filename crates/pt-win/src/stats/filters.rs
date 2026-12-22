//! The Statistics filter editor. It works on a snapshot until OK is pressed.

use pt_core::NodeId;
use pt_core::stats::Filter;
use pt_core::stats::timeline::{Hours, TimeInHours};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::{
    BST_CHECKED, BST_UNCHECKED, CheckDlgButton, IsDlgButtonChecked,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DialogBoxParamW, EndDialog, GWLP_USERDATA, GetDlgItem, GetWindowLongPtrW, IDCANCEL, IDOK,
    LB_ADDSTRING, LB_GETSEL, LB_SETSEL, SendMessageW, SetWindowLongPtrW, WM_COMMAND, WM_INITDIALOG,
};
use windows::core::HSTRING;

use crate::app;
use crate::controls::{combo_add, combo_select, combo_selected};
use crate::theme;
use crate::util::{instance, resource};

use super::{with, with_ref};

const IDD_FILTERS: u16 = 109;
const IDC_INCLUDE_TAGS: i32 = 1051;
const IDC_EXCLUDE_TAGS: i32 = 1052;
const IDC_PROGRAM: i32 = 1053;
const IDC_EXCLUDE_HIDDEN: i32 = 1054;
const IDC_CLEAR_FILTERS: i32 = 1055;
const IDC_HOURS_FROM: i32 = 1088;
const IDC_HOURS_TO: i32 = 1089;

/// The minutes between the times to choose from. The first list starts at 0:00, the
/// second ends with 24:00, and the two together mean the whole day.
const HOURS_STEP: u16 = 30;
const HOURS_CHOICES: u16 = 24 * 60 / HOURS_STEP;

struct Editor {
    filter: Filter,
    hours: Option<Hours>,
    tags: Vec<String>,
    programs: Vec<(NodeId, String)>,
}

pub(super) fn show(owner: HWND) {
    let Some(filter) = with_ref(|s| s.filter.clone()) else {
        return;
    };
    let Some((tags, programs)) = app::with(|app| {
        let tree = &app.db().tree;
        let tags = app
            .settings()
            .tags
            .iter()
            .map(|tag| tag.name.clone())
            .collect();
        let programs = tree
            .node(tree.root())
            .children()
            .iter()
            .map(|&id| (id, tree.node(id).name().to_owned()))
            .collect();
        (tags, programs)
    }) else {
        return;
    };
    let mut editor = Editor {
        hours: filter.hours.as_ref().map(|time| time.hours()),
        filter,
        tags,
        programs,
    };
    // SAFETY: the editor and its strings outlive the modal dialog. Neither App nor
    // Stats is borrowed while the dialog pumps messages.
    let result = unsafe {
        DialogBoxParamW(
            Some(instance()),
            resource(IDD_FILTERS),
            Some(owner),
            Some(proc),
            LPARAM((&mut editor as *mut Editor) as isize),
        )
    };
    if result == IDOK.0 as isize {
        with(|s| {
            s.filter.tags = editor.filter.tags;
            s.filter.program = editor.filter.program;
            s.filter.exclude_hidden = editor.filter.exclude_hidden;
            // Rendering works out the time in these hours.
            s.filter.hours = editor.hours.map(|hours| TimeInHours::unknown(hours).into());
            s.update_filter_controls();
            s.render();
        });
    }
}

fn control(dialog: HWND, id: i32) -> HWND {
    // SAFETY: retrieves a child from our dialog.
    unsafe { GetDlgItem(Some(dialog), id) }.unwrap_or_default()
}

fn select(list: HWND, index: isize, selected: bool) {
    // SAFETY: these are scalar arguments for our list box.
    unsafe {
        SendMessageW(
            list,
            LB_SETSEL,
            Some(WPARAM(usize::from(selected))),
            Some(LPARAM(index)),
        );
    }
}

fn checked(dialog: HWND, id: i32, state: bool) {
    // SAFETY: this check box belongs to our dialog.
    let _ = unsafe { CheckDlgButton(dialog, id, if state { BST_CHECKED } else { BST_UNCHECKED }) };
}

fn init(dialog: HWND, editor: &Editor) {
    for (id, selected) in [
        (IDC_INCLUDE_TAGS, &editor.filter.tags.include),
        (IDC_EXCLUDE_TAGS, &editor.filter.tags.exclude),
    ] {
        let list = control(dialog, id);
        for (index, name) in editor.tags.iter().enumerate() {
            let name = HSTRING::from(name);
            // SAFETY: the text outlives this synchronous call to our list.
            unsafe {
                SendMessageW(
                    list,
                    LB_ADDSTRING,
                    None,
                    Some(LPARAM(name.as_ptr() as isize)),
                )
            };
            if selected.contains(&index) {
                select(list, index as isize, true);
            }
        }
    }
    let program = control(dialog, IDC_PROGRAM);
    combo_add(program, "All programs");
    for (_, name) in &editor.programs {
        combo_add(program, name);
    }
    let index = editor
        .programs
        .iter()
        .position(|(id, _)| editor.filter.program == Some(*id));
    combo_select(program, index.map_or(0, |index| index + 1));
    checked(dialog, IDC_EXCLUDE_HIDDEN, editor.filter.exclude_hidden);
    for (id, first) in [(IDC_HOURS_FROM, 0), (IDC_HOURS_TO, 1)] {
        for choice in first..HOURS_CHOICES + first {
            let minute = choice * HOURS_STEP;
            let text = format!("{}:{:02}", minute / 60, minute % 60);
            combo_add(control(dialog, id), &text);
        }
    }
    show_hours(dialog, editor.hours);
    theme::attach(dialog);
}

fn show_hours(dialog: HWND, hours: Option<Hours>) {
    let (from, to) = hours.map_or((0, 24 * 60), |h| (h.from_minute(), h.to_minute()));
    combo_select(control(dialog, IDC_HOURS_FROM), (from / HOURS_STEP).into());
    combo_select(control(dialog, IDC_HOURS_TO), (to / HOURS_STEP - 1).into());
}

fn read_hours(dialog: HWND) -> Option<Hours> {
    let chosen = |id| u16::try_from(combo_selected(control(dialog, id))?).ok();
    let (from, to) = (chosen(IDC_HOURS_FROM)?, chosen(IDC_HOURS_TO)?);
    Hours::new(from * HOURS_STEP, (to + 1) * HOURS_STEP)
}

fn read(dialog: HWND, editor: &mut Editor) {
    for (id, selected) in [
        (IDC_INCLUDE_TAGS, &mut editor.filter.tags.include),
        (IDC_EXCLUDE_TAGS, &mut editor.filter.tags.exclude),
    ] {
        let list = control(dialog, id);
        selected.clear();
        for index in 0..editor.tags.len() {
            // SAFETY: this is a scalar message to our list box.
            if unsafe { SendMessageW(list, LB_GETSEL, Some(WPARAM(index)), None) }.0 > 0 {
                selected.insert(index);
            }
        }
    }
    editor.filter.program = combo_selected(control(dialog, IDC_PROGRAM))
        .and_then(|index| index.checked_sub(1))
        .and_then(|index| editor.programs.get(index))
        .map(|&(id, _)| id);
    // SAFETY: this check box belongs to our dialog.
    editor.filter.exclude_hidden = unsafe { IsDlgButtonChecked(dialog, IDC_EXCLUDE_HIDDEN) } == 1;
    editor.hours = read_hours(dialog);
}

extern "system" fn proc(dialog: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    match message {
        WM_INITDIALOG => {
            // SAFETY: the dialog's caller passed an Editor that outlives it.
            let editor = unsafe {
                SetWindowLongPtrW(dialog, GWLP_USERDATA, lparam.0);
                &*(lparam.0 as *const Editor)
            };
            init(dialog, editor);
            1
        }
        WM_COMMAND => {
            let id = i32::from(wparam.0 as u16);
            if id == IDOK.0 {
                // SAFETY: WM_INITDIALOG stored the caller's live Editor.
                let editor =
                    unsafe { &mut *(GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut Editor) };
                read(dialog, editor);
            } else if id == IDC_CLEAR_FILTERS {
                select(control(dialog, IDC_INCLUDE_TAGS), -1, false);
                select(control(dialog, IDC_EXCLUDE_TAGS), -1, false);
                combo_select(control(dialog, IDC_PROGRAM), 0);
                checked(dialog, IDC_EXCLUDE_HIDDEN, false);
                show_hours(dialog, None);
                return 1;
            }
            if id == IDOK.0 || id == IDCANCEL.0 {
                // SAFETY: ends this modal dialog.
                let _ = unsafe { EndDialog(dialog, id as isize) };
                return 1;
            }
            0
        }
        _ => 0,
    }
}
