//! The ordered list of tracking rules, and the editor for one rule.

use std::cell::Cell;

use pt_core::rules::{Field, Rule, Rules};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::EM_SETLIMITTEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    DialogBoxParamW, EndDialog, GWLP_USERDATA, GetDlgItem, GetDlgItemTextW, GetWindowLongPtrW,
    IDCANCEL, IDOK, LB_ADDSTRING, LB_GETCURSEL, LB_RESETCONTENT, LB_SETCURSEL, MB_ICONWARNING,
    MB_OK, SendMessageW, SetDlgItemTextW, SetWindowLongPtrW, WM_COMMAND, WM_INITDIALOG,
};
use windows::core::HSTRING;

use crate::controls::{combo_add, combo_select, combo_selected};
use crate::theme;
use crate::util::{from_wide, instance, message, resource};

const IDD_TRACKING_RULES: u16 = 110;
const IDD_TRACKING_RULE: u16 = 111;
const RULES_LIST: i32 = 1060;
const ADD: i32 = 1061;
const EDIT: i32 = 1062;
const REMOVE: i32 = 1063;
const UP: i32 = 1064;
const DOWN: i32 = 1065;
const KIND: i32 = 1066;
const PATTERN: i32 = 1067;
const REPLACEMENT: i32 = 1068;
const SAMPLE: i32 = 1069;
const TEST: i32 = 1070;
const RESULT: i32 = 1071;
const SAMPLE_LABEL: i32 = 1072;
const MAX_INPUT: usize = 4096;
const KINDS: [&str; 3] = ["Rewrite title", "Exclude program", "Exclude title"];

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
}

struct Editor {
    rules: Vec<Rule>,
    compiled: Option<Rules>,
}

pub fn show(owner: HWND) {
    let Some(rules) = crate::app::with(|app| app.settings().rules.clone()) else {
        return;
    };
    if OPEN.replace(true) {
        return;
    }
    let mut editor = Editor {
        rules,
        compiled: None,
    };
    // SAFETY: the resource and callback are ours, and editor outlives the modal dialog.
    unsafe {
        DialogBoxParamW(
            Some(instance()),
            resource(IDD_TRACKING_RULES),
            Some(owner),
            Some(list_proc),
            LPARAM((&mut editor as *mut Editor) as isize),
        );
    }
    OPEN.set(false);
    if let Some(compiled) = editor.compiled {
        crate::app::with(|app| app.set_tracking_rules(editor.rules, compiled));
    }
}

fn control(dialog: HWND, id: i32) -> HWND {
    // SAFETY: gets a child of this dialog.
    unsafe { GetDlgItem(Some(dialog), id) }.unwrap_or_default()
}

fn send(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: callers use these messages with their required parameters.
    unsafe { SendMessageW(hwnd, msg, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0 }
}

fn kind(rule: &Rule) -> usize {
    match rule {
        Rule::Rewrite { .. } => 0,
        Rule::Exclude {
            field: Field::Program,
            ..
        } => 1,
        Rule::Exclude {
            field: Field::Title,
            ..
        } => 2,
    }
}

fn parts(rule: &Rule) -> (&str, &str) {
    match rule {
        Rule::Rewrite {
            pattern,
            replacement,
        } => (pattern, replacement),
        Rule::Exclude { pattern, .. } => (pattern, ""),
    }
}

fn refresh(dialog: HWND, rules: &[Rule], index: Option<usize>) {
    let list = control(dialog, RULES_LIST);
    send(list, LB_RESETCONTENT, 0, 0);
    for rule in rules {
        let (pattern, replacement) = parts(rule);
        let label = KINDS[kind(rule)];
        let row = match rule {
            Rule::Rewrite { .. } => format!("{label}: {pattern} -> {replacement}"),
            Rule::Exclude { .. } => format!("{label}: {pattern}"),
        };
        let wide = HSTRING::from(row);
        // LB_ADDSTRING copies the text during this call.
        send(list, LB_ADDSTRING, 0, wide.as_ptr() as isize);
    }
    if let Some(index) = index {
        send(list, LB_SETCURSEL, index, 0);
    }
}

extern "system" fn list_proc(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        // SAFETY: show passed a pointer to the Editor, which outlives the dialog.
        let editor = unsafe {
            SetWindowLongPtrW(dialog, GWLP_USERDATA, lp.0);
            &*(lp.0 as *const Editor)
        };
        refresh(
            dialog,
            &editor.rules,
            (!editor.rules.is_empty()).then_some(0),
        );
        theme::attach(dialog);
        return 1;
    }
    if msg != WM_COMMAND {
        return 0;
    }
    let id = i32::from(wp.0 as u16);
    let index = usize::try_from(send(control(dialog, RULES_LIST), LB_GETCURSEL, 0, 0)).ok();
    // SAFETY: the pointer was supplied at initialization and lives until EndDialog.
    let editor = unsafe { GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut Editor };
    if editor.is_null() {
        return 0;
    }
    if id == IDOK.0 {
        // SAFETY: the editor is live. End the borrow before showing any modal warning.
        let compiled = Rules::compile(unsafe { &(*editor).rules });
        match compiled {
            Ok(compiled) => {
                // SAFETY: the editor is live and this is its dialog.
                unsafe {
                    (*editor).compiled = Some(compiled);
                    let _ = EndDialog(dialog, 1);
                }
            }
            Err(error) => {
                message(Some(dialog), &error, MB_ICONWARNING | MB_OK);
            }
        }
        return 1;
    }
    if id == IDCANCEL.0 {
        // SAFETY: closes this modal dialog.
        let _ = unsafe { EndDialog(dialog, 0) };
        return 1;
    }
    if id == ADD || id == EDIT {
        let initial = if id == EDIT {
            // SAFETY: clone before opening the child dialog so it can pump messages.
            let rules = unsafe { &(*editor).rules };
            let Some(rule) = index.and_then(|i| rules.get(i)).cloned() else {
                return 1;
            };
            rule
        } else {
            Rule::Rewrite {
                pattern: String::new(),
                replacement: String::new(),
            }
        };
        if let Some(rule) = edit_rule(dialog, initial) {
            // SAFETY: the child dialog is closed and the editor is still live.
            let rules = unsafe { &mut (*editor).rules };
            if let Some(i) = index.filter(|&i| id == EDIT && i < rules.len()) {
                rules[i] = rule;
                refresh(dialog, rules, Some(i));
            } else if id == ADD {
                rules.push(rule);
                refresh(dialog, rules, Some(rules.len() - 1));
            }
        }
        return 1;
    }
    let Some(i) = index else { return 0 };
    // SAFETY: the Editor is live, and no modal dialog is opened while borrowing its rules.
    let rules = unsafe { &mut (*editor).rules };
    if i >= rules.len() {
        return 0;
    }
    let next = match id {
        REMOVE => {
            rules.remove(i);
            if rules.is_empty() {
                refresh(dialog, rules, None);
                return 1;
            }
            i.min(rules.len() - 1)
        }
        UP if i > 0 => {
            rules.swap(i, i - 1);
            i - 1
        }
        DOWN if i + 1 < rules.len() => {
            rules.swap(i, i + 1);
            i + 1
        }
        _ => return 0,
    };
    refresh(dialog, rules, Some(next));
    1
}

struct RuleEditor {
    initial: Rule,
    accepted: Option<Rule>,
}

fn edit_rule(owner: HWND, initial: Rule) -> Option<Rule> {
    let mut editor = RuleEditor {
        initial,
        accepted: None,
    };
    // SAFETY: the resource and callback are ours, and editor outlives the modal dialog.
    unsafe {
        DialogBoxParamW(
            Some(instance()),
            resource(IDD_TRACKING_RULE),
            Some(owner),
            Some(rule_proc),
            LPARAM((&mut editor as *mut RuleEditor) as isize),
        );
    }
    editor.accepted
}

fn text(dialog: HWND, id: i32) -> String {
    let mut buf = [0u16; MAX_INPUT + 1];
    // SAFETY: buf is a valid buffer to fill, and the edit box has a matching limit.
    unsafe { GetDlgItemTextW(dialog, id, &mut buf) };
    from_wide(&buf)
}

fn set_text(dialog: HWND, id: i32, value: &str) {
    // SAFETY: the text lives until the control copies it.
    let _ = unsafe { SetDlgItemTextW(dialog, id, &HSTRING::from(value)) };
}

fn update_fields(dialog: HWND) {
    let selected = combo_selected(control(dialog, KIND));
    let sample_label = if selected == Some(1) {
        "&Program name"
    } else {
        "Sam&ple title"
    };
    set_text(dialog, SAMPLE_LABEL, sample_label);
    // SAFETY: this edit box is a child of the dialog.
    let _ = unsafe { EnableWindow(control(dialog, REPLACEMENT), selected == Some(0)) };
}

extern "system" fn rule_proc(dialog: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        // SAFETY: edit_rule passed this pointer and keeps it alive for the dialog.
        let editor = unsafe {
            SetWindowLongPtrW(dialog, GWLP_USERDATA, lp.0);
            &*(lp.0 as *const RuleEditor)
        };
        let combo = control(dialog, KIND);
        for label in KINDS {
            combo_add(combo, label);
        }
        combo_select(combo, kind(&editor.initial));
        for id in [PATTERN, REPLACEMENT, SAMPLE] {
            send(control(dialog, id), EM_SETLIMITTEXT, MAX_INPUT, 0);
        }
        let (pattern, replacement) = parts(&editor.initial);
        set_text(dialog, PATTERN, pattern);
        set_text(dialog, REPLACEMENT, replacement);
        update_fields(dialog);
        theme::attach(dialog);
        return 1;
    }
    if msg != WM_COMMAND {
        return 0;
    }
    let id = i32::from(wp.0 as u16);
    if id == KIND {
        update_fields(dialog);
        return 1;
    }
    if id == IDCANCEL.0 {
        // SAFETY: closes this modal dialog.
        let _ = unsafe { EndDialog(dialog, 0) };
        return 1;
    }
    if id != TEST && id != IDOK.0 {
        return 0;
    }
    let pattern = text(dialog, PATTERN);
    let selected = combo_selected(control(dialog, KIND)).unwrap_or(0);
    let rule = match selected {
        1 => Rule::Exclude {
            field: Field::Program,
            pattern,
        },
        2 => Rule::Exclude {
            field: Field::Title,
            pattern,
        },
        _ => Rule::Rewrite {
            pattern,
            replacement: text(dialog, REPLACEMENT),
        },
    };
    let compiled = match Rules::compile(std::slice::from_ref(&rule)) {
        Ok(compiled) => compiled,
        Err(error) => {
            set_text(dialog, RESULT, &error.replace('\n', "\r\n"));
            return 1;
        }
    };
    if id == TEST {
        let sample = text(dialog, SAMPLE);
        let result = if selected == 1 {
            compiled.title(&sample, "")
        } else {
            compiled.title("", &sample)
        };
        let preview = match result {
            None => "Excluded",
            Some(_) if selected != 0 => "Kept",
            Some(ref title) => title,
        };
        set_text(dialog, RESULT, preview);
    } else {
        // SAFETY: the editor pointer was stored at initialization, and is live until
        // this modal call returns.
        unsafe {
            let editor = GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut RuleEditor;
            (*editor).accepted = Some(rule);
            let _ = EndDialog(dialog, 1);
        }
    }
    1
}
