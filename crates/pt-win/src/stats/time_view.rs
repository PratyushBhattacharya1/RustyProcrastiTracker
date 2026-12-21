//! The Time View graph, its scroll bar, and the selected period's totals.

use std::cell::Cell;

use pt_core::stats::graph::{self, Period};
use pt_core::{
    NodeId,
    stats::{self, Filter},
};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, BeginPaint, COLOR_HIGHLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT, DC_BRUSH, EndPaint,
    FillRect, FrameRect, GetDCBrushColor, GetStockObject, GetSysColorBrush, HBRUSH, InflateRect,
    InvalidateRect, PAINTSTRUCT, SetDCBrushColor,
};
use windows::Win32::UI::Controls::{SetScrollInfo, SetScrollPos};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_END, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DLGC_WANTARROWS, DefWindowProcW, GetScrollInfo, GetScrollPos, IDC_ARROW, LoadCursorW,
    RegisterClassExW, SB_HORZ, SCROLLINFO, SIF_PAGE, SIF_POS, SIF_RANGE, SIF_TRACKPOS,
    SetWindowTextW, WM_APP, WM_GETDLGCODE, WM_HSCROLL, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEWHEEL,
    WM_PAINT, WM_SIZE, WNDCLASSEXW,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::app;
use crate::controls::{client_rect, list_clear, list_insert, list_set_text, tab_select};
use crate::theme::{self, Theme};
use crate::util::instance;

use super::{MAIN, Stats, invalidate, retry_if_busy, with, with_ref};

/// The graph window's class.
pub(super) const GRAPH_CLASS: PCWSTR = w!("PTTIMEGRAPH");
/// Posted to the graph when its size changed while the state was busy.
const WM_GRAPH_RESIZED: u32 = WM_APP + 1;

const BAR_CLICK_PROMPT: &str = "Click a bar in the graph...";
/// Pixels the graph scrolls per arrow click or wheel notch.
const SCROLL_STEP: i32 = 40;

thread_local! {
    static GRAPH_REGISTERED: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn register_class() -> bool {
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

impl Stats {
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
    pub(super) fn find_selected_bar(&mut self) {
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
    pub(super) fn show_selected_period(&self) {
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
        // The bars name their tags only by colour, so the selected one's get listed with
        // what each holds, most time first to match how they stack up.
        for (i, (tag, seconds)) in bar.tags_by_time().into_iter().enumerate() {
            let name = self
                .tag_catalog
                .get(tag)
                .map_or("", |tag| tag.name.as_str());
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

    pub(super) fn focus_graph(&mut self, node: NodeId) {
        self.graph_node = Some(node);
        self.render();
        tab_select(self.tab, 1);
        self.show_tab(true);
        // SAFETY: move focus from the hidden tree to a visible control of this dialog.
        let _ = unsafe { SetFocus(Some(self.tab)) };
    }

    /// Regrouping the same days into longer or shorter bars keeps whichever period the
    /// selected day ended up in.
    pub(super) fn set_period(&mut self, period: Period) {
        if period == self.period {
            return;
        }
        self.period = period;
        if let Some(node) = self.graph_node {
            let Some(bars) = app::with(|app| {
                let filter = Filter {
                    subtree: Some(node),
                    ..self.filter.clone()
                };
                let acc = stats::accumulate(&app.db().tree, &filter);
                graph::bars(acc.days(), period)
            }) else {
                return;
            };
            self.bars = bars;
        } else if let Some(acc) = &self.trees[MAIN].acc {
            self.bars = graph::bars(acc.days(), period);
        } else {
            return;
        }
        self.find_selected_bar();
        self.show_selected_period();
        self.render_period_tree();
        self.update_scroll();
        // Bars of a different width put the interesting end of the range elsewhere.
        self.scroll_to(i32::MAX);
        invalidate(self.graph);
    }

    /// Sizing the bars has to agree between painting, clicking and the scroll bar.
    pub(super) fn update_scroll(&mut self) {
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

    pub(super) fn scroll_to(&mut self, pos: i32) {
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
        let theme = theme::of(self.dialog);
        // SAFETY: these are stock and system brush handles; the window does not own them.
        let (frame, background, selection, outline) = unsafe {
            match theme {
                Theme::Light => (
                    self.grey.0,
                    self.white.0,
                    self.selected_brush.0,
                    HBRUSH(GetStockObject(BLACK_BRUSH).0),
                ),
                Theme::Dark => theme::DARK.with(|colors| {
                    (
                        colors.background.0,
                        colors.surface.0,
                        colors.selected.0,
                        colors.accent.0,
                    )
                }),
                Theme::HighContrast => (
                    GetSysColorBrush(COLOR_WINDOWTEXT),
                    GetSysColorBrush(COLOR_WINDOW),
                    GetSysColorBrush(COLOR_WINDOW),
                    GetSysColorBrush(COLOR_HIGHLIGHT),
                ),
            }
        };
        // SAFETY: the paint DC of our own window, for the length of WM_PAINT.
        unsafe {
            FillRect(hdc, &all, frame);
            FillRect(hdc, &area, background);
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
                    FillRect(hdc, &rt, selection);
                }
                let brush = HBRUSH(GetStockObject(DC_BRUSH).0);
                let old_color = GetDCBrushColor(hdc);
                for segment in graph::segments(bar, &layout, self.period, self.normalized, height) {
                    let piece = RECT {
                        top: area.top + segment.top,
                        bottom: area.top + segment.bottom,
                        ..rt
                    };
                    if theme == Theme::HighContrast {
                        FillRect(hdc, &piece, GetSysColorBrush(COLOR_WINDOWTEXT));
                    } else if let Some(tag) = self.tag_catalog.get(segment.tag) {
                        SetDCBrushColor(hdc, COLORREF(tag.color.to_colorref()));
                        FillRect(hdc, &piece, brush);
                    }
                }
                SetDCBrushColor(hdc, old_color);
                // Normalized bars all reach the top, which leaves the selected one's
                // backing fill covered, so it gets an outline as well.
                if selected {
                    FrameRect(hdc, &rt, outline);
                }
            }
        }
    }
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
            retry_if_busy(
                graph,
                WM_GRAPH_RESIZED,
                WPARAM(0),
                with(|s| {
                    s.update_scroll();
                    invalidate(graph);
                }),
            );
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
