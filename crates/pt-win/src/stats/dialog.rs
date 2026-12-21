//! The dialog template, its controls, and their notifications.

use std::collections::HashSet;

use pt_core::stats::graph::Period;
use pt_core::stats::{self, Filter};
use pt_core::{MAX_TAGS, Settings};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, FillRect, GetDC, ReleaseDC,
    SelectObject,
};
use windows::Win32::UI::Controls::{
    DTN_DATETIMECHANGE, HIMAGELIST, ILC_COLOR32, ImageList_Add, ImageList_Create,
    ImageList_Destroy, IsDlgButtonChecked, LVN_ENDLABELEDITW, LVS_NOSORTHEADER, LVS_REPORT,
    LVS_SHAREIMAGELISTS, LVS_SINGLESEL, NM_CUSTOMDRAW, NMHDR, NMLVDISPINFOW, NMTREEVIEWW,
    NMTVCUSTOMDRAW, NMTVGETINFOTIPW, NMTVKEYDOWN, TCN_SELCHANGE, TVE_COLLAPSE, TVN_GETINFOTIPW,
    TVN_ITEMEXPANDEDW, TVN_KEYDOWN, TVN_SELCHANGEDW, TVS_DISABLEDRAGDROP, TVS_HASBUTTONS,
    TVS_HASLINES, TVS_LINESATROOT, TVS_SHOWSELALWAYS, WC_LISTVIEWW, WC_TREEVIEWW,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Shell::SetWindowSubclass;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DWLP_MSGRESULT, EndDialog, GW_CHILD, GW_HWNDNEXT, GetDlgItem, GetDlgItemTextW,
    GetWindow, HMENU, IDCANCEL, MF_POPUP, MF_SEPARATOR, SM_CXVSCROLL, SW_HIDE, SW_SHOW,
    SetWindowLongPtrW, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_LONG_PTR_INDEX,
    WINDOW_STYLE, WM_APP, WM_COMMAND, WM_DESTROY, WM_EXITMENULOOP, WM_HSCROLL, WM_INITDIALOG,
    WM_MENUSELECT, WM_SIZE, WM_SIZING, WS_CHILD, WS_EX_CLIENTEDGE, WS_HSCROLL, WS_TABSTOP,
};
use windows::core::{HSTRING, PCWSTR};

use crate::app;
use crate::controls::{
    Brush, client_rect, combo_add, combo_item_height, combo_select, combo_selected, copy_font,
    date_get, date_set, list_add_column, list_edit_label, list_focused, list_insert,
    list_set_column_width, list_set_images, list_set_text, move_window, slider_pos, slider_set,
    tab_insert, tab_selected, tab_strip_height, window_rect,
};
use crate::dialogs::{self, leading_number};
use crate::theme;
use crate::util::{from_wide, instance, local_now, truncate_utf8};

use super::{
    EXPANDED, MAIN, OPEN, PERIOD, SETTING_SELECTION, START, STATS, Stats, WM_DATA_CHANGED,
    WM_REPAINT_TREES, dpi_scale, invalidate, menu, retry_if_busy, time_view, tree, with,
};

pub(super) const IDD_STATS: u16 = 107;

const IDC_TREE: i32 = 1000;
const IDC_SLIDER: i32 = 1008;
const IDC_MIN_FILTER: i32 = 1016;
const IDC_START: i32 = 1017;
const IDC_END: i32 = 1018;
const IDC_TEXT_FILTER: i32 = 1019;
const IDC_TAG_FILTER: i32 = 1026;
const IDC_APPLY_TAG: i32 = 1035;
const IDC_TAGS: i32 = 1036;
const IDC_PERIOD_LABEL: i32 = 1037;
const IDC_RENAME_TAG: i32 = 1038;
const IDC_QUICK: i32 = 1039;
const IDC_TAB: i32 = 1042;
const IDC_PERIOD_TREE: i32 = 1043;
const IDC_PERIOD: i32 = 1044;
const IDC_NORMALIZED: i32 = 1045;
const IDC_TAG_TIMES: i32 = 1046;

/// Notification codes of `WM_COMMAND`.
const BN_CLICKED: u16 = 0;
const CBN_SELENDOK: u16 = 9;
const EN_CHANGE: u16 = 0x0300;

/// Posted to the dialog when the tag whose index is in `wparam` got renamed while the
/// state was busy, so the tag lists still show its old name.
const WM_SHOW_TAG_NAME: u32 = WM_APP + 3;

/// Pixels, at 96 dots per inch, between controls.
const MARGIN: i32 = 6;
/// The window's smallest size.
const MIN_WIDTH: i32 = 400;
const MIN_HEIGHT: i32 = 300;
/// The longest tag name the `.PT` format holds, in bytes.
const MAX_TAG_NAME: usize = 31;

/// `WM_NOTIFY`, which the windows crate keeps with the common controls.
const WM_NOTIFY_ID: u32 = 0x004E;

pub(super) extern "system" fn dialog_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    match message {
        WM_INITDIALOG => {
            init(dialog);
            1
        }
        WM_COMMAND => isize::from(command(dialog, wparam.0 as u16, (wparam.0 >> 16) as u16)),
        WM_NOTIFY_ID => {
            // SAFETY: a WM_NOTIFY's lparam points to a header at the start of the
            // control's notification structure.
            let result = unsafe { notify(dialog, lparam) };
            // SAFETY: a dialog's message result slot.
            unsafe {
                SetWindowLongPtrW(dialog, WINDOW_LONG_PTR_INDEX(DWLP_MSGRESULT as i32), result)
            };
            1
        }
        WM_HSCROLL => {
            change_fold_level();
            1
        }
        WM_SIZING => {
            // SAFETY: WM_SIZING's lparam points to the window rectangle being dragged.
            let r = unsafe { &mut *(lparam.0 as *mut RECT) };
            keep_minimum_size(dialog, wparam.0 as u32, r);
            1
        }
        WM_SIZE => {
            with(|s| s.layout());
            0
        }
        WM_MENUSELECT => {
            let flags = (wparam.0 >> 16) as u32;
            // No item is highlighted while a popup is, and none at all once the menu
            // closes.
            let tip = (lparam.0 != 0 && flags & (MF_POPUP.0 | MF_SEPARATOR.0) == 0)
                .then(|| menu::menu_tip(wparam.0 as u16))
                .flatten();
            with(|s| s.show_menu_tip(tip));
            1
        }
        WM_EXITMENULOOP => {
            with(|s| s.show_menu_tip(None));
            1
        }
        WM_REPAINT_TREES => {
            with(|s| {
                invalidate(s.tree);
                invalidate(s.period_tree);
            });
            1
        }
        WM_DATA_CHANGED => {
            retry_if_busy(dialog, WM_DATA_CHANGED, WPARAM(0), with(Stats::render));
            1
        }
        WM_SHOW_TAG_NAME => {
            let index = wparam.0;
            let name = app::with(|app| app.settings().tags.get(index).map(|t| t.name.clone()));
            if let Some(Some(name)) = name {
                with(|s| s.show_tag_name(index, &name));
            }
            1
        }
        WM_DESTROY => {
            OPEN.set(HWND::default());
            let stats = STATS.with(|stats| stats.try_borrow_mut().ok().and_then(|mut s| s.take()));
            if let Some(stats) = stats {
                // SAFETY: the image list this window made; the lists using it share it
                // and leave it alone.
                let _ = unsafe { ImageList_Destroy(Some(stats.images)) };
            }
            0
        }
        _ => 0,
    }
}

fn keep_minimum_size(dialog: HWND, edge: u32, r: &mut RECT) {
    const LEFT: u32 = 1;
    const TOP: u32 = 3;
    const TOP_LEFT: u32 = 4;
    const TOP_RIGHT: u32 = 5;
    const BOTTOM_LEFT: u32 = 7;
    let (min_x, min_y) = (dpi_scale(dialog, MIN_WIDTH), dpi_scale(dialog, MIN_HEIGHT));
    if r.bottom - r.top < min_y {
        if matches!(edge, TOP | TOP_LEFT | TOP_RIGHT) {
            r.top = r.bottom - min_y;
        } else {
            r.bottom = r.top + min_y;
        }
    }
    if r.right - r.left < min_x {
        if matches!(edge, LEFT | TOP_LEFT | BOTTOM_LEFT) {
            r.left = r.right - min_x;
        } else {
            r.right = r.left + min_x;
        }
    }
}

fn dlg_item(dialog: HWND, id: i32) -> HWND {
    // SAFETY: no pointers involved.
    unsafe { GetDlgItem(Some(dialog), id) }.unwrap_or_default()
}

fn dlg_text(dialog: HWND, id: i32) -> String {
    let mut text = [0u16; 256];
    // SAFETY: text is a valid buffer of the length passed.
    unsafe { GetDlgItemTextW(dialog, id, &mut text) };
    from_wide(&text)
}

fn init(dialog: HWND) {
    dialogs::opened(dialog, &OPEN);
    let Some((settings, first_day)) =
        app::with(|app| (app.settings().clone(), stats::first_day(&app.db().tree)))
    else {
        // SAFETY: ends this dialog.
        let _ = unsafe { EndDialog(dialog, 0) };
        return;
    };
    let tree = dlg_item(dialog, IDC_TREE);
    // SAFETY: the subclass procedure is a function of this executable, and the tree is
    // destroyed with the dialog, which removes it.
    let _ = unsafe { SetWindowSubclass(tree, Some(tree::tree_proc), 1, 0) };
    let tip = menu::create_edit_menu(dialog);
    let tab = dlg_item(dialog, IDC_TAB);
    tab_insert(tab, 0, "Statistics");
    tab_insert(tab, 1, "Time View");
    let period_combo = dlg_item(dialog, IDC_PERIOD);
    for period in Period::ALL {
        combo_add(period_combo, period.name());
    }
    combo_select(period_combo, 0);
    let child = |class: PCWSTR, ex: WINDOW_EX_STYLE, style: u32, id: i32| {
        // SAFETY: the class names are static strings; the window is a child of the
        // dialog and is destroyed with it.
        unsafe {
            CreateWindowExW(
                ex,
                class,
                PCWSTR::null(),
                WS_CHILD | WS_TABSTOP | WINDOW_STYLE(style),
                0,
                0,
                0,
                0,
                Some(dialog),
                Some(HMENU(id as isize as *mut _)),
                Some(instance()),
                None,
            )
        }
        .unwrap_or_default()
    };
    let graph = child(time_view::GRAPH_CLASS, WINDOW_EX_STYLE(0), WS_HSCROLL.0, 0);
    let period_tree = child(
        WC_TREEVIEWW,
        WS_EX_CLIENTEDGE,
        WS_HSCROLL.0
            | TVS_HASBUTTONS
            | TVS_HASLINES
            | TVS_LINESATROOT
            | TVS_DISABLEDRAGDROP
            | TVS_SHOWSELALWAYS,
        IDC_PERIOD_TREE,
    );
    let tag_times = child(
        WC_LISTVIEWW,
        WS_EX_CLIENTEDGE,
        LVS_REPORT | LVS_SINGLESEL | LVS_SHAREIMAGELISTS | LVS_NOSORTHEADER,
        IDC_TAG_TIMES,
    );
    list_add_column(tag_times, 0, "Tag", dpi_scale(dialog, 100));
    list_add_column(tag_times, 1, "Time", dpi_scale(dialog, 70));
    copy_font(dialog, period_tree);
    copy_font(dialog, tag_times);

    let tags = dlg_item(dialog, IDC_TAGS);
    let images = tag_images(dialog, &settings);
    list_set_images(tags, images);
    list_set_images(tag_times, images);
    for (i, tag) in settings.tags.iter().enumerate().take(MAX_TAGS) {
        list_insert(tags, i, &tag.name, i as i32);
    }
    let slider = dlg_item(dialog, IDC_SLIDER);
    let (low, high) = Settings::range("fold_level").unwrap_or((1, 5));
    slider_set(slider, low, high, settings.fold_level);
    // SAFETY: the string outlives the call.
    let _ = unsafe {
        SetWindowTextW(
            dlg_item(dialog, IDC_MIN_FILTER),
            &HSTRING::from(settings.min_filter_minutes.to_string()),
        )
    };
    let quick = dlg_item(dialog, IDC_QUICK);
    for range in stats::QUICK_RANGES {
        combo_add(quick, range);
    }
    let today = local_now().date;
    let start = START
        .get()
        .unwrap_or_else(|| first_day.map_or(today, |d| d.min(today)));
    START.set(Some(start));
    let (start_picker, end_picker) = (dlg_item(dialog, IDC_START), dlg_item(dialog, IDC_END));
    date_set(start_picker, start);
    date_set(end_picker, today);

    let stats = Stats {
        dialog,
        tab,
        tab_height: tab_strip_height(tab),
        slider,
        tree,
        period_tree,
        graph,
        tags,
        tag_times,
        period_combo,
        normalized_check: dlg_item(dialog, IDC_NORMALIZED),
        period_label: dlg_item(dialog, IDC_PERIOD_LABEL),
        quick,
        start_picker,
        end_picker,
        tip,
        images,
        tag_brushes: settings
            .tags
            .iter()
            .map(|t| Brush::solid(t.color.to_colorref()))
            .collect(),
        white: Brush::solid(0xFF_FFFF),
        grey: Brush::solid(0xB9_9D7F),
        selected_brush: Brush::solid(0xE8_E8E8),
        filter: Filter {
            first: start,
            last: today,
            tag: None,
            text: String::new(),
        },
        trees: Default::default(),
        selected: HashSet::new(),
        anchor: None,
        bars: Vec::new(),
        period: Period::Day,
        normalized: false,
        selected_day: None,
        selected_bar: None,
        scroll: 0,
        time_tab: false,
    };
    theme::attach(dialog);
    STATS.with(|s| *s.borrow_mut() = Some(stats));
    with(|s| {
        s.render();
        s.show_tab(false);
        s.layout();
        // Of a range that doesn't fit, the most recent days are the interesting ones.
        s.update_scroll();
        s.scroll_to(i32::MAX);
    });
}

/// A square of each tag's colour, for the tag lists.
fn tag_images(dialog: HWND, settings: &Settings) -> HIMAGELIST {
    let size = dpi_scale(dialog, 16);
    // SAFETY: every GDI object made here is selected out and deleted again before
    // returning, except the image list, which the window keeps.
    unsafe {
        let images = ImageList_Create(size, size, ILC_COLOR32, MAX_TAGS as i32, 0);
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        for tag in settings.tags.iter().take(MAX_TAGS) {
            let bitmap = CreateCompatibleBitmap(screen, size, size);
            let old = SelectObject(dc, bitmap.into());
            let brush = Brush::solid(tag.color.to_colorref());
            let r = RECT {
                left: 0,
                top: 0,
                right: size,
                bottom: size,
            };
            FillRect(dc, &r, brush.0);
            SelectObject(dc, old);
            ImageList_Add(images, bitmap, None);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        images
    }
}

/// A command from a control or the Edit menu. Returns whether it was handled.
fn command(dialog: HWND, id: u16, code: u16) -> bool {
    let id_i32 = i32::from(id);
    match id {
        _ if id_i32 == IDCANCEL.0 => {
            // SAFETY: ends this dialog.
            let _ = unsafe { EndDialog(dialog, id_i32 as isize) };
        }
        _ if id_i32 == IDC_MIN_FILTER && code == EN_CHANGE => change_min_filter(dialog),
        _ if id_i32 == IDC_TEXT_FILTER && code == EN_CHANGE => {
            let text = dlg_text(dialog, IDC_TEXT_FILTER);
            with(|s| {
                if s.filter.text != text {
                    s.filter.text = text;
                    s.render();
                }
            });
        }
        _ if id_i32 == IDC_QUICK && code == CBN_SELENDOK => {
            with(Stats::quick_set);
        }
        _ if id_i32 == IDC_PERIOD && code == CBN_SELENDOK => {
            with(|s| {
                if let Some(&period) =
                    combo_selected(s.period_combo).and_then(|i| Period::ALL.get(i))
                {
                    s.set_period(period);
                }
            });
        }
        _ if id_i32 == IDC_NORMALIZED && code == BN_CLICKED => {
            with(|s| {
                // SAFETY: a control of this dialog.
                let checked = unsafe { IsDlgButtonChecked(s.dialog, IDC_NORMALIZED) } == 1;
                if checked != s.normalized {
                    s.normalized = checked;
                    invalidate(s.graph);
                }
            });
        }
        _ if id_i32 == IDC_TAG_FILTER && code == BN_CLICKED => {
            with(|s| {
                let Some(tag) = list_focused(s.tags) else {
                    return;
                };
                // SAFETY: a control of this dialog.
                let checked = unsafe { IsDlgButtonChecked(s.dialog, IDC_TAG_FILTER) } == 1;
                s.filter.tag = checked.then_some(tag as u8);
                s.render();
            });
        }
        _ if id_i32 == IDC_RENAME_TAG && code == BN_CLICKED => {
            with(|s| {
                if let Some(tag) = list_focused(s.tags) {
                    // SAFETY: a control of this dialog.
                    let _ = unsafe { SetFocus(Some(s.tags)) };
                    list_edit_label(s.tags, tag);
                }
            });
        }
        _ if id_i32 == IDC_APPLY_TAG && code == BN_CLICKED => menu::apply_tag(),
        _ => return menu::command(dialog, id),
    }
    true
}

fn change_min_filter(dialog: HWND) {
    let text = dlg_text(dialog, IDC_MIN_FILTER);
    // The box is empty while the user retypes it.
    if text.is_empty() {
        return;
    }
    let value = leading_number(&text);
    let changed = app::with(|app| {
        let before = app.settings().min_filter_minutes;
        app.change_setting("min_filter_minutes", value);
        app.settings().min_filter_minutes != before
    });
    if changed == Some(true) {
        with(Stats::render);
    }
}

fn change_fold_level() {
    let Some(level) = with(|s| slider_pos(s.slider)) else {
        return;
    };
    let changed = app::with(|app| {
        let before = app.settings().fold_level;
        app.change_setting("fold_level", level);
        app.settings().fold_level != before
    });
    if changed == Some(true) {
        with(Stats::render);
    }
}

/// # Safety
///
/// `lparam` must be a `WM_NOTIFY` lparam: a pointer to the notification's structure.
unsafe fn notify(dialog: HWND, lparam: LPARAM) -> isize {
    // SAFETY: the caller's promise.
    let header = unsafe { &*(lparam.0 as *const NMHDR) };
    let id = header.idFrom as i32;
    match header.code {
        NM_CUSTOMDRAW if id == IDC_TREE || id == IDC_PERIOD_TREE => {
            // SAFETY: a tree view's NM_CUSTOMDRAW comes with an NMTVCUSTOMDRAW.
            let draw = unsafe { &*(lparam.0 as *const NMTVCUSTOMDRAW) };
            let which = if id == IDC_TREE { MAIN } else { PERIOD };
            tree::custom_draw(dialog, which, draw)
        }
        TVN_KEYDOWN if id == IDC_TREE => {
            // SAFETY: TVN_KEYDOWN comes with an NMTVKEYDOWN.
            let key = unsafe { &*(lparam.0 as *const NMTVKEYDOWN) }.wVKey;
            menu::tree_key(dialog, key)
        }
        TVN_SELCHANGEDW if id == IDC_TREE && !SETTING_SELECTION.get() => {
            // SAFETY: TVN_SELCHANGED comes with an NMTREEVIEW.
            let change = unsafe { &*(lparam.0 as *const NMTREEVIEWW) };
            // A plain click or an arrow key drops everything else that was selected.
            with(|s| {
                let node = s.item_node(MAIN, change.itemNew.lParam.0);
                s.select_only(node);
                s.refresh_selection();
            });
            0
        }
        TVN_ITEMEXPANDEDW if id == IDC_TREE => {
            // SAFETY: TVN_ITEMEXPANDED comes with an NMTREEVIEW.
            let change = unsafe { &*(lparam.0 as *const NMTREEVIEWW) };
            let expanded = change.action != TVE_COLLAPSE;
            if let Some(Some(node)) = with(|s| s.item_node(MAIN, change.itemNew.lParam.0)) {
                EXPANDED.with_borrow_mut(|set| {
                    if expanded {
                        set.insert(node);
                    } else {
                        set.remove(&node);
                    }
                });
            }
            0
        }
        TVN_GETINFOTIPW if id == IDC_TREE => {
            // SAFETY: TVN_GETINFOTIP comes with an NMTVGETINFOTIP, whose buffer holds
            // cchTextMax characters.
            unsafe {
                let tip = &*(lparam.0 as *const NMTVGETINFOTIPW);
                let text = with(|s| s.info_tip(tip.lParam.0))
                    .flatten()
                    .unwrap_or_default();
                let max = usize::try_from(tip.cchTextMax).unwrap_or(0);
                if max > 0 && !tip.pszText.is_null() {
                    let wide: Vec<u16> = text.encode_utf16().take(max - 1).collect();
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), tip.pszText.0, wide.len());
                    *tip.pszText.0.add(wide.len()) = 0;
                }
            }
            0
        }
        LVN_ENDLABELEDITW if id == IDC_TAGS => {
            // SAFETY: LVN_ENDLABELEDIT comes with an NMLVDISPINFO, whose text is null when
            // the edit was cancelled.
            let (index, name) = unsafe {
                let info = &*(lparam.0 as *const NMLVDISPINFOW);
                if info.item.pszText.is_null() {
                    return 0;
                }
                (
                    info.item.iItem,
                    info.item.pszText.to_string().unwrap_or_default(),
                )
            };
            if let Ok(index) = usize::try_from(index) {
                rename_tag(dialog, index, name);
            }
            0
        }
        DTN_DATETIMECHANGE => {
            with(|s| {
                let (Some(first), Some(last)) = (date_get(s.start_picker), date_get(s.end_picker))
                else {
                    return;
                };
                s.filter.first = first;
                s.filter.last = last;
                START.set(Some(first));
                s.render();
            });
            0
        }
        TCN_SELCHANGE if id == IDC_TAB => {
            with(|s| {
                s.show_tab(tab_selected(s.tab) == 1);
                // The control the user just hid would otherwise keep the focus.
                // SAFETY: a control of this dialog.
                let _ = unsafe { SetFocus(Some(s.tab)) };
            });
            0
        }
        _ => 0,
    }
}

/// Renames a tag once its label edit ended. The notification asks the list to keep its
/// old label, which is right if the name got cut short, so the name that was kept goes
/// in by hand. The edit ends wherever the focus moves, which can be while the state is
/// busy with another message, and then that has to wait until it isn't.
fn rename_tag(dialog: HWND, index: usize, mut name: String) {
    truncate_utf8(&mut name, MAX_TAG_NAME);
    let renamed = app::with(|app| app.rename_tag(index, name.clone()));
    if renamed == Some(true) {
        retry_if_busy(
            dialog,
            WM_SHOW_TAG_NAME,
            WPARAM(index),
            with(|s| s.show_tag_name(index, &name)),
        );
    }
}

impl Stats {
    fn show_tab(&mut self, time: bool) {
        self.time_tab = time;
        // Only one tree is on screen at a time; the period tree is kept up to date only
        // while it shows.
        if time {
            self.render_period_tree();
        }
        let on_time_tab = [
            self.graph,
            self.period_combo,
            self.normalized_check,
            self.period_label,
            self.period_tree,
            self.tag_times,
        ];
        // Only the immediate children belong to a page; anything below them (such as
        // the tag list's label editor) is the business of the control owning it.
        // SAFETY: walks and shows or hides the dialog's own children.
        unsafe {
            let mut child = GetWindow(self.dialog, GW_CHILD).ok();
            while let Some(h) = child {
                if h != self.tab {
                    let on_time = on_time_tab.contains(&h);
                    let _ = ShowWindow(h, if on_time == time { SW_SHOW } else { SW_HIDE });
                }
                child = GetWindow(h, GW_HWNDNEXT).ok();
            }
        }
    }

    /// The tab strip spans the top; the page below it holds either the tree or the time
    /// graph.
    fn layout(&self) {
        let r = client_rect(self.dialog);
        let margin = self.px(MARGIN);
        move_window(self.tab, 0, 0, r.right, self.tab_height);
        let page_top = self.tab_height + margin;
        let slider = window_rect(self.slider);
        let tree_left = slider.right - slider.left + self.px(12);
        move_window(
            self.tree,
            tree_left,
            page_top,
            r.right - tree_left,
            r.bottom - page_top - margin,
        );
        // The graph's own controls and the bar of it that was clicked on get a quarter
        // of the width to themselves.
        let panel_right = r.right / 4;
        let panel_width = panel_right - margin;
        let combo = window_rect(self.period_combo);
        let combo_height = combo.bottom - combo.top;
        // The height a combo gets sized to covers its drop down list; the control itself
        // stays at the closed height just read back off it.
        move_window(
            self.period_combo,
            margin,
            page_top,
            panel_width,
            combo_height + Period::ALL.len() as i32 * combo_item_height(self.period_combo),
        );
        let check = window_rect(self.normalized_check);
        let check_height = check.bottom - check.top;
        let check_top = page_top + combo_height + margin;
        move_window(
            self.normalized_check,
            margin,
            check_top,
            panel_width,
            check_height,
        );
        let label = window_rect(self.period_label);
        let label_height = label.bottom - label.top;
        let label_top = check_top + check_height + margin;
        move_window(
            self.period_label,
            margin,
            label_top,
            panel_width,
            label_height,
        );
        let period_tree_top = label_top + label_height + margin;
        // The tag list under the tree gets a third of the height the two of them share.
        let rest = (r.bottom - margin - period_tree_top - margin).max(0);
        let list_height = rest / 3;
        let tree_height = rest - list_height;
        move_window(
            self.period_tree,
            margin,
            period_tree_top,
            panel_width,
            tree_height,
        );
        move_window(
            self.tag_times,
            margin,
            period_tree_top + tree_height + margin,
            panel_width,
            list_height,
        );
        // The time column keeps its width; the tag names take whatever is left over.
        let time_column = self.px(70);
        // SAFETY: no pointers involved.
        let scroll_bar =
            unsafe { GetSystemMetricsForDpi(SM_CXVSCROLL, GetDpiForWindow(self.dialog)) };
        let name_column = (panel_width - time_column - scroll_bar).max(self.px(40));
        list_set_column_width(self.tag_times, 0, name_column);
        list_set_column_width(self.tag_times, 1, time_column);
        let graph_left = panel_right + margin;
        move_window(
            self.graph,
            graph_left,
            page_top,
            r.right - graph_left - margin,
            r.bottom - page_top - margin,
        );
        invalidate(self.dialog);
    }

    fn quick_set(&mut self) {
        let Some(index) = combo_selected(self.quick) else {
            return;
        };
        let today = local_now().date;
        let first_day = app::with(|app| stats::first_day(&app.db().tree)).flatten();
        let Some((first, last)) = stats::quick_range(index, today, first_day) else {
            return;
        };
        self.filter.first = first;
        self.filter.last = last;
        START.set(Some(first));
        date_set(self.start_picker, first);
        date_set(self.end_picker, last);
        self.render();
    }

    /// Puts a tag's new name in the tag list, and in the one beside the graph.
    fn show_tag_name(&self, index: usize, name: &str) {
        list_set_text(self.tags, index, 0, name, Some(index as i32));
        self.show_selected_period();
    }
}
