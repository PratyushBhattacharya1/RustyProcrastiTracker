//! The dialog template, its controls, and their notifications.

use std::collections::HashSet;

use pt_core::stats::graph::{Period, Spacing};
use pt_core::stats::timeline::{Detail, day_span};
use pt_core::stats::{self, Filter};
use pt_core::{Date, Settings};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Controls::{
    BST_CHECKED, BST_UNCHECKED, CheckDlgButton, DTN_DATETIMECHANGE, HIMAGELIST, ImageList_Destroy,
    IsDlgButtonChecked, LVIS_FOCUSED, LVN_ENDLABELEDITW, LVN_ITEMCHANGED, LVS_NOSORTHEADER,
    LVS_REPORT, LVS_SHAREIMAGELISTS, LVS_SINGLESEL, NM_CUSTOMDRAW, NMHDR, NMLISTVIEW,
    NMLVDISPINFOW, NMTREEVIEWW, NMTVCUSTOMDRAW, NMTVGETINFOTIPW, NMTVKEYDOWN, TCN_SELCHANGE,
    TVE_COLLAPSE, TVN_GETINFOTIPW, TVN_ITEMEXPANDEDW, TVN_ITEMEXPANDINGW, TVN_KEYDOWN,
    TVN_SELCHANGEDW, TVS_DISABLEDRAGDROP, TVS_HASBUTTONS, TVS_HASLINES, TVS_LINESATROOT,
    TVS_SHOWSELALWAYS, WC_LISTVIEWW, WC_TREEVIEWW,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus};
use windows::Win32::UI::Shell::SetWindowSubclass;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DWLP_MSGRESULT, EndDialog, GW_CHILD, GW_HWNDNEXT, GetDlgItem, GetDlgItemTextW,
    GetWindow, HMENU, IDCANCEL, MF_POPUP, MF_SEPARATOR, PostMessageW, SM_CXVSCROLL, SW_HIDE,
    SW_SHOW, SetWindowLongPtrW, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_LONG_PTR_INDEX,
    WINDOW_STYLE, WM_APP, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_EXITMENULOOP, WM_HSCROLL,
    WM_INITDIALOG, WM_MENUSELECT, WM_SIZE, WM_SIZING, WS_CHILD, WS_EX_CLIENTEDGE, WS_HSCROLL,
    WS_TABSTOP,
};
use windows::core::{HSTRING, PCWSTR};

use crate::app;
use crate::controls::{
    Brush, TrackingTip, client_rect, combo_add, combo_item_height, combo_select, combo_selected,
    copy_font, date_get, date_set, list_add_column, list_focused, list_insert,
    list_set_column_width, list_set_images, move_window, slider_pos, slider_set, tab_insert,
    tab_selected, tab_strip_height, window_rect,
};
use crate::dialogs::{self, leading_number};
use crate::theme;
use crate::util::{from_wide, instance, local_now};

use super::{
    EXPANDED, MAIN, OPEN, PERIOD, Page, SETTING_SELECTION, START, STATS, Stats, WM_DATA_CHANGED,
    WM_REPAINT_TREES, dpi_scale, filters, invalidate, menu, retry_if_busy, tags, time_view,
    timeline::{self, Timeline},
    tree, with, with_ref,
};

pub(super) const IDD_STATS: u16 = 107;

const IDC_TREE: i32 = 1000;
const IDC_SLIDER: i32 = 1008;
const IDC_MIN_FILTER: i32 = 1016;
const IDC_START: i32 = 1017;
const IDC_END: i32 = 1018;
const IDC_TEXT_FILTER: i32 = 1019;
pub(super) const IDC_TAG_FILTER: i32 = 1026;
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
const IDC_ADD_TAG: i32 = 1049;
const IDC_FILTERS: i32 = 1050;
const IDC_CLEAR_GRAPH_FOCUS: i32 = 1056;
const IDC_GRAPH_SPACING: i32 = 1077;
const IDC_RESTORE_RANGE: i32 = 1078;
const IDC_GRAPH: i32 = 1079;
const IDC_TIMELINE_PREVIOUS: i32 = 1081;
const IDC_TIMELINE_DAY: i32 = 1082;
const IDC_TIMELINE_NEXT: i32 = 1083;
const IDC_TIMELINE_DETAIL: i32 = 1084;
const IDC_TIMELINE_SUMMARY: i32 = 1085;
const IDC_TIMELINE_STRIP: i32 = 1086;
const IDC_TIMELINE_LIST: i32 = 1087;

/// Notification codes of `WM_COMMAND`.
const BN_CLICKED: u16 = 0;
const CBN_SELENDOK: u16 = 9;
const EN_CHANGE: u16 = 0x0300;

/// Refresh the tag lists after the native label editor has handled its notification.
const WM_TAGS_CHANGED: u32 = WM_APP + 3;

/// Pixels, at 96 dots per inch, between controls.
pub(super) const MARGIN: i32 = 6;
/// The window's smallest size.
const MIN_WIDTH: i32 = 400;
const MIN_HEIGHT: i32 = 300;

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
        WM_CONTEXTMENU => isize::from(tags::context(dialog, HWND(wparam.0 as *mut _), lparam)),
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
        WM_DATA_CHANGED | WM_TAGS_CHANGED => {
            retry_if_busy(
                dialog,
                message,
                WPARAM(0),
                with(|s| {
                    s.sync_tags(None);
                    s.render();
                }),
            );
            1
        }
        WM_DESTROY => {
            OPEN.set(HWND::default());
            let stats = STATS.with(|stats| stats.try_borrow_mut().ok().and_then(|mut s| s.take()));
            discard(stats);
            0
        }
        _ => 0,
    }
}

/// Frees what a closed window leaves behind. Its controls can still be there, hidden, and
/// Windows still tells them about changes to the theme or the display.
fn discard(stats: Option<Stats>) {
    let Some(stats) = stats else {
        return;
    };
    for list in [stats.tags, stats.tag_times, stats.timeline.list] {
        list_set_images(list, HIMAGELIST::default());
    }
    // SAFETY: the image list this window made, which its lists no longer use.
    let _ = unsafe { ImageList_Destroy(Some(stats.images)) };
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
    for (i, (_, label)) in Page::ALL.into_iter().enumerate() {
        tab_insert(tab, i, label);
    }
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
    let graph = child(
        time_view::GRAPH_CLASS,
        WINDOW_EX_STYLE(0),
        WS_HSCROLL.0,
        IDC_GRAPH,
    );
    let spacing_combo = dlg_item(dialog, IDC_GRAPH_SPACING);
    for (_, label) in Spacing::OPTIONS {
        combo_add(spacing_combo, label);
    }
    combo_select(spacing_combo, 0);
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
    list_add_column(
        tags,
        0,
        "Tag",
        client_rect(tags).right - dpi_scale(dialog, 18),
    );
    let images = tags::tag_images(dialog, &settings.tags);
    list_set_images(tags, images);
    list_set_images(tag_times, images);
    let timeline_list = dlg_item(dialog, IDC_TIMELINE_LIST);
    list_set_images(timeline_list, images);
    for (i, (name, width)) in timeline::COLUMNS.into_iter().enumerate() {
        list_add_column(timeline_list, i as i32, name, dpi_scale(dialog, width));
    }
    let detail_combo = dlg_item(dialog, IDC_TIMELINE_DETAIL);
    for (_, label) in Detail::OPTIONS {
        combo_add(detail_combo, label);
    }
    combo_select(detail_combo, 0);
    for (i, tag) in settings.tags.iter().enumerate() {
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

    let strip = dlg_item(dialog, IDC_TIMELINE_STRIP);
    let timeline = Timeline {
        previous: dlg_item(dialog, IDC_TIMELINE_PREVIOUS),
        picker: dlg_item(dialog, IDC_TIMELINE_DAY),
        next: dlg_item(dialog, IDC_TIMELINE_NEXT),
        detail_combo,
        summary: dlg_item(dialog, IDC_TIMELINE_SUMMARY),
        strip,
        list: timeline_list,
        tip: TrackingTip::new(strip, dpi_scale(dialog, 320)),
        day: today,
        detail: Detail::OPTIONS[0].0,
        blocks: Vec::new(),
        names: Vec::new(),
        shown: day_span(today, settings.day_start_hour),
        selected: None,
        hovered: None,
    };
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
        spacing_combo,
        restore_range: dlg_item(dialog, IDC_RESTORE_RANGE),
        period_label: dlg_item(dialog, IDC_PERIOD_LABEL),
        clear_graph_focus: dlg_item(dialog, IDC_CLEAR_GRAPH_FOCUS),
        quick,
        start_picker,
        end_picker,
        tip,
        images,
        tag_catalog: settings.tags,
        white: Brush::solid(0xFF_FFFF),
        grey: Brush::solid(0xB9_9D7F),
        selected_brush: Brush::solid(0xE8_E8E8),
        filter: Filter {
            first: start,
            last: today,
            ..Filter::default()
        },
        trees: Default::default(),
        selected: HashSet::new(),
        anchor: None,
        graph_node: None,
        bars: Vec::new(),
        slots: Default::default(),
        spacing: Spacing::Compact,
        graph_navigation: None,
        graph_tip: TrackingTip::new(graph, dpi_scale(dialog, 320)),
        hovered_bar: None,
        period: Period::Day,
        normalized: false,
        selected_day: None,
        selected_bar: None,
        scroll: 0,
        timeline,
        page: Page::Statistics,
    };
    theme::attach(dialog);
    // A window closed before this one opened can still be there, hidden, and only drops
    // its state when it goes (see `dialogs::close`).
    discard(STATS.replace(Some(stats)));
    with(|s| {
        s.timeline_follows_range();
        s.render();
        s.show_tab(Page::Statistics);
        s.layout();
        // Of a range that doesn't fit, the most recent days are the interesting ones.
        s.update_scroll();
        s.scroll_to(i32::MAX);
    });
}

/// A command from a control or the Edit menu. Returns whether it was handled.
fn command(dialog: HWND, id: u16, code: u16) -> bool {
    let id_i32 = i32::from(id);
    match id {
        _ if id_i32 == IDCANCEL.0 => {
            dialogs::close(dialog, id_i32 as isize, &OPEN);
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
        _ if id_i32 == IDC_GRAPH_SPACING && code == CBN_SELENDOK => {
            with(|s| {
                if let Some(&(spacing, _)) =
                    combo_selected(s.spacing_combo).and_then(|i| Spacing::OPTIONS.get(i))
                {
                    s.set_spacing(spacing);
                }
            });
        }
        _ if id_i32 == IDC_RESTORE_RANGE && code == BN_CLICKED => {
            with(Stats::restore_graph_range);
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
        _ if id_i32 == IDC_FILTERS && code == BN_CLICKED => filters::show(dialog),
        _ if id_i32 == IDC_TIMELINE_PREVIOUS && code == BN_CLICKED => {
            with(|s| s.step_timeline(-1));
        }
        _ if id_i32 == IDC_TIMELINE_NEXT && code == BN_CLICKED => {
            with(|s| s.step_timeline(1));
        }
        _ if id_i32 == IDC_TIMELINE_DETAIL && code == CBN_SELENDOK => {
            with(Stats::choose_timeline_detail);
        }
        _ if id_i32 == IDC_CLEAR_GRAPH_FOCUS && code == BN_CLICKED => {
            with(|s| {
                s.graph_node = None;
                s.render();
            });
        }
        _ if id_i32 == IDC_TAG_FILTER && code == BN_CLICKED => {
            with(|s| {
                // SAFETY: this is a check box belonging to our dialog.
                let checked = unsafe { IsDlgButtonChecked(dialog, IDC_TAG_FILTER) } == 1;
                s.filter.tags.include.clear();
                if checked && let Some(tag) = list_focused(s.tags) {
                    s.filter.tags.include.insert(tag);
                }
                s.update_filter_controls();
                s.render();
            });
        }
        _ if id_i32 == IDC_RENAME_TAG && code == BN_CLICKED => tags::rename_focused(),
        _ if id_i32 == IDC_ADD_TAG && code == BN_CLICKED => tags::add(dialog),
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
        TVN_ITEMEXPANDINGW if id == IDC_TREE || id == IDC_PERIOD_TREE => {
            // SAFETY: TVN_ITEMEXPANDING comes with an NMTREEVIEW.
            let change = unsafe { &*(lparam.0 as *const NMTREEVIEWW) };
            let which = if id == IDC_TREE { MAIN } else { PERIOD };
            let (item, param) = (change.itemNew.hItem, change.itemNew.lParam.0);
            let ready = change.action == TVE_COLLAPSE
                || with(|s| s.open_item(which, item, param))
                    .flatten()
                    .is_some();
            // Anything but 0 keeps the item as it is, for the user to try again.
            isize::from(!ready)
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
        LVN_ITEMCHANGED if id == IDC_TAGS => {
            // SAFETY: LVN_ITEMCHANGED comes with an NMLISTVIEW.
            let change = unsafe { &*(lparam.0 as *const NMLISTVIEW) };
            if (change.uOldState ^ change.uNewState) & LVIS_FOCUSED.0 != 0 {
                with_ref(Stats::update_filter_controls);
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
        LVN_ITEMCHANGED if id == IDC_TIMELINE_LIST => {
            // SAFETY: LVN_ITEMCHANGED comes with an NMLISTVIEW.
            let change = unsafe { &*(lparam.0 as *const NMLISTVIEW) };
            if (change.uOldState ^ change.uNewState) & LVIS_FOCUSED.0 != 0 {
                with(|s| s.select_timeline_row(list_focused(s.timeline.list)));
            }
            0
        }
        DTN_DATETIMECHANGE if id == IDC_TIMELINE_DAY => {
            with(|s| {
                // The picker can report one change twice.
                if let Some(day) = date_get(s.timeline.picker).filter(|&d| d != s.timeline.day) {
                    s.show_timeline_day(day);
                }
            });
            0
        }
        DTN_DATETIMECHANGE => {
            with(|s| {
                let (Some(first), Some(last)) = (date_get(s.start_picker), date_get(s.end_picker))
                else {
                    return;
                };
                s.forget_selected_bar();
                s.filter.first = first;
                s.filter.last = last;
                START.set(Some(first));
                s.timeline_follows_range();
                s.render();
            });
            0
        }
        TCN_SELCHANGE if id == IDC_TAB => {
            with(|s| {
                let page = Page::ALL.get(tab_selected(s.tab));
                s.show_tab(page.map_or(Page::Statistics, |p| p.0));
                // The control the user just hid would otherwise keep the focus.
                // SAFETY: a control of this dialog.
                let _ = unsafe { SetFocus(Some(s.tab)) };
            });
            0
        }
        _ => 0,
    }
}

fn rename_tag(dialog: HWND, index: usize, name: String) {
    if app::with(|app| app.db_mut().rename_tag(index, &name)) == Some(true) {
        // SAFETY: post to our dialog after the list view closes its label editor.
        let _ = unsafe { PostMessageW(Some(dialog), WM_TAGS_CHANGED, WPARAM(0), LPARAM(0)) };
    }
}

impl Stats {
    pub(super) fn show_tab(&mut self, page: Page) {
        self.page = page;
        self.hide_graph_tip();
        self.hide_timeline_tip();
        // The period tree and the timeline are kept up to date only while they show.
        match page {
            Page::Statistics => {}
            Page::TimeView => self.render_period_tree(),
            Page::Timeline => self.render_timeline(),
        }
        let on_time_tab = [
            self.graph,
            self.period_combo,
            self.normalized_check,
            self.spacing_combo,
            self.restore_range,
            self.period_label,
            self.clear_graph_focus,
            self.period_tree,
            self.tag_times,
        ];
        let on_timeline = self.timeline.controls();
        // Only the immediate children belong to a page; anything below them (such as
        // the tag list's label editor) is the business of the control owning it.
        // SAFETY: walks and shows or hides the dialog's own children.
        unsafe {
            let mut child = GetWindow(self.dialog, GW_CHILD).ok();
            while let Some(h) = child {
                if h != self.tab {
                    let on = if on_time_tab.contains(&h) {
                        Page::TimeView
                    } else if on_timeline.contains(&h) {
                        Page::Timeline
                    } else {
                        Page::Statistics
                    };
                    let _ = ShowWindow(h, if on == page { SW_SHOW } else { SW_HIDE });
                }
                child = GetWindow(h, GW_HWNDNEXT).ok();
            }
        }
    }

    /// How wide a vertical scroll bar is.
    pub(super) fn scroll_bar_width(&self) -> i32 {
        // SAFETY: no pointers involved.
        unsafe { GetSystemMetricsForDpi(SM_CXVSCROLL, GetDpiForWindow(self.dialog)) }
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
        let panel_right = (r.right / 4).max(self.px(150));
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
        let spacing = window_rect(self.spacing_combo);
        let spacing_height = spacing.bottom - spacing.top;
        let spacing_top = check_top + check_height + margin;
        move_window(
            self.spacing_combo,
            margin,
            spacing_top,
            panel_width,
            spacing_height + Spacing::OPTIONS.len() as i32 * combo_item_height(self.spacing_combo),
        );
        let label = window_rect(self.period_label);
        let label_height = label.bottom - label.top;
        let label_top = spacing_top + spacing_height + margin;
        move_window(
            self.period_label,
            margin,
            label_top,
            panel_width,
            label_height,
        );
        let clear = window_rect(self.clear_graph_focus);
        let clear_height = clear.bottom - clear.top;
        let clear_top = label_top + label_height + margin;
        move_window(
            self.clear_graph_focus,
            margin,
            clear_top,
            panel_width,
            clear_height,
        );
        let restore = window_rect(self.restore_range);
        let restore_height = restore.bottom - restore.top;
        let restore_top = clear_top + clear_height + margin;
        move_window(
            self.restore_range,
            margin,
            restore_top,
            panel_width,
            restore_height,
        );
        let period_tree_top = restore_top + restore_height + margin;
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
        let name_column = (panel_width - time_column - self.scroll_bar_width()).max(self.px(40));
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
        self.layout_timeline(RECT {
            top: page_top,
            bottom: r.bottom - margin,
            ..r
        });
        invalidate(self.dialog);
    }

    pub(super) fn update_filter_controls(&self) {
        let tags = &self.filter.tags;
        let shortcut = tags.include.len() == 1
            && list_focused(self.tags).is_some_and(|tag| tags.include.contains(&tag));
        let active = !tags.include.is_empty()
            || !tags.exclude.is_empty()
            || self.filter.program.is_some()
            || self.filter.exclude_hidden
            || self.filter.hours.is_some();
        // SAFETY: both controls belong to this dialog, and the text lives through the call.
        unsafe {
            let _ = CheckDlgButton(
                self.dialog,
                IDC_TAG_FILTER,
                if shortcut { BST_CHECKED } else { BST_UNCHECKED },
            );
            let _ = SetWindowTextW(
                dlg_item(self.dialog, IDC_FILTERS),
                &HSTRING::from(if active { "Filters*" } else { "Filters..." }),
            );
        }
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
        self.forget_selected_bar();
        START.set(Some(first));
        self.apply_date_range(first, last);
    }

    pub(super) fn update_graph_controls(&self) {
        self.enable(self.clear_graph_focus, self.graph_node.is_some());
        self.enable(self.restore_range, self.graph_navigation.is_some());
        self.enable(self.spacing_combo, self.period == Period::Day);
    }

    /// Turns a control on or off. One that is turned off passes the focus on first: it
    /// would take the keyboard with it otherwise.
    fn enable(&self, control: HWND, enabled: bool) {
        // SAFETY: both controls belong to this dialog.
        unsafe {
            if !enabled && GetFocus() == control {
                let _ = SetFocus(Some(self.tab));
            }
            let _ = EnableWindow(control, enabled);
        }
    }

    /// Shows a range of dates. A click on a bar only does so for as long as the window is
    /// open, so storing the start for the next opening is up to the caller.
    pub(super) fn apply_date_range(&mut self, first: Date, last: Date) {
        self.filter.first = first;
        self.filter.last = last;
        date_set(self.start_picker, first);
        date_set(self.end_picker, last);
        self.timeline_follows_range();
        self.render();
    }
}
