//! The Edit menu, tree shortcuts, and actions on the selected nodes.

use pt_core::limits::Target;
use pt_core::stats::edit;
use pt_core::{NodeId, Tree};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_CONTROL;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateMenu, CreatePopupMenu, MB_DEFBUTTON2, MB_ICONEXCLAMATION,
    MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_OKCANCEL, MESSAGEBOX_STYLE, MF_POPUP,
    MF_SEPARATOR, MF_STRING, MessageBoxW, SM_CYMENU, SetMenu,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::app;
use crate::controls::{TrackingTip, list_focused, move_window, window_rect};
use crate::dialogs;

use super::{Stats, dpi_scale, key_down, with};

/// The Edit menu, numbered the way the tray menu is (two letters).
const MENU_SELECT_ALL: u16 = u16::from_be_bytes(*b"SA");
const MENU_APPLY_TAG: u16 = u16::from_be_bytes(*b"AT");
const MENU_OVERRIDE: u16 = u16::from_be_bytes(*b"MO");
const MENU_RANGE_OVERRIDE: u16 = u16::from_be_bytes(*b"RO");
const MENU_RANGE_DELETE: u16 = u16::from_be_bytes(*b"RD");
const MENU_HIDE: u16 = u16::from_be_bytes(*b"HI");
const MENU_UNHIDE: u16 = u16::from_be_bytes(*b"UH");
const MENU_MERGE_SUBSTRING: u16 = u16::from_be_bytes(*b"MS");
const MENU_MERGE: u16 = u16::from_be_bytes(*b"MG");
const MENU_DELETE: u16 = u16::from_be_bytes(*b"DL");
const MENU_LIMIT: u16 = u16::from_be_bytes(*b"LI");

fn message_box(owner: HWND, text: &str, title: &str, style: MESSAGEBOX_STYLE) -> i32 {
    // SAFETY: both strings outlive the call.
    unsafe {
        MessageBoxW(
            Some(owner),
            &HSTRING::from(text),
            &HSTRING::from(title),
            style,
        )
    }
    .0
}

/// Adds the Edit menu, which lists the tree's keys, and the tip that explains each item.
pub(super) fn create_edit_menu(dialog: HWND) -> Option<TrackingTip> {
    // SAFETY: the menus are attached to the dialog, which destroys them with it; the
    // strings are literals.
    unsafe {
        let edit = CreatePopupMenu().ok()?;
        for (id, text) in [
            (Some(MENU_SELECT_ALL), w!("Select &All\tCtrl+A")),
            (None, PCWSTR::null()),
            (Some(MENU_APPLY_TAG), w!("Apply &Tag to Nodes\tT")),
            (Some(MENU_LIMIT), w!("Set Daily &Limit...")),
            (Some(MENU_OVERRIDE), w!("Manual &Override...\tCtrl+C")),
            (
                Some(MENU_RANGE_OVERRIDE),
                w!("Manual Override in Date Range..."),
            ),
            (Some(MENU_HIDE), w!("&Hide\tCtrl+H")),
            (Some(MENU_UNHIDE), w!("&Unhide\tCtrl+U")),
            (None, PCWSTR::null()),
            (
                Some(MENU_MERGE_SUBSTRING),
                w!("Merge &Substring Siblings\tCtrl+P"),
            ),
            (Some(MENU_MERGE), w!("&Merge Nodes\tCtrl+M")),
            (None, PCWSTR::null()),
            (Some(MENU_DELETE), w!("&Delete Nodes...")),
            (Some(MENU_RANGE_DELETE), w!("Delete Time in Date Range...")),
        ] {
            let _ = match id {
                Some(id) => AppendMenuW(edit, MF_STRING, usize::from(id), text),
                None => AppendMenuW(edit, MF_SEPARATOR, 0, PCWSTR::null()),
            };
        }
        let bar = CreateMenu().ok()?;
        let _ = AppendMenuW(bar, MF_POPUP, edit.0 as usize, w!("&Edit"));
        let _ = SetMenu(dialog, Some(bar));
        // The menu takes its height out of the client area, which the template's
        // controls are laid out against, so the window grows by as much.
        let r = window_rect(dialog);
        let menu_height = GetSystemMetricsForDpi(SM_CYMENU, GetDpiForWindow(dialog));
        move_window(
            dialog,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top + menu_height,
        );
    }
    TrackingTip::new(dialog, dpi_scale(dialog, 400))
}

pub(super) fn menu_tip(id: u16) -> Option<&'static str> {
    Some(match id {
        MENU_SELECT_ALL => {
            "Selects every node the tree is currently showing. Nodes folded away inside a \
             collapsed parent are not included."
        }
        MENU_APPLY_TAG => {
            "Gives every selected node the tag that is highlighted in the tag list below.\r\n\
             Warning: irreversible, the tags it replaces are not remembered."
        }
        MENU_LIMIT => {
            "Asks for a time to spend a day on each selected node, with everything below it. A \
             notification tells you when it is reached."
        }
        MENU_OVERRIDE => {
            "Scales the time recorded on every selected node by a percentage, for correcting \
             time that was tracked wrongly.\r\nWarning: irreversible."
        }
        MENU_RANGE_OVERRIDE => "Scales active time in the selected branches on the dates shown.",
        MENU_RANGE_DELETE => "Removes day records in the selected branches on the dates shown.",
        MENU_HIDE => {
            "Takes every selected node out of the tree. They can be brought back with Unhide \
             on a node above them."
        }
        MENU_UNHIDE => "Brings back everything hidden below the selected nodes.",
        MENU_MERGE_SUBSTRING => {
            "Merges the siblings whose name contains the selected node's name into it, for \
             names that only differ by what got appended to them. Needs exactly one node \
             selected.\r\nWarning: irreversible, the siblings are deleted."
        }
        MENU_MERGE => {
            "Merges all selected nodes into whichever of them was added to most recently, for \
             one app or site that has been recorded under several names.\r\nWarning: \
             irreversible, the other nodes are deleted."
        }
        MENU_DELETE => {
            "Removes every selected node and everything below it from the database, with all \
             the time recorded on any of it.\r\nWarning: irreversible, and it covers every \
             date rather than just the range in view."
        }
        _ => return None,
    })
}

/// Handles Edit menu commands. Returns whether the menu owns the command.
pub(super) fn command(dialog: HWND, id: u16) -> bool {
    match id {
        MENU_APPLY_TAG => apply_tag(),
        MENU_SELECT_ALL => {
            with(Stats::select_all);
        }
        MENU_LIMIT => limit_selection(dialog),
        MENU_OVERRIDE => scale_selection(dialog),
        MENU_RANGE_OVERRIDE => edit_in_range(dialog, false),
        MENU_RANGE_DELETE => edit_in_range(dialog, true),
        MENU_HIDE => edit_selection(edit::hide),
        MENU_UNHIDE => edit_selection(edit::unhide),
        MENU_MERGE_SUBSTRING => merge_substring_siblings(dialog),
        MENU_MERGE => merge_selection(dialog),
        MENU_DELETE => delete_selection(dialog),
        _ => return false,
    }
    true
}

/// The selected nodes that are still in the tree, as the tree lists them.
fn live_selection() -> Option<Vec<NodeId>> {
    still_there(with(|s| s.selected_nodes()).flatten()?)
}

/// The nodes that are still in the tree.
fn still_there(nodes: Vec<NodeId>) -> Option<Vec<NodeId>> {
    app::with(|app| {
        let tree = &app.db().tree;
        nodes
            .into_iter()
            .filter(|&n| tree.get(n).is_some())
            .collect()
    })
}

/// Runs an edit on the selected nodes, and shows the result if it changed anything.
fn edit_selection(f: impl FnOnce(&mut Tree, &[NodeId]) -> bool) {
    if let Some(nodes) = live_selection() {
        edit_nodes(&nodes, f);
    }
}

/// Runs an edit on nodes, and shows the result if it changed anything.
fn edit_nodes(nodes: &[NodeId], f: impl FnOnce(&mut Tree, &[NodeId]) -> bool) {
    if app::with(|app| f(&mut app.db_mut().tree, nodes)) == Some(true) {
        with(Stats::render);
    }
}

pub(super) fn apply_tag() {
    let Some(tag) = with(|s| list_focused(s.tags)).flatten() else {
        return;
    };
    apply_tag_index(tag);
}

pub(super) fn apply_tag_index(tag: usize) {
    if app::with(|app| tag < app.settings().tags.len()) == Some(true) {
        edit_selection(|tree, nodes| edit::apply_tag(tree, nodes, tag));
    }
}

pub(super) fn limit_selection(dialog: HWND) {
    let Some(nodes) = live_selection() else {
        return;
    };
    if nodes.is_empty() {
        message_box(
            dialog,
            "This sets a daily limit on the selected nodes, so it needs a selection to work on.",
            "Set Daily Limit",
            MB_OK | MB_ICONEXCLAMATION,
        );
        return;
    }
    let targets: Vec<Target> = nodes.into_iter().map(Target::Node).collect();
    crate::limits::ask(dialog, &targets);
}

fn scale_selection(dialog: HWND) {
    let Some(nodes) = live_selection() else {
        return;
    };
    // Nodes without any time of their own have nothing to scale.
    if app::with(|app| edit::has_own_time(&app.db().tree, &nodes)) != Some(true) {
        return;
    }
    let Some(text) = dialogs::input(
        dialog,
        "Manual Override",
        "Enter percentage to scale the selected nodes by (100 = no change)",
        "100",
    ) else {
        return;
    };
    let Some(percent) = edit::parse_scale_percent(&text) else {
        return;
    };
    // A dialog opened over the question holds up the answer until it closes too. The
    // answer is for what was selected when this asked, not for what is by then.
    if let Some(nodes) = still_there(nodes) {
        edit_nodes(&nodes, |tree, nodes| edit::scale_time(tree, nodes, percent));
    }
}

/// Capture the dates and selection before opening the modal dialog.
fn edit_in_range(dialog: HWND, delete: bool) {
    let Some(nodes) = live_selection() else {
        return;
    };
    if nodes.is_empty() {
        let (text, title) = if delete {
            (
                "This deletes time from the selected nodes, so it needs a selection to work on.",
                "Delete Time in Date Range",
            )
        } else {
            (
                "This scales the time of the selected nodes, so it needs a selection to work on.",
                "Manual Override in Date Range",
            )
        };
        message_box(dialog, text, title, MB_OK | MB_ICONEXCLAMATION);
        return;
    }
    let Some(filter) = with(|s| s.filter.clone()) else {
        return;
    };
    let (first, last) = (filter.first, filter.last);
    if first > last {
        return;
    }
    if filter.hours.is_some() {
        message_box(
            dialog,
            "This would change whole days, but the view only shows some hours of them. \
             Clear the time of day in Filters first.",
            "Edit Time in Date Range",
            MB_OK | MB_ICONINFORMATION,
        );
        return;
    }
    let changed = if delete {
        let confirmed = message_box(
            dialog,
            &format!(
                "Remove day records matching the view filters in the selected branches \
                 from {first} through {last}?\r\n\r\nThis cannot be undone."
            ),
            "Delete Time in Date Range",
            MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2,
        );
        confirmed == 1
            && app::with(|app| edit::delete_time_in_range(&mut app.db_mut().tree, &nodes, &filter))
                == Some(true)
    } else {
        let Some(text) = dialogs::input(
            dialog,
            "Manual Override in Date Range",
            &format!(
                "Scale matching time, {first} to {last}.\r\n\
                 Enter percentage (100 = no change)."
            ),
            "100",
        ) else {
            return;
        };
        let Some(percent) = edit::parse_scale_percent(&text) else {
            return;
        };
        app::with(|app| edit::scale_time_in_range(&mut app.db_mut().tree, &nodes, &filter, percent))
            == Some(true)
    };
    if changed {
        with(Stats::render);
    }
}

/// Merging in the siblings deletes them, and they may well be selected themselves, so
/// this one only ever runs on a single node.
fn merge_substring_siblings(dialog: HWND) {
    let Some(nodes) = live_selection() else {
        return;
    };
    let &[node] = nodes.as_slice() else {
        message_box(
            dialog,
            "This merges the siblings whose name contains the selected node's name into it, \
             so it needs exactly one node selected.",
            "Merge Substring Siblings",
            MB_OK | MB_ICONEXCLAMATION,
        );
        return;
    };
    app::with(|app| edit::merge_substring_siblings(&mut app.db_mut().tree, node));
    with(|s| {
        s.select_only(Some(node));
        s.render();
    });
}

fn merge_selection(dialog: HWND) {
    let Some(nodes) = live_selection() else {
        return;
    };
    let merged = app::with(|app| edit::merge_nodes(&mut app.db_mut().tree, &nodes)).flatten();
    let Some(merged) = merged else {
        message_box(
            dialog,
            "This merges all selected nodes into the one of them that was added to most \
             recently, so it needs two or more nodes selected.",
            "Merge Nodes",
            MB_OK | MB_ICONEXCLAMATION,
        );
        return;
    };
    if merged.merged > 0 {
        with(|s| {
            s.select_only(Some(merged.target));
            s.render();
        });
    }
}

/// Takes the selected nodes out of the database along with everything below them. The
/// tracker adds a node back the next time that app or site comes up, so what this loses
/// for good is the time that was on them.
fn delete_selection(dialog: HWND) {
    let Some(nodes) = live_selection() else {
        return;
    };
    let doomed = app::with(|app| edit::deletion(&app.db().tree, &nodes)).unwrap_or_default();
    if doomed.is_empty() {
        message_box(
            dialog,
            "This deletes the selected nodes, so it needs a selection to work on.",
            "Delete Nodes",
            MB_OK | MB_ICONEXCLAMATION,
        );
        return;
    }
    // The message box runs a message loop, so the tracker can run while it is up. It only
    // ever adds nodes, which leaves the ones picked above where they were.
    let answer = message_box(
        dialog,
        &edit::deletion_question(doomed.len()),
        "Delete Nodes",
        MB_OKCANCEL | MB_ICONWARNING,
    );
    if answer != 1 {
        return;
    }
    app::with(|app| {
        let tree = &mut app.db_mut().tree;
        let live: Vec<NodeId> = doomed
            .into_iter()
            .filter(|&n| tree.get(n).is_some())
            .collect();
        edit::delete(tree, &live)
    });
    with(|s| {
        s.select_only(None);
        s.render();
    });
}

/// The tree's keys for the Edit menu. Returns nonzero for keys it used, which keeps them
/// out of the tree's search by typing.
pub(super) fn tree_key(dialog: HWND, key: u16) -> isize {
    if key_down(VK_CONTROL) {
        match key {
            k if k == u16::from(b'C') => scale_selection(dialog),
            k if k == u16::from(b'H') => edit_selection(edit::hide),
            k if k == u16::from(b'U') => edit_selection(edit::unhide),
            k if k == u16::from(b'P') => merge_substring_siblings(dialog),
            k if k == u16::from(b'M') => merge_selection(dialog),
            _ => return 0,
        }
        return 1;
    }
    if key == u16::from(b'T') {
        apply_tag();
        return 1;
    }
    0
}

impl Stats {
    pub(super) fn show_menu_tip(&self, text: Option<&str>) {
        if let Some(tip) = &self.tip {
            tip.show(text);
        }
    }
}
