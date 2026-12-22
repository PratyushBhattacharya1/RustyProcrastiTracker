//! The statistics window: the "Statistics" tab with the tree of where the time went and
//! its filters, tags and Edit menu, the "Time View" tab with a bar graph per day, week,
//! month or year, and the "Timeline" tab with one day in order. The layout of the first
//! two is the C++ app's (`IDD_PROPPAGE_LARGE` in `res/procrastitracker.rc`), their
//! behaviour follows `src/statview.h`, and the numbers come from [`pt_core::stats`].
//!
//! The window is modal, like the C++ one, and the tracker goes on sampling while it is
//! open. Its state lives in a thread-local cell that each message borrows for as long as
//! it is handled; nothing that runs a message loop (a message box, the input box, the
//! tree's own click handling) runs while it is borrowed. Controls send some
//! notifications back while they are being filled in, and those find the state borrowed
//! and are skipped, which is also how the C++ app treats the selection changes it makes
//! itself.

mod dialog;
mod filters;
mod menu;
mod tags;
mod time_view;
mod timeline;
mod tree;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use pt_core::stats::graph::{Bar, Period, Slots, Spacing};
use pt_core::stats::timeline::TimeInHours;
use pt_core::stats::{self, Accumulation, Filter, Row};
use pt_core::{Date, NodeId, Tag};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::UI::Controls::{
    HIMAGELIST, ICC_BAR_CLASSES, ICC_DATE_CLASSES, ICC_LISTVIEW_CLASSES, ICC_TAB_CLASSES,
    ICC_TREEVIEW_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY};
use windows::Win32::UI::WindowsAndMessaging::{DialogBoxParamW, PostMessageW, WM_APP};

use crate::app::App;
use crate::controls::{Brush, TrackingTip};
use crate::dialogs;
use crate::util::{instance, local_now, resource};

/// Posted to the dialog when a tree painted while the state was busy, so its bars got
/// left out.
const WM_REPAINT_TREES: u32 = WM_APP + 2;
/// Posted to the dialog when the database changed outside it.
const WM_DATA_CHANGED: u32 = WM_APP + 4;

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
}

/// What the tray menu's "(view)" exports take: what the window last showed, or, if it
/// hasn't been open yet, every day up to today with nothing filtered out.
pub fn view_filter(app: &App) -> Result<Filter, pt_store::Error> {
    let mut filter = VIEW.with_borrow(Clone::clone).unwrap_or_else(|| {
        let today = local_now().date;
        Filter {
            first: stats::first_day(&app.db().tree).map_or(today, |d| d.min(today)),
            last: today,
            ..Filter::default()
        }
    });
    let dates = (filter.first, filter.last);
    update_hours(app, &mut filter, dates)?;
    Ok(filter)
}

/// Works out the time within the filter's hours again, if it has any and what it holds
/// is out of date, for the days from the first to the last date.
fn update_hours(
    app: &App,
    filter: &mut Filter,
    dates: (Date, Date),
) -> Result<(), pt_store::Error> {
    if let Some(time) = &filter.hours {
        let tree = &app.db().tree;
        let days = dates.0..=dates.1;
        if time.is_current(&days, tree) {
            return Ok(());
        }
        let intervals = app.store().intervals(tree, &days)?;
        let time = TimeInHours::new(time.hours(), tree, &intervals).covering(days, tree);
        filter.hours = Some(time.into());
    }
    Ok(())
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
    if dialogs::bring_to_front(&OPEN) {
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
            resource(dialog::IDD_STATS),
            Some(owner),
            Some(dialog::dialog_proc),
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
    time_view::register_class() && timeline::register_class()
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

/// Posts a retry for handlers that need to run even if the state was busy. The caller's
/// borrow has ended by the time this receives its result.
///
/// Without any state there is nothing to retry. A closed window can still be there, hidden
/// (see [`dialogs::close`]), after a later one took the state with it, and its retries
/// would go on until it is gone.
fn retry_if_busy(window: HWND, message: u32, wparam: WPARAM, result: Option<()>) {
    let busy = STATS.with(|stats| stats.try_borrow_mut().is_err());
    if result.is_none() && busy {
        // SAFETY: queues a message with no pointers to a statistics window or its graph.
        let _ = unsafe { PostMessageW(Some(window), message, wparam, LPARAM(0)) };
    }
}

/// What one tree's items stand for.
#[derive(Default)]
struct TreeItems {
    /// The totals its rows show.
    acc: Option<Accumulation>,
    /// The time a full-width bar stands for.
    scale: u64,
    /// The row of each item: the item's parameter less one.
    rows: Vec<ItemRow>,
}

/// The row of one item in a tree.
struct ItemRow {
    /// Without its label, which the control keeps.
    row: Row,
    /// Whether the rows under it are in the tree. A closed row gets them when it is first
    /// opened: a big database has far more rows than anyone opens, and adding or removing
    /// them all takes the control a long time.
    filled: bool,
}

/// The tabs, in order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Statistics,
    TimeView,
    Timeline,
}

impl Page {
    const ALL: [(Page, &str); 3] = [
        (Page::Statistics, "Statistics"),
        (Page::TimeView, "Time View"),
        (Page::Timeline, "Timeline"),
    ];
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
    spacing_combo: HWND,
    restore_range: HWND,
    period_label: HWND,
    clear_graph_focus: HWND,
    quick: HWND,
    start_picker: HWND,
    end_picker: HWND,
    tip: Option<TrackingTip>,
    images: HIMAGELIST,
    tag_catalog: Vec<Tag>,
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

    graph_node: Option<NodeId>,
    bars: Vec<Bar>,
    slots: Slots,
    spacing: Spacing,
    graph_navigation: Option<time_view::Navigation>,
    graph_tip: Option<TrackingTip>,
    hovered_bar: Option<usize>,
    period: Period,
    normalized: bool,
    /// A day in the selected bar, which keeps the selection on the same period when the
    /// bars are rebuilt.
    selected_day: Option<Date>,
    selected_bar: Option<usize>,
    scroll: i32,

    timeline: timeline::Timeline,
    page: Page,
}

/// Pixels at 96 dots per inch as pixels on the window's monitor.
pub fn dpi_scale(window: HWND, value: i32) -> i32 {
    // SAFETY: no pointers involved.
    let dpi = unsafe { GetDpiForWindow(window) }.max(96);
    value * dpi as i32 / 96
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

impl Stats {
    fn px(&self, value: i32) -> i32 {
        dpi_scale(self.dialog, value)
    }
}
