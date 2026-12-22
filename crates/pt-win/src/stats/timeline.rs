//! The Timeline tab: what was in front during one day, in order, as a strip coloured by
//! tag and as a list. What it shows comes from [`pt_core::stats::timeline`].

use std::cell::Cell;

use pt_core::stats::timeline::{self as core_timeline, Block, Detail, TimeInHours};
use pt_core::stats::{self, Filter};
use pt_core::{Date, Span, Tree};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, COLOR_WINDOWTEXT, DC_BRUSH, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DrawTextW, EndPaint, FillRect, FrameRect, GetDCBrushColor, GetStockObject, GetSysColorBrush,
    HBRUSH, HDC, HGDIOBJ, InvalidateRect, PAINTSTRUCT, SelectObject, SetBkMode, SetDCBrushColor,
    SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, IDC_ARROW, LoadCursorW, RegisterClassExW, SendMessageW, SetWindowTextW,
    WM_GETFONT, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WM_SETREDRAW, WM_SIZE, WNDCLASSEXW,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::app;
use crate::controls::{
    TrackingTip, client_rect, combo_item_height, combo_selected, date_set, list_clear, list_insert,
    list_select, list_set_column_width, list_set_text, move_window, window_rect,
};
use crate::theme::{self, Theme};
use crate::util::{instance, local_now};

use super::{Stats, invalidate, with, with_ref};

/// The strip's window class, which the dialog template names.
const STRIP_CLASS: PCWSTR = w!("PTTIMELINE");

/// The columns of the list. The last one gets the rest of the width.
pub(super) const COLUMNS: [(&str, i32); 5] = [
    ("Start", 80),
    ("End", 70),
    ("Time", 70),
    ("Tag", 120),
    ("Activity", 300),
];
/// Pixels at 96 dots per inch.
const STRIP_HEIGHT: i32 = 60;
/// Room for a whole summary. With less than this beside the controls it goes below them.
const SUMMARY_WIDTH: i32 = 230;
const HOUR_LABEL_WIDTH: i32 = 44;
const HOUR_LABEL_HEIGHT: i32 = 18;

thread_local! {
    static STRIP_REGISTERED: Cell<bool> = const { Cell::new(false) };
}

/// The tab's controls and what they show.
pub(super) struct Timeline {
    pub previous: HWND,
    pub picker: HWND,
    pub next: HWND,
    pub detail_combo: HWND,
    pub summary: HWND,
    pub strip: HWND,
    pub list: HWND,
    pub tip: Option<TrackingTip>,
    pub day: Date,
    pub detail: Detail,
    /// One per row of the list.
    pub blocks: Vec<Block>,
    /// The row's activities.
    pub names: Vec<String>,
    /// The time the strip spans.
    pub shown: Span,
    pub selected: Option<usize>,
    pub hovered: Option<usize>,
}

impl Timeline {
    pub(super) fn controls(&self) -> [HWND; 7] {
        [
            self.previous,
            self.picker,
            self.next,
            self.detail_combo,
            self.summary,
            self.strip,
            self.list,
        ]
    }
}

pub(super) fn register_class() -> bool {
    if STRIP_REGISTERED.get() {
        return true;
    }
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(strip_proc),
        hInstance: instance(),
        // SAFETY: loads a system cursor.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        lpszClassName: STRIP_CLASS,
        ..Default::default()
    };
    // SAFETY: the class is a valid WNDCLASSEXW whose procedure is a function of this
    // executable.
    let registered = unsafe { RegisterClassExW(&class) } != 0;
    STRIP_REGISTERED.set(registered);
    registered
}

/// What a block is called in the list. Time without a name to show is in hidden nodes,
/// or was too short to keep under its own.
fn activity(tree: &Tree, block: &Block, detail: Detail) -> String {
    match (block.node, detail) {
        (_, Detail::Tags) => String::new(),
        (None, _) => "(other)".to_owned(),
        (Some(id), _) => tree.path(id).join(" - "),
    }
}

/// What a day adds up to, for beside the date.
fn summary(blocks: &[Block], tracked: u64) -> String {
    if tracked == 0 && blocks.is_empty() {
        return "Nothing to show on this day".to_owned();
    }
    let tracked = stats::format_duration(tracked, 2);
    let start = blocks.iter().map(|b| b.span.start).min();
    let end = blocks.iter().map(|b| b.span.end()).max();
    match start.zip(end) {
        Some((start, end)) => format!(
            "{tracked} tracked, from {} to {}",
            core_timeline::clock(start),
            core_timeline::clock(end)
        ),
        None => format!("{tracked} tracked, but when wasn't recorded"),
    }
}

impl Stats {
    /// Moves the timeline to the last day of the date range, but not past the one that
    /// is being tracked.
    pub(super) fn timeline_follows_range(&mut self) {
        let day_start_hour = app::with(|app| app.settings().day_start_hour).unwrap_or(0);
        self.timeline.day =
            core_timeline::opening_day(self.filter.last, local_now(), day_start_hour);
        date_set(self.timeline.picker, self.timeline.day);
    }

    pub(super) fn show_timeline_day(&mut self, day: Date) {
        self.timeline.day = day;
        self.render_timeline();
    }

    /// Goes some days forward or back.
    pub(super) fn step_timeline(&mut self, days: i32) {
        if let Some(day) = self.timeline.day.add_days(days) {
            date_set(self.timeline.picker, day);
            self.show_timeline_day(day);
        }
    }

    pub(super) fn choose_timeline_detail(&mut self) {
        let chosen = combo_selected(self.timeline.detail_combo);
        if let Some(&(detail, _)) = chosen.and_then(|i| Detail::OPTIONS.get(i))
            && detail != self.timeline.detail
        {
            self.timeline.detail = detail;
            self.render_timeline();
        }
    }

    /// Reads the day's intervals and fills the strip and the list.
    pub(super) fn render_timeline(&mut self) {
        self.hide_timeline_tip();
        let (day, detail) = (self.timeline.day, self.timeline.detail);
        let mut filter = Filter {
            first: day,
            last: day,
            ..self.filter.clone()
        };
        let read = app::with(|app| {
            let tree = &app.db().tree;
            let days = core_timeline::days_to_read(day);
            let intervals = app.store().intervals(tree, &days)?;
            if let Some(time) = &filter.hours {
                filter.hours = Some(TimeInHours::new(time.hours(), tree, &intervals).into());
            }
            let within = core_timeline::day_span(day, app.settings().day_start_hour);
            let blocks = core_timeline::blocks(tree, &filter, &intervals, within, detail);
            let names = blocks.iter().map(|b| activity(tree, b, detail)).collect();
            let tracked = stats::accumulate(tree, &filter).seconds(tree.root());
            let shown = core_timeline::hours_around(&blocks, within);
            Ok::<_, pt_store::Error>((blocks, names, tracked, shown))
        });
        let Some(read) = read else {
            return;
        };
        let text = match read {
            Ok((blocks, names, tracked, shown)) => {
                let text = summary(&blocks, tracked);
                self.timeline.blocks = blocks;
                self.timeline.names = names;
                self.timeline.shown = shown;
                text
            }
            Err(e) => {
                self.timeline.blocks.clear();
                self.timeline.names.clear();
                format!("Couldn't read this day: {e}")
            }
        };
        self.timeline.selected = None;
        // SAFETY: the string outlives the call.
        let _ = unsafe { SetWindowTextW(self.timeline.summary, &HSTRING::from(text)) };
        self.fill_timeline_list();
        invalidate(self.timeline.strip);
    }

    fn fill_timeline_list(&self) {
        let list = self.timeline.list;
        // SAFETY: a plain message to our own control.
        let redraw =
            |on: usize| unsafe { SendMessageW(list, WM_SETREDRAW, Some(WPARAM(on)), None) };
        redraw(0);
        list_clear(list);
        let rows = self.timeline.blocks.iter().zip(&self.timeline.names);
        for (i, (block, name)) in rows.enumerate() {
            let start = core_timeline::clock(block.span.start);
            list_insert(list, i, &start, block.tag as i32);
            let end = core_timeline::clock(block.span.end());
            let time = stats::format_duration(u64::from(block.seconds), 2);
            let tag = self.tag_name(block.tag);
            for (column, text) in [&end, &time, tag, name].into_iter().enumerate() {
                list_set_text(list, i, column as i32 + 1, text, None);
            }
        }
        redraw(1);
        invalidate(list);
    }

    fn tag_name(&self, slot: usize) -> &str {
        self.tag_catalog.get(slot).map_or("", |tag| &tag.name)
    }

    /// Outlines the row the list has the focus on.
    pub(super) fn select_timeline_row(&mut self, row: Option<usize>) {
        if self.timeline.selected != row {
            self.timeline.selected = row;
            invalidate(self.timeline.strip);
        }
    }

    pub(super) fn layout_timeline(&self, page: RECT) {
        let t = &self.timeline;
        let margin = self.px(super::dialog::MARGIN);
        let right = page.right - margin;
        let (mut x, mut top, mut row_height) = (margin, page.top, 0);
        for control in [t.previous, t.picker, t.next, t.detail_combo] {
            let r = window_rect(control);
            let (width, height) = (r.right - r.left, r.bottom - r.top);
            // A combo box is given the height of its list too.
            let list = if control == t.detail_combo {
                Detail::OPTIONS.len() as i32 * combo_item_height(control)
            } else {
                0
            };
            // What doesn't fit in a narrow window goes on another row.
            if x > margin && x + width > right {
                (x, top, row_height) = (margin, top + row_height + margin, 0);
            }
            move_window(control, x, top, width, height + list);
            x += width + margin;
            row_height = row_height.max(height);
        }
        let r = window_rect(t.summary);
        let height = r.bottom - r.top;
        if right - x < self.px(SUMMARY_WIDTH) {
            (x, top, row_height) = (margin, top + row_height + margin, height);
        }
        let middle = top + (row_height - height) / 2;
        move_window(t.summary, x, middle, right - x, height);

        let strip_top = top + row_height + margin;
        let width = right - margin;
        let strip_height = self.px(STRIP_HEIGHT);
        move_window(t.strip, margin, strip_top, width, strip_height);
        let list_top = strip_top + strip_height + margin;
        move_window(t.list, margin, list_top, width, page.bottom - list_top);
        let (&(_, last), rest) = COLUMNS.split_last().expect("there are columns");
        let others: i32 = rest.iter().map(|&(_, width)| self.px(width)).sum();
        // A day with more rows than fit brings the vertical scroll bar, so its room is
        // left free: without it there would be a horizontal one too.
        let borders = self.px(4);
        let remaining = width - borders - self.scroll_bar_width() - others;
        list_set_column_width(t.list, rest.len(), remaining.max(self.px(last)));
    }

    pub(super) fn hide_timeline_tip(&mut self) {
        if self.timeline.hovered.take().is_some()
            && let Some(tip) = &self.timeline.tip
        {
            tip.show(None);
        }
    }

    /// The strip's inside, below the labels of the hours.
    fn strip_blocks_area(&self) -> RECT {
        let r = client_rect(self.timeline.strip);
        RECT {
            left: r.left + 1,
            top: r.top + 1 + self.px(HOUR_LABEL_HEIGHT),
            right: r.right - 1,
            bottom: r.bottom - 1,
        }
    }

    fn strip_hit(&self, x: i32, y: i32) -> Option<usize> {
        let area = self.strip_blocks_area();
        let t = &self.timeline;
        let inside = (area.left..area.right).contains(&x) && (area.top..area.bottom).contains(&y);
        inside
            .then(|| {
                let width = area.right - area.left;
                core_timeline::hit(&t.blocks, t.shown, width, x - area.left)
            })
            .flatten()
    }

    fn hover_strip(&mut self, x: i32, y: i32) {
        let hit = self.strip_hit(x, y);
        if hit == self.timeline.hovered {
            return;
        }
        self.hide_timeline_tip();
        if let (Some(i), Some(tip)) = (hit, &self.timeline.tip) {
            let block = &self.timeline.blocks[i];
            let mut text = format!(
                "{} to {}",
                core_timeline::clock(block.span.start),
                core_timeline::clock(block.span.end())
            );
            let name = &self.timeline.names[i];
            if !name.is_empty() {
                text.push_str("\r\n");
                text.push_str(name);
            }
            text.push_str("\r\n");
            text.push_str(self.tag_name(block.tag));
            text.push_str("  ");
            text.push_str(&stats::format_duration(u64::from(block.seconds), 2));
            tip.show(Some(&text));
            self.timeline.hovered = Some(i);
        }
    }

    fn paint_strip(&self, hdc: HDC) {
        let t = &self.timeline;
        let theme = theme::of(self.dialog);
        let brushes = self.graph_brushes(theme);
        let all = client_rect(t.strip);
        let area = self.strip_blocks_area();
        let width = area.right - area.left;
        let inside = RECT {
            top: all.top + 1,
            ..area
        };
        // SAFETY: the paint DC of our own window, for the length of WM_PAINT, and brushes
        // of this window's or stock ones. The font belongs to the dialog.
        unsafe {
            FillRect(hdc, &all, brushes.frame);
            FillRect(hdc, &inside, brushes.background);
            let font = SendMessageW(self.dialog, WM_GETFONT, None, None);
            let old_font = SelectObject(hdc, HGDIOBJ(font.0 as *mut _));
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, theme::text_color(theme));
            let label_width = self.px(HOUR_LABEL_WIDTH);
            for (x, hour) in core_timeline::hour_marks(t.shown, width, label_width) {
                let line = RECT {
                    left: area.left + x,
                    right: area.left + x + 1,
                    ..inside
                };
                FillRect(hdc, &line, brushes.line);
                let mut label = RECT {
                    left: line.right + self.px(2),
                    top: inside.top,
                    right: line.left + label_width,
                    bottom: area.top,
                };
                // One that would be cut off at the right says nothing.
                if label.right <= area.right {
                    let mut text: Vec<u16> = format!("{hour}:00").encode_utf16().collect();
                    let format = DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
                    DrawTextW(hdc, &mut text, &mut label, format);
                }
            }
            SelectObject(hdc, old_font);

            let block_rect = |i: usize| {
                let (left, right) = core_timeline::pixels(t.blocks[i].span, t.shown, width);
                RECT {
                    left: area.left + left,
                    right: (area.left + right).min(area.right),
                    ..area
                }
            };
            let brush = HBRUSH(GetStockObject(DC_BRUSH).0);
            let old_color = GetDCBrushColor(hdc);
            for (i, block) in t.blocks.iter().enumerate() {
                if theme == Theme::HighContrast {
                    FillRect(hdc, &block_rect(i), GetSysColorBrush(COLOR_WINDOWTEXT));
                } else if let Some(tag) = self.tag_catalog.get(block.tag) {
                    SetDCBrushColor(hdc, COLORREF(tag.color.to_colorref()));
                    FillRect(hdc, &block_rect(i), brush);
                }
            }
            SetDCBrushColor(hdc, old_color);
            // On top of everything, and wide enough to see around the shortest block.
            if let Some(i) = t.selected.filter(|&i| i < t.blocks.len()) {
                let mut r = block_rect(i);
                r.left = (r.left - 1).max(area.left);
                r.right = (r.right + 1).min(area.right);
                FrameRect(hdc, &r, brushes.outline);
            }
        }
    }
}

extern "system" fn strip_proc(
    strip: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let point = || (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
    match message {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: paints our own window between BeginPaint and EndPaint.
            unsafe {
                let hdc = BeginPaint(strip, &mut ps);
                let painted = with_ref(|s| s.paint_strip(hdc)).is_some();
                let _ = EndPaint(strip, &ps);
                if !painted {
                    // Painting came in while the state was busy: try again once it isn't.
                    let _ = InvalidateRect(Some(strip), None, false);
                }
            }
            LRESULT(0)
        }
        WM_SIZE => {
            invalidate(strip);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut tracking = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: strip,
                dwHoverTime: 0,
            };
            // SAFETY: tracking is a valid structure for our own window.
            let _ = unsafe { TrackMouseEvent(&mut tracking) };
            let (x, y) = point();
            with(|s| s.hover_strip(x, y));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with(Stats::hide_timeline_tip);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = point();
            with(|s| {
                if let Some(row) = s.strip_hit(x, y) {
                    s.select_timeline_row(Some(row));
                    list_select(s.timeline.list, row);
                }
            });
            LRESULT(0)
        }
        // SAFETY: passes the message on unchanged.
        _ => unsafe { DefWindowProcW(strip, message, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_says_what_is_known_about_the_day() {
        assert_eq!(summary(&[], 0), "Nothing to show on this day");
        assert_eq!(
            summary(&[], 3661),
            "1:01:01 tracked, but when wasn't recorded"
        );
        let block = |start, seconds| Block {
            span: Span { start, seconds },
            seconds,
            tag: 0,
            node: None,
        };
        // The one that starts first can end last.
        assert_eq!(
            summary(&[block(3600, 7200), block(3700, 5)], 7205),
            "2:00:05 tracked, from 1:00:00 to 3:00:00"
        );
    }
}
