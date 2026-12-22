//! The two trees: rows, coloured bars, and selection in the Statistics tab.

use pt_core::stats::graph;
use pt_core::stats::{self, Accumulation, Filter, OpenRow, View};
use pt_core::{NodeId, Settings, Tree};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DC_BRUSH, FillRect, GetDCBrushColor, GetStockObject, HBRUSH, PatBlt, ROP_CODE, SelectObject,
    SetDCBrushColor,
};
use windows::Win32::UI::Controls::{
    CDDS_ITEMPOSTPAINT, CDDS_ITEMPREPAINT, CDDS_PREPAINT, CDRF_DODEFAULT, CDRF_NOTIFYITEMDRAW,
    CDRF_NOTIFYPOSTPAINT, HTREEITEM, NMTVCUSTOMDRAW, TVIS_EXPANDED, TVIS_SELECTED,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_CONTROL, VK_DOWN, VK_END, VK_HOME, VK_NEXT, VK_PRIOR, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::Shell::DefSubclassProc;
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageW, WM_KEYDOWN, WM_LBUTTONDOWN, WM_SETREDRAW,
};

use crate::app;
use crate::controls::{
    client_rect, tree_caret, tree_child, tree_clear, tree_hit, tree_insert, tree_item,
    tree_item_rect, tree_next_visible, tree_root, tree_select, tree_set_selected, tree_walk_next,
};
use crate::theme::{self, Theme};

use super::{
    EXPANDED, ItemRow, MAIN, PERIOD, Page, SETTING_SELECTION, Stats, TreeItems, VIEW,
    WM_REPAINT_TREES, invalidate, key_down, retry_if_busy, with, with_ref,
};

pub(super) fn custom_draw(dialog: HWND, which: usize, draw: &NMTVCUSTOMDRAW) -> isize {
    match draw.nmcd.dwDrawStage {
        CDDS_PREPAINT => (CDRF_NOTIFYPOSTPAINT | CDRF_NOTIFYITEMDRAW) as isize,
        CDDS_ITEMPREPAINT => CDRF_NOTIFYPOSTPAINT as isize,
        CDDS_ITEMPOSTPAINT => {
            retry_if_busy(
                dialog,
                WM_REPAINT_TREES,
                WPARAM(0),
                with_ref(|s| s.draw_bar(which, draw)),
            );
            CDRF_DODEFAULT as isize
        }
        _ => 0,
    }
}

/// The tree's own multiple selection: ctrl and shift get dealt with before the control
/// sees them.
pub(super) extern "system" fn tree_proc(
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
    fn tree_window(&self, which: usize) -> HWND {
        if which == MAIN {
            self.tree
        } else {
            self.period_tree
        }
    }

    /// The node an item of one of the trees stands for, from the item's parameter.
    pub(super) fn item_node(&self, which: usize, param: isize) -> Option<NodeId> {
        let index = usize::try_from(param).ok()?.checked_sub(1)?;
        Some(self.trees[which].rows.get(index)?.row.node)
    }

    /// Accumulates the date range and puts it in the tree and the graph (C++
    /// `rendertree`).
    pub(super) fn render(&mut self) {
        let mut filter = self.filter.clone();
        let requested = self.graph_node;
        // The graph can show more days than the tree.
        let graph = self.graph_range();
        let dates = (filter.first.min(graph.0), filter.last.max(graph.1));
        let Some((acc, rows, scale, graph_node, bars)) = app::with(|app| {
            if let Err(e) = super::update_hours(app, &mut filter, dates) {
                filter.hours = None;
                app.warn(format!(
                    "The time-of-day filter is off: reading when time was spent failed: {e}"
                ));
            }
            let tree = &app.db().tree;
            filter.program = filter.program.filter(|&id| {
                tree.get(id)
                    .is_some_and(|node| node.parent() == Some(tree.root()))
            });
            let acc = stats::accumulate(tree, &filter);
            let (rows, scale) = rows_of(tree, &acc, app.settings(), None);
            let graph_node = requested.filter(|&id| tree.get(id).is_some());
            let graph_filter = self.graph_filter(&filter, graph_node);
            let bars = if graph_filter == filter {
                graph::bars(acc.days(), self.period)
            } else {
                let scoped = stats::accumulate(tree, &graph_filter);
                graph::bars(scoped.days(), self.period)
            };
            (acc, rows, scale, graph_node, bars)
        }) else {
            return;
        };
        VIEW.set(Some(filter.clone()));
        let turned_off = self.filter.hours.is_some() && filter.hours.is_none();
        self.filter.hours = filter.hours;
        if self.filter.program != filter.program || turned_off {
            self.filter.program = filter.program;
            self.update_filter_controls();
        }
        self.graph_node = graph_node;
        self.bars = bars;
        self.update_graph_slots();
        self.update_graph_controls();
        self.fill(MAIN, acc, rows, scale);
        // The items are all new ones, so the selection has to be put back onto them.
        self.refresh_selection();
        // The bars were just rebuilt, which is where a selection that fell out of the
        // range or lost all its time gets dropped.
        self.find_selected_bar();
        self.show_selected_period();
        match self.page {
            Page::Statistics => {}
            Page::TimeView => self.render_period_tree(),
            Page::Timeline => self.render_timeline(),
        }
        self.update_scroll();
        invalidate(self.graph);
    }

    /// Replaces what one of the trees shows.
    fn fill(&mut self, which: usize, acc: Accumulation, rows: Vec<OpenRow>, scale: u64) {
        let tree = self.tree_window(which);
        // Emptying the tree reports a selection change that isn't one the user made.
        SETTING_SELECTION.set(true);
        // SAFETY: plain messages to our own control.
        unsafe { SendMessageW(tree, WM_SETREDRAW, Some(WPARAM(0)), None) };
        tree_clear(tree);
        self.trees[which] = TreeItems {
            acc: Some(acc),
            scale,
            rows: Vec::with_capacity(rows.len()),
        };
        self.insert(which, None, rows);
        // SAFETY: plain messages to our own control.
        unsafe { SendMessageW(tree, WM_SETREDRAW, Some(WPARAM(1)), None) };
        invalidate(tree);
        SETTING_SELECTION.set(false);
    }

    /// Adds rows to one of the trees, under an item or at the top. Returns their items.
    fn insert(
        &mut self,
        which: usize,
        under: Option<HTREEITEM>,
        rows: Vec<OpenRow>,
    ) -> Vec<HTREEITEM> {
        let tree = self.tree_window(which);
        let mut items: Vec<HTREEITEM> = Vec::with_capacity(rows.len());
        for OpenRow { parent, mut row } in rows {
            let known = &mut self.trees[which].rows;
            items.push(tree_insert(
                tree,
                parent.map_or(under, |p| Some(items[p])),
                &std::mem::take(&mut row.label),
                known.len() as isize + 1,
                row.expanded,
                row.has_children,
            ));
            let filled = row.expanded;
            known.push(ItemRow { row, filled });
        }
        items
    }

    /// Adds the rows under an item that is about to open, if they aren't there yet.
    /// Returns `None` if the app is busy, and the item can't open now.
    pub(super) fn open_item(&mut self, which: usize, item: HTREEITEM, param: isize) -> Option<()> {
        let index = usize::try_from(param).ok()?.checked_sub(1)?;
        let TreeItems { acc, rows, .. } = &self.trees[which];
        let (acc, ItemRow { row, filled }) = (acc.as_ref()?, rows.get(index)?);
        if *filled {
            return Some(());
        }
        let rows = app::with(|app| {
            let tree = &app.db().tree;
            // An edit may have removed the node, with the news of it still on its way.
            if tree.get(row.node).is_none() {
                return Vec::new();
            }
            with_view(app.settings(), |view| {
                let children = stats::child_rows(tree, acc, view, row);
                stats::open_rows(tree, acc, view, children)
            })
        })?;
        self.trees[which].rows[index].filled = true;
        let first = self.trees[which].rows.len();
        let items = self.insert(which, Some(item), rows);
        if which == MAIN {
            // Only the new items: the number pad's * opens every row there is, and going
            // through the whole tree for each is far too much work in a big one.
            for (&item, known) in items.iter().zip(&self.trees[MAIN].rows[first..]) {
                if self.selected.contains(&known.row.node) {
                    tree_set_selected(self.tree, item, true);
                }
            }
        }
        Some(())
    }

    /// The period tree: the selected bar's days, or nothing.
    pub(super) fn render_period_tree(&mut self) {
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
            subtree: self.graph_node,
            ..self.filter.clone()
        };
        let Some((acc, rows, scale)) = app::with(|app| {
            let tree = &app.db().tree;
            let acc = stats::accumulate(tree, &filter);
            let (rows, scale) = rows_of(tree, &acc, app.settings(), self.graph_node);
            (acc, rows, scale)
        }) else {
            return;
        };
        self.fill(PERIOD, acc, rows, scale);
    }

    pub(super) fn info_tip(&self, param: isize) -> Option<String> {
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

    /// Draws a row's bar, a piece per tag, as wide as its share of the
    /// biggest row. Expanded rows get none: their children have them.
    fn draw_bar(&self, which: usize, draw: &NMTVCUSTOMDRAW) {
        let theme = theme::of(self.dialog);
        if theme == Theme::HighContrast {
            return;
        }
        let dark = theme == Theme::Dark;
        let tree = draw.nmcd.hdr.hwndFrom;
        let hdc = draw.nmcd.hdc;
        let item = HTREEITEM(draw.nmcd.dwItemSpec as isize);
        let width = client_rect(tree).right;
        let (Some(mut rc), Some((param, state))) =
            (tree_item_rect(tree, item, !dark), tree_item(tree, item))
        else {
            return;
        };
        let Some(node) = self.item_node(which, param) else {
            return;
        };
        if state.0 & TVIS_EXPANDED.0 != 0 && tree_child(tree, item).is_some() {
            if dark {
                return;
            }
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
        let mut edge = width;
        if dark {
            // Use a band below the native text so every row shares the same scale.
            let inset = self.px(4);
            rc.left = inset;
            edge -= inset;
            rc.bottom -= self.px(1);
            rc.top = rc.bottom - self.px(3);
            if rc.left >= edge {
                return;
            }
        }
        let total = seconds as f64 / items.scale.max(1) as f64 * f64::from(edge - rc.left);
        // The colours multiply with what is drawn already, so the label stays readable.
        const AND_PATTERN: ROP_CODE = ROP_CODE(0x00A0_00C9);
        // SAFETY: the item's device context, for the length of this notification; the
        // brush selected into it is put back.
        unsafe {
            let brush = GetStockObject(DC_BRUSH);
            let old = SelectObject(hdc, brush);
            let old_color = GetDCBrushColor(hdc);
            for (tag, tag_seconds) in acc.tags(node) {
                let Some(tag) = self.tag_catalog.get(tag) else {
                    continue;
                };
                SetDCBrushColor(hdc, COLORREF(tag.color.to_colorref()));
                let width = (total / seconds as f64 * tag_seconds as f64) as i32;
                if dark {
                    rc.right = rc.left + width;
                    FillRect(hdc, &rc, HBRUSH(brush.0));
                } else {
                    let _ = PatBlt(hdc, rc.left, rc.top, width, rc.bottom - rc.top, AND_PATTERN);
                }
                rc.left += width;
            }
            SetDCBrushColor(hdc, old_color);
            SelectObject(hdc, old);
        }
    }

    // The selection.

    /// Every item there is so far, the ones inside collapsed parents included, with its
    /// node.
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

    /// The selected nodes, in the order the tree lists them, the ones inside collapsed
    /// parents included. `None` if the app is busy.
    pub(super) fn selected_nodes(&self) -> Option<Vec<NodeId>> {
        let Some(acc) = self.trees[MAIN]
            .acc
            .as_ref()
            .filter(|_| !self.selected.is_empty())
        else {
            return Some(Vec::new());
        };
        let mut nodes = app::with(|app| {
            with_view(app.settings(), |view| {
                stats::all_rows(&app.db().tree, acc, view)
            })
        })?;
        nodes.retain(|node| self.selected.contains(node));
        Some(nodes)
    }

    /// Puts the highlight on exactly the items whose node is selected.
    pub(super) fn refresh_selection(&self) {
        for (item, node, shown) in self.items(MAIN) {
            let selected = node.is_some_and(|n| self.selected.contains(&n));
            // Items that are right already are left alone rather than marked for a
            // redraw they don't need.
            if selected != shown {
                tree_set_selected(self.tree, item, selected);
            }
        }
    }

    pub(super) fn select_only(&mut self, node: Option<NodeId>) {
        self.selected.clear();
        self.selected.extend(node);
        self.anchor = node;
    }

    /// Ctrl-A takes everything the tree shows, so nodes folded away inside a collapsed
    /// parent stay out of it.
    pub(super) fn select_all(&mut self) {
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
}

fn with_view<R>(settings: &Settings, f: impl FnOnce(&View) -> R) -> R {
    EXPANDED.with_borrow(|expanded| {
        f(&View {
            min_filter_minutes: settings.min_filter_minutes,
            fold_level: settings.fold_level,
            expanded,
        })
    })
}

/// The rows a tree starts with, and its bar scale.
fn rows_of(
    tree: &Tree,
    acc: &Accumulation,
    settings: &Settings,
    subtree: Option<NodeId>,
) -> (Vec<OpenRow>, u64) {
    with_view(settings, |view| {
        let Some(top) = stats::top_row_from(tree, acc, view, subtree.unwrap_or(tree.root())) else {
            return (Vec::new(), 1);
        };
        let scale = stats::bar_scale(tree, acc, &top);
        (stats::open_rows(tree, acc, view, vec![top]), scale)
    })
}
