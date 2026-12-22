//! The ordered list of tracking rules, and the editor for one rule.

use std::cell::Cell;

use pt_core::rules::{Field, Rule, Rules, TagMatch};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::{
    BST_CHECKED, CheckDlgButton, EM_SETLIMITTEXT, IsDlgButtonChecked,
};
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
const TARGET_TAG: i32 = 1073;
const TAG_EXISTING: i32 = 1074;
const MAX_INPUT: usize = 4096;
const KINDS: [&str; 6] = [
    "Rewrite title",
    "Exclude program",
    "Exclude title",
    "Tag by substring",
    "Tag by regex",
    "Keep program active",
];

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
}

struct Editor {
    rules: Vec<Rule>,
    tags: Vec<String>,
    compiled: Option<Rules>,
    tag_existing: bool,
}

pub fn show(owner: HWND) {
    let Some((rules, tags)) = crate::app::with(|app| {
        let settings = app.settings();
        (
            settings.rules.clone(),
            settings.tags.iter().map(|tag| tag.name.clone()).collect(),
        )
    }) else {
        return;
    };
    if OPEN.replace(true) {
        return;
    }
    let mut editor = Editor {
        rules,
        tags,
        compiled: None,
        tag_existing: false,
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
        let applied = crate::app::with(|app| {
            let tags_match = app
                .settings()
                .tags
                .iter()
                .map(|tag| &tag.name)
                .eq(&editor.tags);
            if !tags_match
                && editor
                    .rules
                    .iter()
                    .any(|rule| matches!(rule, Rule::Tag { .. }))
            {
                return false;
            }
            app.set_tracking_rules(editor.rules, compiled, editor.tag_existing);
            true
        });
        if applied == Some(false) {
            message(
                Some(owner),
                "Tags changed while the editor was open. Reopen Tracking Rules to try again.",
                MB_ICONWARNING | MB_OK,
            );
        } else if applied == Some(true) && editor.tag_existing {
            crate::stats::data_changed();
        }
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
        Rule::Tag {
            mode: TagMatch::Substring,
            ..
        } => 3,
        Rule::Tag {
            mode: TagMatch::Regex,
            ..
        } => 4,
        Rule::ActiveProgram { .. } => 5,
    }
}

fn parts(rule: &Rule) -> (&str, &str) {
    match rule {
        Rule::Rewrite {
            pattern,
            replacement,
        } => (pattern, replacement),
        Rule::Exclude { pattern, .. }
        | Rule::Tag { pattern, .. }
        | Rule::ActiveProgram { pattern } => (pattern, ""),
    }
}

fn refresh(dialog: HWND, rules: &[Rule], tags: &[String], index: Option<usize>) {
    let list = control(dialog, RULES_LIST);
    send(list, LB_RESETCONTENT, 0, 0);
    for rule in rules {
        let (pattern, replacement) = parts(rule);
        let label = KINDS[kind(rule)];
        let row = match rule {
            Rule::Rewrite { .. } => format!("{label}: {pattern} -> {replacement}"),
            Rule::Exclude { .. } | Rule::ActiveProgram { .. } => format!("{label}: {pattern}"),
            Rule::Tag { slot, .. } => {
                let name = tags.get(*slot).map_or("Missing tag", String::as_str);
                format!("{label}: {pattern} -> {name}")
            }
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
            &editor.tags,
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
                    (*editor).tag_existing =
                        IsDlgButtonChecked(dialog, TAG_EXISTING) == BST_CHECKED.0;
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
        // SAFETY: take a copy before the child dialog pumps messages.
        let tags = unsafe { (*editor).tags.clone() };
        if let Some(rule) = edit_rule(dialog, initial, tags) {
            if matches!(rule, Rule::Tag { .. }) {
                // SAFETY: this is the checkbox in the outer dialog.
                let _ = unsafe { CheckDlgButton(dialog, TAG_EXISTING, BST_CHECKED) };
            }
            // SAFETY: the child dialog is closed and the editor is still live.
            let (rules, tags) = unsafe { (&mut (*editor).rules, &(*editor).tags) };
            if let Some(i) = index.filter(|&i| id == EDIT && i < rules.len()) {
                rules[i] = rule;
                refresh(dialog, rules, tags, Some(i));
            } else if id == ADD {
                rules.push(rule);
                refresh(dialog, rules, tags, Some(rules.len() - 1));
            }
        }
        return 1;
    }
    let Some(i) = index else { return 0 };
    // SAFETY: the Editor is live, and no modal dialog is opened while borrowing its rules.
    let (rules, tags) = unsafe { (&mut (*editor).rules, &(*editor).tags) };
    if i >= rules.len() {
        return 0;
    }
    let next = match id {
        REMOVE => {
            rules.remove(i);
            if rules.is_empty() {
                refresh(dialog, rules, tags, None);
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
    refresh(dialog, rules, tags, Some(next));
    1
}

struct RuleEditor {
    initial: Rule,
    tags: Vec<String>,
    accepted: Option<Rule>,
}

fn edit_rule(owner: HWND, initial: Rule, tags: Vec<String>) -> Option<Rule> {
    let mut editor = RuleEditor {
        initial,
        tags,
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
    let sample_label = if matches!(selected, Some(1 | 5)) {
        "&Program name"
    } else if matches!(selected, Some(3 | 4)) {
        "Sam&ple node name"
    } else {
        "Sam&ple title"
    };
    set_text(dialog, SAMPLE_LABEL, sample_label);
    // SAFETY: this edit box is a child of the dialog.
    unsafe {
        let _ = EnableWindow(control(dialog, REPLACEMENT), selected == Some(0));
        let _ = EnableWindow(control(dialog, TARGET_TAG), matches!(selected, Some(3 | 4)));
    }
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
        let target = control(dialog, TARGET_TAG);
        combo_add(target, "Choose a tag");
        for tag in editor.tags.iter().skip(1) {
            combo_add(target, tag);
        }
        let slot = match editor.initial {
            Rule::Tag { slot, .. } => slot,
            _ => 0,
        };
        combo_select(target, slot);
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
        5 => Rule::ActiveProgram { pattern },
        3 | 4 => Rule::Tag {
            mode: if selected == 3 {
                TagMatch::Substring
            } else {
                TagMatch::Regex
            },
            pattern,
            slot: combo_selected(control(dialog, TARGET_TAG)).unwrap_or(0),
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
    // SAFETY: stored at initialization and live until the modal call returns.
    let editor = unsafe { GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut RuleEditor };
    if id == TEST {
        let sample = text(dialog, SAMPLE);
        if matches!(selected, 3 | 4) {
            // SAFETY: the editor still owns its tag names.
            let tags = unsafe { &(*editor).tags };
            let label = compiled
                .tag_for_name(&sample, tags.len())
                .map_or("No matching tag", |i| tags[i].as_str());
            set_text(dialog, RESULT, label);
            return 1;
        }
        if selected == 5 {
            let label = if compiled.active_program(&sample) {
                "Always active"
            } else {
                "Normal idle rules"
            };
            set_text(dialog, RESULT, label);
            return 1;
        }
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
            (*editor).accepted = Some(rule);
            let _ = EndDialog(dialog, 1);
        }
    }
    1
}
