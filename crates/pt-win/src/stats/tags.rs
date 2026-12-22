//! Tag editing and the context menus for the tag list and the statistics tree.

use std::cell::Cell;

use pt_core::limits::Target;
use pt_core::{Rgb, Tag};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, FillRect,
    GetDC, ReleaseDC, ScreenToClient, SelectObject,
};
use windows::Win32::UI::Controls::Dialogs::{CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW};
use windows::Win32::UI::Controls::{
    HIMAGELIST, ILC_COLOR32, ImageList_Add, ImageList_Create, ImageList_Destroy,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, HMENU, IDOK, MB_ICONEXCLAMATION, MB_ICONWARNING,
    MB_OK, MB_OKCANCEL, MF_POPUP, MF_SEPARATOR, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::app;
use crate::controls::{
    Brush, list_clear, list_edit_label, list_focused, list_hit, list_insert, list_rect,
    list_select, list_set_images, tree_caret, tree_hit, tree_item, tree_item_rect, tree_select,
};
use crate::dialogs;
use crate::util::message;

use super::{MAIN, SETTING_SELECTION, Stats, dpi_scale, menu, with, with_ref};

const ADD: usize = 1;
const RENAME: usize = 2;
const COLOR: usize = 3;
const REMOVE: usize = 4;
const FOCUS_GRAPH: usize = 5;
const LIMIT: usize = 6;
const FIRST_TAG: usize = 10;

thread_local! {
    static CUSTOM_COLORS: Cell<[COLORREF; 16]> = const { Cell::new([COLORREF(0xFFFFFF); 16]) };
}

pub(super) fn add(dialog: HWND) {
    let Some(name) = dialogs::input(dialog, "Add Tag", "Tag name", "") else {
        return;
    };
    let added = app::with(|app| app.db_mut().add_tag(&name, Rgb::new(116, 179, 205))).flatten();
    if let Some(index) = added {
        with(|s| {
            s.sync_tags(Some(index));
            s.render();
        });
    } else {
        message(
            Some(dialog),
            "Enter a unique tag name.",
            MB_OK | MB_ICONEXCLAMATION,
        );
    }
}

pub(super) fn rename_focused() {
    if let Some((list, index)) =
        with_ref(|s| list_focused(s.tags).map(|index| (s.tags, index))).flatten()
    {
        rename(list, index);
    }
}

fn rename(list: HWND, index: usize) {
    // SAFETY: this list belongs to the statistics dialog.
    let _ = unsafe { SetFocus(Some(list)) };
    list_edit_label(list, index);
}

/// Where the tag `name`, which was in slot `index`, is now. A dialog opened over a question
/// about it holds up the answer, and tags can be removed or renamed until that arrives.
fn slot_now(tags: &[Tag], index: usize, name: &str) -> Option<usize> {
    if tags.get(index).is_some_and(|tag| tag.name == name) {
        return Some(index);
    }
    tags.iter().position(|tag| tag.name == name)
}

fn recolor(dialog: HWND, index: usize) {
    let Some(Tag { name, color, .. }) =
        app::with(|app| app.settings().tags.get(index).cloned()).flatten()
    else {
        return;
    };
    let mut custom = CUSTOM_COLORS.get();
    let mut choice = CHOOSECOLORW {
        lStructSize: size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: dialog,
        rgbResult: COLORREF(color.to_colorref()),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_FULLOPEN | CC_RGBINIT,
        ..Default::default()
    };
    // SAFETY: the structure and its 16 custom colors outlive the modal dialog.
    let picked = unsafe { ChooseColorW(&mut choice) }.as_bool();
    CUSTOM_COLORS.set(custom);
    if picked {
        app::with(|app| {
            let tags = &mut app.db_mut().settings.tags;
            if let Some(index) = slot_now(tags, index, &name) {
                tags[index].color = Rgb::from_colorref(choice.rgbResult.0);
            }
        });
        refresh();
    }
}

fn swap_colors(first: usize, second: usize) {
    app::with(|app| {
        let catalog = &mut app.db_mut().settings.tags;
        if let Ok([a, b]) = catalog.get_disjoint_mut([first, second]) {
            std::mem::swap(&mut a.color, &mut b.color);
        }
    });
    refresh();
}

fn remove(dialog: HWND, index: usize) {
    let Some(name) =
        app::with(|app| app.settings().tags.get(index).map(|tag| tag.name.clone())).flatten()
    else {
        return;
    };
    let answer = message(
        Some(dialog),
        "Remove this tag? Its nodes will inherit the tag of their parent.",
        MB_OKCANCEL | MB_ICONWARNING,
    );
    if answer != IDOK {
        return;
    }
    let removed = app::with(|app| {
        let index = slot_now(&app.settings().tags, index, &name)?;
        app.remove_tag(index).then_some(index)
    });
    let Some(index) = removed.flatten() else {
        return;
    };
    with(|s| {
        s.filter.tags.remove_slot(index);
        s.sync_tags(Some(index.saturating_sub(1)));
        s.update_filter_controls();
        s.render();
    });
}

pub(super) fn refresh() {
    with(|s| {
        s.sync_tags(None);
        s.render();
    });
}

impl Stats {
    /// Refreshes both lists and their swatches together. The selection uses the same
    /// slots as the catalog, even after a tag was removed or a source added new ones.
    pub(super) fn sync_tags(&mut self, selected: Option<usize>) {
        let Some(tags) = app::with(|app| app.settings().tags.clone()) else {
            return;
        };
        if self.tag_catalog == tags {
            return;
        }
        let index = selected.or_else(|| list_focused(self.tags));
        let new_images = tag_images(self.dialog, &tags);
        list_set_images(self.tags, new_images);
        list_set_images(self.tag_times, new_images);
        list_set_images(self.timeline.list, new_images);
        // SAFETY: both lists now reference the new image list.
        let _ = unsafe { ImageList_Destroy(Some(self.images)) };
        self.images = new_images;
        self.tag_catalog = tags;
        list_clear(self.tags);
        for (index, tag) in self.tag_catalog.iter().enumerate() {
            list_insert(self.tags, index, &tag.name, index as i32);
        }
        if let Some(index) = index.filter(|&index| index < self.tag_catalog.len()) {
            list_select(self.tags, index);
        }
        self.update_filter_controls();
    }
}

/// One square of each tag's color. The tree and graph use DC_BRUSH, so they do not
/// need a separate GDI handle for every tag.
pub(super) fn tag_images(dialog: HWND, tags: &[Tag]) -> HIMAGELIST {
    let size = dpi_scale(dialog, 16);
    // SAFETY: each bitmap is selected out and deleted before this returns. The
    // dialog owns the resulting image list.
    unsafe {
        let images = ImageList_Create(size, size, ILC_COLOR32, tags.len() as i32, 32);
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let rect = RECT {
            left: 0,
            top: 0,
            right: size,
            bottom: size,
        };
        for tag in tags {
            let bitmap = CreateCompatibleBitmap(screen, size, size);
            let old = SelectObject(dc, bitmap.into());
            let brush = Brush::solid(tag.color.to_colorref());
            FillRect(dc, &rect, brush.0);
            SelectObject(dc, old);
            ImageList_Add(images, bitmap, None);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        images
    }
}

struct Popup(HMENU);

impl Popup {
    fn new() -> Option<Self> {
        // SAFETY: creates a menu owned by the returned Popup.
        unsafe { CreatePopupMenu() }.ok().map(Self)
    }

    fn item(&self, id: usize, name: PCWSTR) {
        // SAFETY: this menu and the label are valid through the call.
        let _ = unsafe { AppendMenuW(self.0, MF_STRING, id, name) };
    }

    fn separator(&self) {
        // SAFETY: this is our menu.
        let _ = unsafe { AppendMenuW(self.0, MF_SEPARATOR, 0, PCWSTR::null()) };
    }

    fn add_tags(&self, catalog: &[Tag], skip: Option<usize>) {
        for (index, tag) in catalog.iter().enumerate() {
            if Some(index) != skip {
                let name = HSTRING::from(tag.name.replace('&', "&&"));
                self.item(FIRST_TAG + index, PCWSTR(name.as_ptr()));
            }
        }
    }

    fn show(&self, dialog: HWND, point: POINT) -> usize {
        // SAFETY: the menu and dialog are live. This runs a message loop, with no
        // statistics or app state borrowed.
        unsafe {
            TrackPopupMenu(
                self.0,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                None,
                dialog,
                None,
            )
            .0 as usize
        }
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        // SAFETY: a menu that Popup owns.
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

pub(super) fn context(dialog: HWND, control: HWND, position: LPARAM) -> bool {
    let Some((list, tree, catalog)) = with_ref(|s| (s.tags, s.tree, s.tag_catalog.clone())) else {
        return false;
    };
    let keyboard = position.0 == -1;
    let mut point = POINT {
        x: position.0 as i16 as i32,
        y: (position.0 >> 16) as i16 as i32,
    };
    if control == list {
        let index = if keyboard {
            list_focused(list)
        } else {
            // SAFETY: point is writable and list is our dialog's list view.
            let _ = unsafe { ScreenToClient(list, &mut point) };
            list_hit(list, point)
        };
        if let Some(index) = index {
            list_select(list, index);
        }
        if keyboard {
            point = index
                .and_then(|i| list_rect(list, i))
                .map_or(POINT { x: 4, y: 4 }, |r| POINT {
                    x: r.left,
                    y: r.bottom,
                });
        }
        // SAFETY: point is writable and list is our dialog's list view.
        let _ = unsafe { ClientToScreen(list, &mut point) };
        tag_menu(dialog, list, point, &catalog, index);
        true
    } else if control == tree {
        // SAFETY: point is writable and tree is our dialog's tree view.
        let item = if keyboard {
            tree_caret(tree)
        } else {
            // SAFETY: the point is writable and the tree belongs to our dialog.
            let _ = unsafe { ScreenToClient(tree, &mut point) };
            tree_hit(tree, point.x, point.y)
        };
        if let Some(item) = item {
            if !keyboard {
                with(|s| {
                    let Some(node) = tree_item(tree, item).and_then(|(p, _)| s.item_node(MAIN, p))
                    else {
                        return;
                    };
                    if !s.selected.contains(&node) {
                        s.select_only(Some(node));
                        SETTING_SELECTION.set(true);
                        tree_select(tree, item);
                        SETTING_SELECTION.set(false);
                        s.refresh_selection();
                    }
                });
            } else if let Some(rect) = tree_item_rect(tree, item, true) {
                point = POINT {
                    x: rect.left,
                    y: rect.bottom,
                };
            }
            // SAFETY: point is writable and tree is our dialog's tree view.
            let _ = unsafe { ClientToScreen(tree, &mut point) };
            if let Some(popup) = Popup::new() {
                let node = with_ref(|s| {
                    tree_item(tree, item).and_then(|(param, _)| s.item_node(MAIN, param))
                })
                .flatten();
                if node.is_some() {
                    popup.item(FOCUS_GRAPH, w!("Focus &Time View on This Node"));
                    popup.item(LIMIT, w!("Set Daily &Limit..."));
                    popup.separator();
                }
                popup.add_tags(&catalog, None);
                let command = popup.show(dialog, point);
                if command == FOCUS_GRAPH {
                    if let Some(node) = node {
                        with(|s| s.focus_graph(node));
                    }
                } else if command == LIMIT {
                    menu::limit_selection(dialog);
                } else if let Some(tag) = command.checked_sub(FIRST_TAG) {
                    menu::apply_tag_index(tag);
                }
            }
        }
        true
    } else {
        false
    }
}

fn tag_menu(dialog: HWND, list: HWND, point: POINT, catalog: &[Tag], index: Option<usize>) {
    let Some(popup) = Popup::new() else {
        return;
    };
    popup.item(ADD, w!("&Add Tag..."));
    if let Some(index) = index {
        popup.separator();
        popup.item(RENAME, w!("&Rename"));
        popup.item(COLOR, w!("Change &Color..."));
        popup.item(LIMIT, w!("Set Daily &Limit..."));
        if catalog.len() > 1
            && let Some(colors) = Popup::new()
        {
            colors.add_tags(catalog, Some(index));
            // SAFETY: both menus belong to us. A successful append transfers the
            // submenu to the parent, which destroys it when dropped.
            if unsafe {
                AppendMenuW(
                    popup.0,
                    MF_POPUP,
                    colors.0.0 as usize,
                    w!("&Swap Color With"),
                )
            }
            .is_ok()
            {
                std::mem::forget(colors);
            }
        }
        if index != 0 {
            popup.item(REMOVE, w!("Re&move..."));
        }
    }
    match (popup.show(dialog, point), index) {
        (ADD, _) => add(dialog),
        (RENAME, Some(index)) => rename(list, index),
        (COLOR, Some(index)) => recolor(dialog, index),
        (REMOVE, Some(index)) => remove(dialog, index),
        (LIMIT, Some(index)) => crate::limits::ask(dialog, &[Target::Tag(index)]),
        (command, Some(index)) if command >= FIRST_TAG => swap_colors(index, command - FIRST_TAG),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_is_found_after_others_were_removed() {
        let tag = |name: &str| Tag {
            name: name.into(),
            color: Rgb::from_colorref(0),
            daily_limit: 0,
        };
        let mut tags = vec![tag("UNTAGGED"), tag("work"), tag("games"), tag("news")];
        assert_eq!(slot_now(&tags, 2, "games"), Some(2));
        tags.remove(1);
        assert_eq!(slot_now(&tags, 2, "games"), Some(1));
        assert_eq!(slot_now(&tags, 2, "news"), Some(2));
        tags.remove(1);
        assert_eq!(slot_now(&tags, 2, "games"), None);
    }
}
