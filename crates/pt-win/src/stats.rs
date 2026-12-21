//! The statistics window: the "Statistics" tab with the tree of where the time went and
//! its filters, tags and Edit menu, and the "Time View" tab with a bar graph per day,
//! week, month or year. Its layout is the C++ app's (`IDD_PROPPAGE_LARGE` in
//! `res/procrastitracker.rc`), its behaviour follows `src/statview.h`, and the numbers
//! come from [`pt_core::stats`].
//!
//! The window is modal, like the C++ one, and the tracker goes on sampling while it is
//! open. Its state lives in a thread-local cell that each message borrows for as long as
//! it is handled; nothing that runs a message loop (a message box, the input box, the
//! tree's own click handling) runs while it is borrowed. Controls send some
//! notifications back while they are being filled in, and those find the state borrowed
//! and are skipped, which is also how the C++ app treats the selection changes it makes
//! itself.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use pt_core::stats::graph::{self, Bar, Period};
use pt_core::stats::{self, Accumulation, Filter, View, edit};
use pt_core::{Date, MAX_TAGS, NodeId, Settings, Tree};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, BeginPaint, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    EndPaint, FillRect, FrameRect, GetDC, GetStockObject, HBRUSH, InflateRect, InvalidateRect,
    PAINTSTRUCT, PatBlt, ROP_CODE, ReleaseDC, SelectObject,
};
use windows::Win32::UI::Controls::{
    CDDS_ITEMPOSTPAINT, CDDS_ITEMPREPAINT, CDDS_PREPAINT, CDRF_DODEFAULT, CDRF_NOTIFYITEMDRAW,
    CDRF_NOTIFYPOSTPAINT, DTN_DATETIMECHANGE, HIMAGELIST, HTREEITEM, ICC_BAR_CLASSES,
    ICC_DATE_CLASSES, ICC_LISTVIEW_CLASSES, ICC_TAB_CLASSES, ICC_TREEVIEW_CLASSES, ILC_COLOR32,
    INITCOMMONCONTROLSEX, ImageList_Add, ImageList_Create, ImageList_Destroy, InitCommonControlsEx,
    IsDlgButtonChecked, LVN_ENDLABELEDITW, LVS_NOSORTHEADER, LVS_REPORT, LVS_SHAREIMAGELISTS,
    LVS_SINGLESEL, NM_CUSTOMDRAW, NMHDR, NMLVDISPINFOW, NMTREEVIEWW, NMTVCUSTOMDRAW,
    NMTVGETINFOTIPW, NMTVKEYDOWN, SetScrollInfo, SetScrollPos, TCN_SELCHANGE, TVE_COLLAPSE,
    TVIS_EXPANDED, TVIS_SELECTED, TVN_GETINFOTIPW, TVN_ITEMEXPANDEDW, TVN_KEYDOWN, TVN_SELCHANGEDW,
    TVS_DISABLEDRAGDROP, TVS_HASBUTTONS, TVS_HASLINES, TVS_LINESATROOT, TVS_SHOWSELALWAYS,
    WC_LISTVIEWW, WC_TREEVIEWW,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_NEXT,
    VK_PRIOR, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateMenu, CreatePopupMenu, CreateWindowExW, DLGC_WANTARROWS, DWLP_MSGRESULT,
    DefWindowProcW, DialogBoxParamW, EndDialog, GW_CHILD, GW_HWNDNEXT, GetDlgItem, GetDlgItemTextW,
    GetScrollInfo, GetScrollPos, GetWindow, HMENU, IDC_ARROW, IDCANCEL, LoadCursorW,
    MB_ICONEXCLAMATION, MB_ICONWARNING, MB_OK, MB_OKCANCEL, MESSAGEBOX_STYLE, MF_POPUP,
    MF_SEPARATOR, MF_STRING, MessageBoxW, PostMessageW, RegisterClassExW, SB_HORZ, SCROLLINFO,
    SIF_PAGE, SIF_POS, SIF_RANGE, SIF_TRACKPOS, SM_CXVSCROLL, SM_CYMENU, SW_HIDE, SW_SHOW,
    SendMessageW, SetForegroundWindow, SetMenu, SetWindowLongPtrW, SetWindowTextW, ShowWindow,
    WINDOW_EX_STYLE, WINDOW_LONG_PTR_INDEX, WINDOW_STYLE, WM_APP, WM_COMMAND, WM_DESTROY,
    WM_EXITMENULOOP, WM_GETDLGCODE, WM_HSCROLL, WM_INITDIALOG, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MENUSELECT, WM_MOUSEWHEEL, WM_PAINT, WM_SETREDRAW, WM_SIZE, WM_SIZING, WNDCLASSEXW,
    WS_CHILD, WS_EX_CLIENTEDGE, WS_HSCROLL, WS_TABSTOP,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::app;
use crate::controls::{
    Brush, TrackingTip, client_rect, combo_add, combo_item_height, combo_select, combo_selected,
    copy_font, date_get, date_set, list_add_column, list_clear, list_edit_label, list_focused,
    list_insert, list_set_column_width, list_set_images, list_set_text, move_window, slider_pos,
    slider_set, tab_insert, tab_selected, tab_strip_height, tree_caret, tree_child, tree_clear,
    tree_hit, tree_insert, tree_item, tree_label_rect, tree_next_visible, tree_root, tree_select,
    tree_set_selected, tree_walk_next, window_rect,
};
use crate::dialogs::{self, leading_number};
use crate::util::{from_wide, instance, local_now, resource, truncate_utf8};

const IDD_STATS: u16 = 107;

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

/// The Edit menu, numbered the way the tray menu is (two letters).
const MENU_SELECT_ALL: u16 = u16::from_be_bytes(*b"SA");
const MENU_APPLY_TAG: u16 = u16::from_be_bytes(*b"AT");
const MENU_OVERRIDE: u16 = u16::from_be_bytes(*b"MO");
const MENU_HIDE: u16 = u16::from_be_bytes(*b"HI");
const MENU_UNHIDE: u16 = u16::from_be_bytes(*b"UH");
const MENU_MERGE_SUBSTRING: u16 = u16::from_be_bytes(*b"MS");
const MENU_MERGE: u16 = u16::from_be_bytes(*b"MG");
const MENU_DELETE: u16 = u16::from_be_bytes(*b"DL");

/// The graph window's class.
const GRAPH_CLASS: PCWSTR = w!("PTTIMEGRAPH");
/// Posted to the graph when its size changed while the state was busy.
const WM_GRAPH_RESIZED: u32 = WM_APP + 1;
/// Posted to the dialog when a tree painted while the state was busy, so its bars got
/// left out.
const WM_REPAINT_TREES: u32 = WM_APP + 2;
/// Posted to the dialog when the tag whose index is in `wparam` got renamed while the
/// state was busy, so the tag lists still show its old name.
const WM_SHOW_TAG_NAME: u32 = WM_APP + 3;
/// Posted to the dialog when the database changed outside it.
const WM_DATA_CHANGED: u32 = WM_APP + 4;

const BAR_CLICK_PROMPT: &str = "Click a bar in the graph...";
/// Pixels, at 96 dots per inch, between controls.
const MARGIN: i32 = 6;
/// Pixels the graph scrolls per arrow click or wheel notch.
const SCROLL_STEP: i32 = 40;
/// The window's smallest size.
const MIN_WIDTH: i32 = 400;
const MIN_HEIGHT: i32 = 300;
/// The longest tag name the `.PT` format holds, in bytes.
const MAX_TAG_NAME: usize = 31;

/// The two trees: the statistics tab's and the one for the selected bar of the graph.
const MAIN: usize = 0;
const PERIOD: usize = 1;

thread_local! {
    static STATS: RefCell<Option<Stats>> = const { RefCell::new(None) };
    /// The window, while it is open.
    static OPEN: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    /// Nodes the user expanded or collapsed, which stay that way the next time the tree
    /// is filled, for as long as the app runs (the C++ `node::expanded`).
    static EXPANDED: RefCell<HashSet<NodeId>> = RefCell::new(HashSet::new());
    /// The first day of the range, kept from one opening to the next. The C++ app starts
    /// it at the oldest day in the database.
    static START: Cell<Option<Date>> = const { Cell::new(None) };
    /// The filter the window last showed. The tray menu's "(view)" exports take it,
    /// after the window closed too, as in the C++ app.
    static VIEW: RefCell<Option<Filter>> = const { RefCell::new(None) };
    /// Set while this code moves the tree's selection itself.
    static SETTING_SELECTION: Cell<bool> = const { Cell::new(false) };
    static GRAPH_REGISTERED: Cell<bool> = const { Cell::new(false) };
}

/// What the tray menu's "(view)" exports take: what the window last showed, or, if it
/// hasn't been open yet, every day up to today with nothing filtered out.
pub fn view_filter(tree: &Tree) -> Filter {
    VIEW.with_borrow(Clone::clone).unwrap_or_else(|| {
        let today = local_now().date;
        Filter {
            first: stats::first_day(tree).map_or(today, |d| d.min(today)),
            last: today,
            tag: None,
            text: String::new(),
        }
    })
}

/// Tells the window, if it is open, that the database changed under it (a merge), so
/// it shows the new numbers.
pub fn data_changed() {
    let open = OPEN.get();
    if !open.is_invalid() {
        // SAFETY: posting only queues a message; a window that closed meanwhile drops it.
        let _ = unsafe { PostMessageW(Some(open), WM_DATA_CHANGED, WPARAM(0), LPARAM(0)) };
    }
}

/// Opens the statistics window, or brings it to the front if it is open already.
pub fn show(owner: HWND) {
    let open = OPEN.get();
    if !open.is_invalid() {
        // SAFETY: the window is still open, or this fails harmlessly.
        let _ = unsafe { SetForegroundWindow(open) };
        return;
    }
    if !register_classes() {
        return;
    }
    // SAFETY: the template is a resource of this executable and the procedure one of its
    // functions.
    unsafe {
        DialogBoxParamW(
            Some(instance()),
            resource(IDD_STATS),
            Some(owner),
            Some(dialog_proc),
            LPARAM(0),
        )
    };
    OPEN.set(HWND::default());
}

/// Makes sure the controls the window uses exist: the date pickers and the others need
/// the common controls registered, and the graph is a class of its own.
fn register_classes() -> bool {
    let controls = INITCOMMONCONTROLSEX {
        dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_TREEVIEW_CLASSES
            | ICC_LISTVIEW_CLASSES
            | ICC_TAB_CLASSES
            | ICC_BAR_CLASSES
            | ICC_DATE_CLASSES,
    };
    // SAFETY: controls is a valid INITCOMMONCONTROLSEX.
    let _ = unsafe { InitCommonControlsEx(&controls) };
    if GRAPH_REGISTERED.get() {
        return true;
    }
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(graph_proc),
        hInstance: instance(),
        // SAFETY: loads a system cursor.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        lpszClassName: GRAPH_CLASS,
        ..Default::default()
    };
    // SAFETY: the class is a valid WNDCLASSEXW whose procedure is a function of this
    // executable.
    let registered = unsafe { RegisterClassExW(&class) } != 0;
    GRAPH_REGISTERED.set(registered);
    registered
}

/// Runs `f` on the window's state, unless it is closed or busy with another message.
fn with<R>(f: impl FnOnce(&mut Stats) -> R) -> Option<R> {
    STATS.with(|stats| {
        let mut stats = stats.try_borrow_mut().ok()?;
        Some(f(stats.as_mut()?))
    })
}

/// Like [`with`], for painting, which only reads.
fn with_ref<R>(f: impl FnOnce(&Stats) -> R) -> Option<R> {
    STATS.with(|stats| {
        let stats = stats.try_borrow().ok()?;
        Some(f(stats.as_ref()?))
    })
}

/// What one tree's items stand for.
#[derive(Default)]
struct TreeItems {
    /// The totals its rows show.
    acc: Option<Accumulation>,
    /// The time a full-width bar stands for.
    scale: u64,
    /// The node of each item: its parameter less one.
    nodes: Vec<NodeId>,
}

/// One row of a tree, in the order the rows are added, parents first.
struct FlatRow {
    parent: Option<usize>,
    label: String,
    node: NodeId,
    expanded: bool,
}

struct Stats {
    dialog: HWND,
    tab: HWND,
    tab_height: i32,
    slider: HWND,
    tree: HWND,
    period_tree: HWND,
    graph: HWND,
    tags: HWND,
    tag_times: HWND,
    period_combo: HWND,
    normalized_check: HWND,
    period_label: HWND,
    quick: HWND,
    start_picker: HWND,
    end_picker: HWND,
    tip: Option<TrackingTip>,
    images: HIMAGELIST,
    tag_brushes: Vec<Brush>,
    white: Brush,
    grey: Brush,
    selected_brush: Brush,

    filter: Filter,
    trees: [TreeItems; 2],
    /// The nodes whose items are selected. The tree view has no multiple selection of
    /// its own, so this holds it, and the items' selected state is set to match.
    selected: HashSet<NodeId>,
    /// What a shift click or shift arrow extends the selection from.
    anchor: Option<NodeId>,

    bars: Vec<Bar>,
    period: Period,
    normalized: bool,
    /// A day in the selected bar, which keeps the selection on the same period when the
    /// bars are rebuilt.
    selected_day: Option<Date>,
    selected_bar: Option<usize>,
    scroll: i32,
    time_tab: bool,
}

extern "system" fn dialog_proc(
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
                .then(|| menu_tip(wparam.0 as u16))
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
            if with(Stats::render).is_none() {
                // Busy, which a posted message shouldn't find it: try again.
                // SAFETY: posts to our own dialog.
                let _ =
                    unsafe { PostMessageW(Some(dialog), WM_DATA_CHANGED, WPARAM(0), LPARAM(0)) };
            }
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

/// `WM_NOTIFY`, which the windows crate keeps with the common controls.
const WM_NOTIFY_ID: u32 = 0x004E;

fn dpi_scale(window: HWND, value: i32) -> i32 {
    // SAFETY: no pointers involved.
    let dpi = unsafe { GetDpiForWindow(window) }.max(96);
    value * dpi as i32 / 96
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

fn invalidate(window: HWND) {
    // SAFETY: no pointers involved.
    let _ = unsafe { InvalidateRect(Some(window), None, true) };
}

fn key_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: no pointers involved.
    let state = unsafe { GetKeyState(i32::from(key.0)) };
    state < 0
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
    let _ = unsafe { SetWindowSubclass(tree, Some(tree_proc), 1, 0) };
    let tip = create_edit_menu(dialog);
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
    let graph = child(GRAPH_CLASS, WINDOW_EX_STYLE(0), WS_HSCROLL.0, 0);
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

/// Adds the Edit menu, which lists the tree's keys, and the tip that explains each item.
fn create_edit_menu(dialog: HWND) -> Option<TrackingTip> {
    // SAFETY: the menus are attached to the dialog, which destroys them with it; the
    // strings are literals.
    unsafe {
        let edit = CreatePopupMenu().ok()?;
        for (id, text) in [
            (Some(MENU_SELECT_ALL), w!("Select &All\tCtrl+A")),
            (None, PCWSTR::null()),
            (Some(MENU_APPLY_TAG), w!("Apply &Tag to Nodes\tT")),
            (Some(MENU_OVERRIDE), w!("Manual &Override...\tCtrl+C")),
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

fn menu_tip(id: u16) -> Option<&'static str> {
    Some(match id {
        MENU_SELECT_ALL => {
            "Selects every node the tree is currently showing. Nodes folded away inside a \
             collapsed parent are not included."
        }
        MENU_APPLY_TAG => {
            "Gives every selected node the tag that is highlighted in the tag list below.\r\n\
             Warning: irreversible, the tags it replaces are not remembered."
        }
        MENU_OVERRIDE => {
            "Scales the time recorded on every selected node by a percentage, for correcting \
             time that was tracked wrongly.\r\nWarning: irreversible."
        }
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
        _ if id_i32 == IDC_APPLY_TAG && code == BN_CLICKED => apply_tag(),
        MENU_APPLY_TAG => apply_tag(),
        MENU_SELECT_ALL => {
            with(Stats::select_all);
        }
        MENU_OVERRIDE => scale_selection(dialog),
        MENU_HIDE => edit_selection(edit::hide),
        MENU_UNHIDE => edit_selection(edit::unhide),
        MENU_MERGE_SUBSTRING => merge_substring_siblings(dialog),
        MENU_MERGE => merge_selection(dialog),
        MENU_DELETE => delete_selection(dialog),
        _ => return false,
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

/// The selected nodes that are still in the tree, as the tree lists them.
fn live_selection() -> Option<Vec<NodeId>> {
    let nodes = with(|s| s.selected_nodes())?;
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
    let Some(nodes) = live_selection() else {
        return;
    };
    if app::with(|app| f(&mut app.db_mut().tree, &nodes)) == Some(true) {
        with(Stats::render);
    }
}

fn apply_tag() {
    let Some(tag) = with(|s| list_focused(s.tags)).flatten() else {
        return;
    };
    edit_selection(|tree, nodes| edit::apply_tag(tree, nodes, tag as u8));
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
    edit_selection(|tree, nodes| edit::scale_time(tree, nodes, percent));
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
            custom_draw(dialog, which, draw)
        }
        TVN_KEYDOWN if id == IDC_TREE => {
            // SAFETY: TVN_KEYDOWN comes with an NMTVKEYDOWN.
            let key = unsafe { &*(lparam.0 as *const NMTVKEYDOWN) }.wVKey;
            tree_key(dialog, key)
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

/// The tree's keys for the Edit menu. Returns nonzero for keys it used, which keeps them
/// out of the tree's search by typing.
fn tree_key(dialog: HWND, key: u16) -> isize {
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

/// Renames a tag once its label edit ended. The notification asks the list to keep its
/// old label, which is right if the name got cut short, so the name that was kept goes
/// in by hand. The edit ends wherever the focus moves, which can be while the state is
/// busy with another message, and then that has to wait until it isn't.
fn rename_tag(dialog: HWND, index: usize, mut name: String) {
    truncate_utf8(&mut name, MAX_TAG_NAME);
    let renamed = app::with(|app| app.rename_tag(index, name.clone()));
    if renamed == Some(true) && with(|s| s.show_tag_name(index, &name)).is_none() {
        // SAFETY: posts to our own dialog.
        let _ = unsafe { PostMessageW(Some(dialog), WM_SHOW_TAG_NAME, WPARAM(index), LPARAM(0)) };
    }
}

fn custom_draw(dialog: HWND, which: usize, draw: &NMTVCUSTOMDRAW) -> isize {
    match draw.nmcd.dwDrawStage {
        CDDS_PREPAINT => (CDRF_NOTIFYPOSTPAINT | CDRF_NOTIFYITEMDRAW) as isize,
        CDDS_ITEMPREPAINT => CDRF_NOTIFYPOSTPAINT as isize,
        CDDS_ITEMPOSTPAINT => {
            if with_ref(|s| s.draw_bar(which, draw)).is_none() {
                // SAFETY: posts to our own dialog.
                let _ =
                    unsafe { PostMessageW(Some(dialog), WM_REPAINT_TREES, WPARAM(0), LPARAM(0)) };
            }
            CDRF_DODEFAULT as isize
        }
        _ => 0,
    }
}

/// The tree's own multiple selection: ctrl and shift get dealt with before the control
/// sees them.
extern "system" fn tree_proc(
    tree: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: passes the message on to the tree view unchanged.
    let default = || unsafe { DefSubclassProc(tree, message, wparam, lparam) };
    match message {
        WM_LBUTTONDOWN => {
            let (x, y) = (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
            let Some(item) = tree_hit(tree, x, y) else {
                return default();
            };
            let shift = key_down(VK_SHIFT);
            if shift || key_down(VK_CONTROL) {
                // SAFETY: our own control.
                let _ = unsafe { SetFocus(Some(tree)) };
                with(|s| s.click(item, shift));
                return LRESULT(0);
            }
            // A plain click on the item the caret is already on is no change to the
            // control, so it reports none and the rest of the selection gets dropped here.
            if tree_caret(tree) == Some(item) {
                let result = default();
                with(|s| {
                    let node = s.item_node(MAIN, tree_item(tree, item).map_or(0, |i| i.0));
                    s.select_only(node);
                    s.refresh_selection();
                });
                return result;
            }
            default()
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u16;
            if key_down(VK_CONTROL) {
                if key == u16::from(b'A') {
                    with(Stats::select_all);
                    return LRESULT(0);
                }
            } else if key_down(VK_SHIFT)
                && [VK_UP, VK_DOWN, VK_PRIOR, VK_NEXT, VK_HOME, VK_END]
                    .iter()
                    .any(|k| k.0 == key)
            {
                // The control moves the caret first, which cuts the selection back to
                // just that one item.
                let anchor = with(|s| s.anchor).flatten();
                let result = default();
                if let Some(caret) = tree_caret(tree) {
                    with(|s| {
                        s.extend_selection(anchor, caret);
                        s.refresh_selection();
                    });
                }
                return result;
            }
            default()
        }
        _ => default(),
    }
}

impl Stats {
    fn px(&self, value: i32) -> i32 {
        dpi_scale(self.dialog, value)
    }

    fn tree_window(&self, which: usize) -> HWND {
        if which == MAIN {
            self.tree
        } else {
            self.period_tree
        }
    }

    /// The node an item of one of the trees stands for, from the item's parameter.
    fn item_node(&self, which: usize, param: isize) -> Option<NodeId> {
        let index = usize::try_from(param).ok()?.checked_sub(1)?;
        self.trees[which].nodes.get(index).copied()
    }

    /// Accumulates the date range and puts it in the tree and the graph (C++
    /// `rendertree`).
    fn render(&mut self) {
        let filter = self.filter.clone();
        VIEW.set(Some(filter.clone()));
        let Some((acc, rows, scale)) = app::with(|app| {
            let tree = &app.db().tree;
            let acc = stats::accumulate(tree, &filter);
            let (rows, scale) = rows_of(tree, &acc, app.settings());
            (acc, rows, scale)
        }) else {
            return;
        };
        self.bars = graph::bars(acc.days(), self.period);
        self.fill(MAIN, acc, &rows, scale);
        // The items are all new ones, so the selection has to be put back onto them.
        self.refresh_selection();
        // The bars were just rebuilt, which is where a selection that fell out of the
        // range or lost all its time gets dropped.
        self.find_selected_bar();
        self.show_selected_period();
        if self.time_tab {
            self.render_period_tree();
        }
        self.update_scroll();
        invalidate(self.graph);
    }

    /// Puts rows in one of the trees.
    fn fill(&mut self, which: usize, acc: Accumulation, rows: &[FlatRow], scale: u64) {
        let tree = self.tree_window(which);
        // Emptying the tree reports a selection change that isn't one the user made.
        SETTING_SELECTION.set(true);
        // SAFETY: plain messages to our own control.
        unsafe { SendMessageW(tree, WM_SETREDRAW, Some(WPARAM(0)), None) };
        tree_clear(tree);
        self.trees[which] = TreeItems {
            acc: Some(acc),
            scale,
            nodes: rows.iter().map(|r| r.node).collect(),
        };
        let mut items: Vec<HTREEITEM> = Vec::with_capacity(rows.len());
        for (i, row) in rows.iter().enumerate() {
            let parent = row.parent.map(|p| items[p]);
            items.push(tree_insert(
                tree,
                parent,
                &row.label,
                i as isize + 1,
                row.expanded,
            ));
        }
        // SAFETY: plain messages to our own control.
        unsafe { SendMessageW(tree, WM_SETREDRAW, Some(WPARAM(1)), None) };
        invalidate(tree);
        SETTING_SELECTION.set(false);
    }

    /// The period tree: the selected bar's days, or nothing.
    fn render_period_tree(&mut self) {
        let Some(bar) = self.selected_bar.and_then(|b| self.bars.get(b)) else {
            tree_clear(self.period_tree);
            self.trees[PERIOD] = TreeItems::default();
            return;
        };
        // Days without time inside the period add nothing, so the bar's outermost days
        // with time are range enough.
        let filter = Filter {
            first: bar.first,
            last: bar.last,
            ..self.filter.clone()
        };
        let Some((acc, rows, scale)) = app::with(|app| {
            let tree = &app.db().tree;
            let acc = stats::accumulate(tree, &filter);
            let (rows, scale) = rows_of(tree, &acc, app.settings());
            (acc, rows, scale)
        }) else {
            return;
        };
        self.fill(PERIOD, acc, &rows, scale);
    }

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

    fn show_menu_tip(&self, text: Option<&str>) {
        if let Some(tip) = &self.tip {
            tip.show(text);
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
        self.filter.first = first;
        self.filter.last = last;
        START.set(Some(first));
        date_set(self.start_picker, first);
        date_set(self.end_picker, last);
        self.render();
    }

    fn info_tip(&self, param: isize) -> Option<String> {
        let node = self.item_node(MAIN, param)?;
        let acc = self.trees[MAIN].acc.as_ref()?;
        app::with(|app| {
            let tree = &app.db().tree;
            tree.get(node)?;
            let parent = stats::stats_parent(tree, node);
            Some(stats::format_stats(&acc.totals(node), acc.seconds(parent)))
        })
        .flatten()
    }

    /// Draws a row's bar over its label, a piece per tag, as wide as its share of the
    /// biggest row. Expanded rows get none: their children have them.
    fn draw_bar(&self, which: usize, draw: &NMTVCUSTOMDRAW) {
        let tree = draw.nmcd.hdr.hwndFrom;
        let hdc = draw.nmcd.hdc;
        let item = HTREEITEM(draw.nmcd.dwItemSpec as isize);
        let width = client_rect(tree).right;
        let (Some(mut rc), Some((param, state))) =
            (tree_label_rect(tree, item), tree_item(tree, item))
        else {
            return;
        };
        let Some(node) = self.item_node(which, param) else {
            return;
        };
        if state.0 & TVIS_EXPANDED.0 != 0 && tree_child(tree, item).is_some() {
            rc.left = rc.right;
            rc.right = width;
            // SAFETY: the item's device context, for the length of this notification.
            unsafe { FillRect(hdc, &rc, self.white.0) };
            return;
        }
        let items = &self.trees[which];
        let Some(acc) = &items.acc else {
            return;
        };
        let seconds = acc.seconds(node);
        if seconds == 0 {
            return;
        }
        let total = seconds as f64 / items.scale.max(1) as f64 * f64::from(width - rc.left);
        // The colours multiply with what is drawn already, so the label stays readable.
        const AND_PATTERN: ROP_CODE = ROP_CODE(0x00A0_00C9);
        // SAFETY: the item's device context, for the length of this notification; the
        // brush selected into it is put back.
        unsafe {
            let mut old = None;
            for (tag, tag_seconds) in acc.tags(node).iter().enumerate() {
                if *tag_seconds == 0 {
                    continue;
                }
                let Some(brush) = self.tag_brushes.get(tag) else {
                    continue;
                };
                let width = (total / seconds as f64 * *tag_seconds as f64) as i32;
                let previous = SelectObject(hdc, brush.0.into());
                old.get_or_insert(previous);
                let _ = PatBlt(hdc, rc.left, rc.top, width, rc.bottom - rc.top, AND_PATTERN);
                rc.left += width;
            }
            if let Some(old) = old {
                SelectObject(hdc, old);
            }
        }
    }

    // The selection.

    /// Every item, the ones inside collapsed parents included, with its node.
    fn items(&self, which: usize) -> Vec<(HTREEITEM, Option<NodeId>, bool)> {
        let tree = self.tree_window(which);
        let mut all = Vec::new();
        let mut at = tree_root(tree);
        while let Some(item) = at {
            if let Some((param, state)) = tree_item(tree, item) {
                all.push((
                    item,
                    self.item_node(which, param),
                    state.0 & TVIS_SELECTED.0 != 0,
                ));
            }
            at = tree_walk_next(tree, item);
        }
        all
    }

    /// The selected nodes, in the order the tree lists them.
    fn selected_nodes(&self) -> Vec<NodeId> {
        self.items(MAIN)
            .into_iter()
            .filter_map(|(_, node, _)| node.filter(|n| self.selected.contains(n)))
            .collect()
    }

    /// Puts the highlight on exactly the items whose node is selected.
    fn refresh_selection(&self) {
        for (item, node, shown) in self.items(MAIN) {
            let selected = node.is_some_and(|n| self.selected.contains(&n));
            // Items that are right already are left alone rather than marked for a
            // redraw they don't need.
            if selected != shown {
                tree_set_selected(self.tree, item, selected);
            }
        }
    }

    fn select_only(&mut self, node: Option<NodeId>) {
        self.selected.clear();
        self.selected.extend(node);
        self.anchor = node;
    }

    /// Ctrl-A takes everything the tree shows, so nodes folded away inside a collapsed
    /// parent stay out of it.
    fn select_all(&mut self) {
        self.selected.clear();
        let mut first = None;
        let mut at = tree_root(self.tree);
        while let Some(item) = at {
            if let Some(node) =
                tree_item(self.tree, item).and_then(|(p, _)| self.item_node(MAIN, p))
            {
                self.selected.insert(node);
                first.get_or_insert(node);
            }
            at = tree_next_visible(self.tree, item);
        }
        self.anchor = first;
        self.refresh_selection();
    }

    /// The item a node is shown in, unless it is folded away or not in the tree.
    fn visible_item(&self, node: NodeId) -> Option<HTREEITEM> {
        let mut at = tree_root(self.tree);
        while let Some(item) = at {
            if tree_item(self.tree, item).and_then(|(p, _)| self.item_node(MAIN, p)) == Some(node) {
                return Some(item);
            }
            at = tree_next_visible(self.tree, item);
        }
        None
    }

    /// Selects everything between two items as the tree shows them.
    fn select_range(&mut self, from: HTREEITEM, to: HTREEITEM) {
        self.selected.clear();
        let mut edges = 0;
        let mut at = tree_root(self.tree);
        while let Some(item) = at {
            edges += usize::from(item == from) + usize::from(item == to);
            if edges > 0
                && let Some(node) =
                    tree_item(self.tree, item).and_then(|(p, _)| self.item_node(MAIN, p))
            {
                self.selected.insert(node);
            }
            // Both ends have been passed, whichever of the two came first.
            if edges >= 2 {
                break;
            }
            at = tree_next_visible(self.tree, item);
        }
    }

    fn extend_selection(&mut self, anchor: Option<NodeId>, to: HTREEITEM) {
        let from = anchor.and_then(|a| self.visible_item(a));
        self.select_range(from.unwrap_or(to), to);
        // Shift selecting again keeps growing the range from the same anchor.
        self.anchor =
            anchor.or_else(|| tree_item(self.tree, to).and_then(|(p, _)| self.item_node(MAIN, p)));
    }

    /// A ctrl click toggles one node; a shift click selects the range from wherever the
    /// last plain or ctrl click left the anchor.
    fn click(&mut self, item: HTREEITEM, shift: bool) {
        let Some(node) = tree_item(self.tree, item).and_then(|(p, _)| self.item_node(MAIN, p))
        else {
            return;
        };
        if shift {
            self.extend_selection(self.anchor, item);
        } else {
            if !self.selected.remove(&node) {
                self.selected.insert(node);
            }
            self.anchor = Some(node);
        }
        // Moving the caret makes the control select that item by itself, so the rest of
        // the selection is put back after it.
        SETTING_SELECTION.set(true);
        tree_select(self.tree, item);
        SETTING_SELECTION.set(false);
        self.refresh_selection();
    }

    // The time graph.

    /// The graph's inside, within a one pixel frame.
    fn graph_area(&self) -> RECT {
        let mut r = client_rect(self.graph);
        // SAFETY: r is a valid RECT.
        let _ = unsafe { InflateRect(&mut r, -1, -1) };
        r
    }

    fn graph_layout(&self, width: i32) -> graph::Layout {
        graph::layout(
            &self.bars,
            self.period,
            width,
            self.px(graph::MIN_BAR_WIDTH),
        )
    }

    /// Keeps the selection on the bar of the same period, and drops it when the day it
    /// was on no longer has a bar.
    fn find_selected_bar(&mut self) {
        self.selected_bar = self
            .selected_day
            .and_then(|day| self.bars.iter().position(|b| b.contains(day)));
        if self.selected_bar.is_none() {
            self.selected_day = None;
        }
    }

    fn select_bar(&mut self, bar: Option<usize>) {
        if bar == self.selected_bar {
            return;
        }
        self.selected_bar = bar;
        self.selected_day = bar.and_then(|b| self.bars.get(b)).map(|b| b.first);
        self.show_selected_period();
        self.render_period_tree();
        invalidate(self.graph);
    }

    /// The label and the tag list beside the graph, for the selected bar.
    fn show_selected_period(&self) {
        let bar = self.selected_bar.and_then(|b| self.bars.get(b));
        let label = bar.map_or_else(
            || BAR_CLICK_PROMPT.to_owned(),
            |b| self.period.label(b.first),
        );
        // SAFETY: the string outlives the call.
        let _ = unsafe { SetWindowTextW(self.period_label, &HSTRING::from(label)) };
        list_clear(self.tag_times);
        let Some(bar) = bar else {
            return;
        };
        let names = app::with(|app| {
            app.settings()
                .tags
                .iter()
                .map(|t| t.name.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
        // The bars name their tags only by colour, so the selected one's get listed with
        // what each holds, most time first to match how they stack up.
        for (i, (tag, seconds)) in bar.tags_by_time().into_iter().enumerate() {
            let name = names.get(tag).map_or("", String::as_str);
            list_insert(self.tag_times, i, name, tag as i32);
            // The level that always spells out hours and minutes, so the column reads
            // as one.
            list_set_text(
                self.tag_times,
                i,
                1,
                &stats::format_duration(seconds, 2),
                None,
            );
        }
    }

    /// Puts a tag's new name in the tag list, and in the one beside the graph.
    fn show_tag_name(&self, index: usize, name: &str) {
        list_set_text(self.tags, index, 0, name, Some(index as i32));
        self.show_selected_period();
    }

    /// Regrouping the same days into longer or shorter bars keeps whichever period the
    /// selected day ended up in.
    fn set_period(&mut self, period: Period) {
        if period == self.period {
            return;
        }
        self.period = period;
        let Some(acc) = &self.trees[MAIN].acc else {
            return;
        };
        self.bars = graph::bars(acc.days(), period);
        self.find_selected_bar();
        self.show_selected_period();
        self.render_period_tree();
        self.update_scroll();
        // Bars of a different width put the interesting end of the range elsewhere.
        self.scroll_to(i32::MAX);
        invalidate(self.graph);
    }

    /// Sizing the bars has to agree between painting, clicking and the scroll bar.
    fn update_scroll(&mut self) {
        let area = self.graph_area();
        let width = area.right - area.left;
        let layout = self.graph_layout(width);
        let info = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            nMin: 0,
            nMax: (layout.total_width - 1).max(0),
            nPage: width.max(1) as u32,
            nPos: self.scroll,
            nTrackPos: 0,
        };
        // SAFETY: info is a valid SCROLLINFO; the graph is our own window. The scroll
        // bar coming or going resizes the graph, which defers to WM_GRAPH_RESIZED.
        unsafe {
            SetScrollInfo(self.graph, SB_HORZ, &info, true);
            // The scroll bar clamps the position to the range it was just given.
            self.scroll = GetScrollPos(self.graph, SB_HORZ);
        }
    }

    fn scroll_info(&self) -> SCROLLINFO {
        let mut info = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS | SIF_TRACKPOS,
            ..Default::default()
        };
        // SAFETY: info is a valid SCROLLINFO to fill.
        let _ = unsafe { GetScrollInfo(self.graph, SB_HORZ, &mut info) };
        info
    }

    fn scroll_to(&mut self, pos: i32) {
        let info = self.scroll_info();
        let max = info.nMax - info.nPage as i32 + 1;
        let pos = pos.min(max).max(info.nMin);
        if pos == self.scroll {
            return;
        }
        self.scroll = pos;
        // SAFETY: our own window.
        unsafe { SetScrollPos(self.graph, SB_HORZ, pos, true) };
        invalidate(self.graph);
    }

    fn graph_hit(&self, x: i32, y: i32) -> Option<usize> {
        let area = self.graph_area();
        if x < area.left || x >= area.right || y < area.top || y >= area.bottom {
            return None;
        }
        let layout = self.graph_layout(area.right - area.left);
        graph::hit(&self.bars, &layout, x - area.left, self.scroll)
    }

    fn paint_graph(&self, hdc: windows::Win32::Graphics::Gdi::HDC) {
        let all = client_rect(self.graph);
        let area = self.graph_area();
        // SAFETY: the paint DC of our own window, for the length of WM_PAINT.
        unsafe {
            FillRect(hdc, &all, self.grey.0);
            FillRect(hdc, &area, self.white.0);
        }
        let layout = self.graph_layout(area.right - area.left);
        if layout.scale == 0 {
            return;
        }
        // Wide bars get a wider gap between them; narrow ones would disappear into it.
        let gap = (layout.bar_width / 8).clamp(1, 6);
        let height = area.bottom - area.top;
        for (i, bar) in self.bars.iter().enumerate() {
            let x = area.left + i as i32 * layout.bar_width - self.scroll;
            let mut rt = RECT {
                left: x,
                top: area.top,
                right: x + layout.bar_width - gap,
                bottom: area.bottom,
            };
            if rt.right <= area.left || rt.left >= area.right {
                continue;
            }
            rt.left = rt.left.max(area.left);
            rt.right = rt.right.min(area.right);
            let selected = self.selected_bar == Some(i);
            // SAFETY: as above; the brushes are this window's or stock ones.
            unsafe {
                if selected {
                    FillRect(hdc, &rt, self.selected_brush.0);
                }
                for segment in graph::segments(bar, &layout, self.period, self.normalized, height) {
                    let piece = RECT {
                        top: area.top + segment.top,
                        bottom: area.top + segment.bottom,
                        ..rt
                    };
                    if let Some(brush) = self.tag_brushes.get(segment.tag) {
                        FillRect(hdc, &piece, brush.0);
                    }
                }
                // Normalized bars all reach the top, which leaves the selected one's
                // backing fill covered, so it gets an outline as well.
                if selected {
                    FrameRect(hdc, &rt, HBRUSH(GetStockObject(BLACK_BRUSH).0));
                }
            }
        }
    }
}

/// The rows of a tree, parents before children, and its bar scale.
fn rows_of(tree: &Tree, acc: &Accumulation, settings: &Settings) -> (Vec<FlatRow>, u64) {
    EXPANDED.with_borrow(|expanded| {
        let view = View {
            min_filter_minutes: settings.min_filter_minutes,
            fold_level: settings.fold_level,
            expanded,
        };
        let Some(top) = stats::top_row(tree, acc, &view) else {
            return (Vec::new(), 1);
        };
        let scale = stats::bar_scale(tree, acc, &top);
        let mut rows = Vec::new();
        let mut stack = vec![(top, None)];
        while let Some((row, parent)) = stack.pop() {
            let index = rows.len();
            let children = stats::child_rows(tree, acc, &view, &row);
            rows.push(FlatRow {
                parent,
                label: row.label,
                node: row.node,
                expanded: row.expanded,
            });
            stack.extend(children.into_iter().rev().map(|c| (c, Some(index))));
        }
        (rows, scale)
    })
}

extern "system" fn graph_proc(
    graph: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: paints our own window between BeginPaint and EndPaint.
            unsafe {
                let hdc = BeginPaint(graph, &mut ps);
                let painted = with_ref(|s| s.paint_graph(hdc)).is_some();
                let _ = EndPaint(graph, &ps);
                if !painted {
                    // Painting came in while the state was busy: try again once it isn't.
                    let _ = InvalidateRect(Some(graph), None, false);
                }
            }
            LRESULT(0)
        }
        WM_SIZE | WM_GRAPH_RESIZED => {
            if with(|s| {
                s.update_scroll();
                invalidate(graph);
            })
            .is_none()
            {
                // SAFETY: posts to our own window.
                let _ =
                    unsafe { PostMessageW(Some(graph), WM_GRAPH_RESIZED, WPARAM(0), LPARAM(0)) };
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            // So the wheel and the arrow keys scroll the graph the user just clicked on.
            // SAFETY: our own window.
            let _ = unsafe { SetFocus(Some(graph)) };
            let (x, y) = (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
            with(|s| {
                if let Some(bar) = s.graph_hit(x, y) {
                    s.select_bar(Some(bar));
                }
            });
            LRESULT(0)
        }
        WM_GETDLGCODE => LRESULT(DLGC_WANTARROWS as isize),
        WM_MOUSEWHEEL => {
            let delta = i32::from((wparam.0 >> 16) as i16);
            with(|s| {
                let step = s.px(SCROLL_STEP);
                s.scroll_to(s.scroll - delta * step / 120);
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u16;
            let handled = with(|s| {
                let info = s.scroll_info();
                let step = s.px(SCROLL_STEP);
                let page = info.nPage as i32;
                let pos = match key {
                    k if k == VK_LEFT.0 => s.scroll - step,
                    k if k == VK_RIGHT.0 => s.scroll + step,
                    k if k == VK_PRIOR.0 => s.scroll - page,
                    k if k == VK_NEXT.0 => s.scroll + page,
                    k if k == VK_HOME.0 => info.nMin,
                    k if k == VK_END.0 => info.nMax,
                    _ => return false,
                };
                s.scroll_to(pos);
                true
            });
            if handled == Some(true) {
                LRESULT(0)
            } else {
                // SAFETY: passes the message on unchanged.
                unsafe { DefWindowProcW(graph, message, wparam, lparam) }
            }
        }
        WM_HSCROLL => {
            with(|s| {
                let info = s.scroll_info();
                let step = s.px(SCROLL_STEP);
                let page = info.nPage as i32;
                let pos = match wparam.0 as u16 {
                    0 => s.scroll - step,    // SB_LINELEFT
                    1 => s.scroll + step,    // SB_LINERIGHT
                    2 => s.scroll - page,    // SB_PAGELEFT
                    3 => s.scroll + page,    // SB_PAGERIGHT
                    4 | 5 => info.nTrackPos, // SB_THUMBPOSITION, SB_THUMBTRACK
                    6 => info.nMin,          // SB_LEFT
                    7 => info.nMax,          // SB_RIGHT
                    _ => return,
                };
                s.scroll_to(pos);
            });
            LRESULT(0)
        }
        // SAFETY: passes the message on unchanged.
        _ => unsafe { DefWindowProcW(graph, message, wparam, lparam) },
    }
}
