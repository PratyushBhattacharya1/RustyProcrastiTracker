//! Typed wrappers for the common controls' messages, so that the windows using them
//! don't each have to fill in structures and cast pointers. Every message here goes to a
//! control of this process, and every pointer passed points to a local that outlives the
//! call, which is all `SendMessageW` asks for.

use pt_core::Date;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, SYSTEMTIME, WPARAM};
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::UI::Controls::{
    DTM_GETSYSTEMTIME, DTM_SETSYSTEMTIME, GDT_VALID, HIMAGELIST, HTREEITEM, LIST_VIEW_ITEM_FLAGS,
    LIST_VIEW_ITEM_STATE_FLAGS, LVCF_SUBITEM, LVCF_TEXT, LVCF_WIDTH, LVCOLUMNW, LVHITTESTINFO,
    LVIF_IMAGE, LVIF_TEXT, LVIS_FOCUSED, LVIS_SELECTED, LVITEMW, LVM_DELETEALLITEMS,
    LVM_EDITLABELW, LVM_ENSUREVISIBLE, LVM_GETITEMRECT, LVM_GETNEXTITEM, LVM_HITTEST,
    LVM_INSERTCOLUMNW, LVM_INSERTITEMW, LVM_SETCOLUMNWIDTH, LVM_SETEXTENDEDLISTVIEWSTYLE,
    LVM_SETIMAGELIST, LVM_SETITEMSTATE, LVM_SETITEMW, LVNI_FOCUSED, LVSIL_SMALL, TBM_SETPOS,
    TBM_SETRANGE, TCIF_TEXT, TCITEMW, TCM_ADJUSTRECT, TCM_GETCURSEL, TCM_INSERTITEMW,
    TCM_SETCURSEL, TOOLTIPS_CLASSW, TREE_VIEW_ITEM_STATE_FLAGS, TTF_ABSOLUTE, TTF_IDISHWND,
    TTF_TRACK, TTM_ADDTOOLW, TTM_SETMAXTIPWIDTH, TTM_TRACKACTIVATE, TTM_TRACKPOSITION,
    TTM_UPDATETIPTEXTW, TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW, TVGN_CARET, TVGN_CHILD,
    TVGN_NEXT, TVGN_NEXTVISIBLE, TVGN_PARENT, TVGN_ROOT, TVHITTESTINFO, TVHT_ONITEM, TVI_LAST,
    TVI_ROOT, TVIF_CHILDREN, TVIF_HANDLE, TVIF_PARAM, TVIF_STATE, TVIF_TEXT, TVINSERTSTRUCTW,
    TVINSERTSTRUCTW_0, TVIS_EXPANDED, TVIS_SELECTED, TVITEMEXW_CHILDREN, TVITEMW, TVM_DELETEITEM,
    TVM_GETITEMRECT, TVM_GETITEMW, TVM_GETNEXTITEM, TVM_HITTEST, TVM_INSERTITEMW, TVM_SELECTITEM,
    TVM_SETITEMW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CB_ADDSTRING, CB_GETCURSEL, CB_GETITEMHEIGHT, CB_SETCURSEL, CW_USEDEFAULT, CreateWindowExW,
    GetClientRect, GetCursorPos, GetWindowRect, MoveWindow, SendMessageW, WINDOW_STYLE, WM_GETFONT,
    WM_SETFONT, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, PWSTR};

use crate::util::instance;

/// `TBM_GETPOS`, which is `WM_USER`.
const TBM_GETPOS: u32 = 0x0400;

fn send(window: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: every caller in this module passes either plain values or a pointer to a
    // local that outlives this synchronous call, as the message expects.
    unsafe { SendMessageW(window, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0 }
}

/// A null-terminated UTF-16 copy of `text`.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn ptr<T>(value: &T) -> isize {
    value as *const T as isize
}

fn mut_ptr<T>(value: &mut T) -> isize {
    value as *mut T as isize
}

pub fn window_rect(window: HWND) -> RECT {
    let mut r = RECT::default();
    // SAFETY: r is a valid RECT to fill.
    let _ = unsafe { GetWindowRect(window, &mut r) };
    r
}

pub fn client_rect(window: HWND) -> RECT {
    let mut r = RECT::default();
    // SAFETY: r is a valid RECT to fill.
    let _ = unsafe { GetClientRect(window, &mut r) };
    r
}

pub fn move_window(window: HWND, x: i32, y: i32, width: i32, height: i32) {
    // SAFETY: no pointers involved.
    let _ = unsafe { MoveWindow(window, x, y, width.max(0), height.max(0), true) };
}

/// Gives `window` the font `from` uses: controls created in code don't get the dialog's.
pub fn copy_font(from: HWND, window: HWND) {
    let font = send(from, WM_GETFONT, 0, 0);
    send(window, WM_SETFONT, font as usize, 1);
}

// Tree views.

/// Adds an item as the last child of `parent` (the top level for `None`).
/// Adds an item. With `children`, it has a button to open it even before it has any.
pub fn tree_insert(
    tree: HWND,
    parent: Option<HTREEITEM>,
    text: &str,
    param: isize,
    expanded: bool,
    children: bool,
) -> HTREEITEM {
    let mut text = wide(text);
    let state = if expanded {
        TVIS_EXPANDED
    } else {
        TREE_VIEW_ITEM_STATE_FLAGS(0)
    };
    let insert = TVINSERTSTRUCTW {
        hParent: parent.unwrap_or(TVI_ROOT),
        hInsertAfter: TVI_LAST,
        Anonymous: TVINSERTSTRUCTW_0 {
            item: TVITEMW {
                mask: TVIF_TEXT | TVIF_STATE | TVIF_PARAM | TVIF_CHILDREN,
                state,
                stateMask: TVIS_EXPANDED,
                pszText: PWSTR(text.as_mut_ptr()),
                lParam: LPARAM(param),
                cChildren: TVITEMEXW_CHILDREN(i32::from(children)),
                ..Default::default()
            },
        },
    };
    HTREEITEM(send(tree, TVM_INSERTITEMW, 0, ptr(&insert)))
}

pub fn tree_clear(tree: HWND) {
    send(tree, TVM_DELETEITEM, 0, TVI_ROOT.0);
}

fn tree_next(tree: HWND, item: Option<HTREEITEM>, flag: u32) -> Option<HTREEITEM> {
    let found = send(
        tree,
        TVM_GETNEXTITEM,
        flag as usize,
        item.map_or(0, |i| i.0),
    );
    (found != 0).then_some(HTREEITEM(found))
}

pub fn tree_root(tree: HWND) -> Option<HTREEITEM> {
    tree_next(tree, None, TVGN_ROOT)
}

pub fn tree_child(tree: HWND, item: HTREEITEM) -> Option<HTREEITEM> {
    tree_next(tree, Some(item), TVGN_CHILD)
}

pub fn tree_caret(tree: HWND) -> Option<HTREEITEM> {
    tree_next(tree, None, TVGN_CARET)
}

pub fn tree_next_visible(tree: HWND, item: HTREEITEM) -> Option<HTREEITEM> {
    tree_next(tree, Some(item), TVGN_NEXTVISIBLE)
}

/// The item after `item` in a walk of every item, the ones a collapsed parent keeps
/// off screen included.
pub fn tree_walk_next(tree: HWND, item: HTREEITEM) -> Option<HTREEITEM> {
    if let Some(child) = tree_child(tree, item) {
        return Some(child);
    }
    let mut at = Some(item);
    while let Some(h) = at {
        if let Some(next) = tree_next(tree, Some(h), TVGN_NEXT) {
            return Some(next);
        }
        at = tree_next(tree, Some(h), TVGN_PARENT);
    }
    None
}

/// The item's parameter and state.
pub fn tree_item(tree: HWND, item: HTREEITEM) -> Option<(isize, TREE_VIEW_ITEM_STATE_FLAGS)> {
    let mut tvi = TVITEMW {
        mask: TVIF_HANDLE | TVIF_PARAM | TVIF_STATE,
        hItem: item,
        stateMask: TREE_VIEW_ITEM_STATE_FLAGS(u32::MAX),
        ..Default::default()
    };
    (send(tree, TVM_GETITEMW, 0, mut_ptr(&mut tvi)) != 0).then_some((tvi.lParam.0, tvi.state))
}

pub fn tree_set_selected(tree: HWND, item: HTREEITEM, selected: bool) {
    let tvi = TVITEMW {
        mask: TVIF_HANDLE | TVIF_STATE,
        hItem: item,
        stateMask: TVIS_SELECTED,
        state: if selected {
            TVIS_SELECTED
        } else {
            TREE_VIEW_ITEM_STATE_FLAGS(0)
        },
        ..Default::default()
    };
    send(tree, TVM_SETITEMW, 0, ptr(&tvi));
}

/// Moves the caret to the item.
pub fn tree_select(tree: HWND, item: HTREEITEM) {
    send(tree, TVM_SELECTITEM, TVGN_CARET as usize, item.0);
}

/// The item at a point in the tree's client area, if the point is on its label or icon.
pub fn tree_hit(tree: HWND, x: i32, y: i32) -> Option<HTREEITEM> {
    let mut hit = TVHITTESTINFO {
        pt: POINT { x, y },
        ..Default::default()
    };
    let item = send(tree, TVM_HITTEST, 0, mut_ptr(&mut hit));
    (item != 0 && (hit.flags.0 & TVHT_ONITEM.0) != 0).then_some(HTREEITEM(item))
}

/// The rectangle of the whole item, or just its label when `text_only` is set.
pub fn tree_item_rect(tree: HWND, item: HTREEITEM, text_only: bool) -> Option<RECT> {
    // The message takes the item in the rectangle it fills in.
    let mut r = [0isize; size_of::<RECT>() / size_of::<isize>()];
    r[0] = item.0;
    if send(
        tree,
        TVM_GETITEMRECT,
        usize::from(text_only),
        r.as_mut_ptr() as isize,
    ) == 0
    {
        return None;
    }
    // SAFETY: the array is the size of a RECT and was filled in as one.
    Some(unsafe { std::ptr::read_unaligned(r.as_ptr().cast::<RECT>()) })
}

// List views.

fn list_item(list: HWND, message: u32, index: usize, sub: i32, text: &str, image: Option<i32>) {
    let mut text = wide(text);
    let mut mask = LVIF_TEXT;
    if image.is_some() {
        mask |= LVIF_IMAGE;
    }
    let item = LVITEMW {
        mask: LIST_VIEW_ITEM_FLAGS(mask.0),
        iItem: index as i32,
        iSubItem: sub,
        pszText: PWSTR(text.as_mut_ptr()),
        iImage: image.unwrap_or(0),
        ..Default::default()
    };
    send(list, message, 0, ptr(&item));
}

pub fn list_insert(list: HWND, index: usize, text: &str, image: i32) {
    list_item(list, LVM_INSERTITEMW, index, 0, text, Some(image));
}

/// Changes the item's text, and its image if one is given.
pub fn list_set_text(list: HWND, index: usize, column: i32, text: &str, image: Option<i32>) {
    list_item(list, LVM_SETITEMW, index, column, text, image);
}

pub fn list_clear(list: HWND) {
    send(list, LVM_DELETEALLITEMS, 0, 0);
}

pub fn list_focused(list: HWND) -> Option<usize> {
    usize::try_from(send(
        list,
        LVM_GETNEXTITEM,
        usize::MAX,
        LVNI_FOCUSED as isize,
    ))
    .ok()
}

pub fn list_hit(list: HWND, point: POINT) -> Option<usize> {
    let mut hit = LVHITTESTINFO {
        pt: point,
        ..Default::default()
    };
    usize::try_from(send(list, LVM_HITTEST, 0, mut_ptr(&mut hit))).ok()
}

pub fn list_rect(list: HWND, index: usize) -> Option<RECT> {
    // A zero in the left field asks for the item's whole bounding rectangle.
    let mut rect = RECT::default();
    (send(list, LVM_GETITEMRECT, index, mut_ptr(&mut rect)) != 0).then_some(rect)
}

pub fn list_select(list: HWND, index: usize) {
    let state = LIST_VIEW_ITEM_STATE_FLAGS(LVIS_FOCUSED.0 | LVIS_SELECTED.0);
    let set = LVITEMW {
        state,
        stateMask: state,
        ..Default::default()
    };
    send(list, LVM_SETITEMSTATE, index, ptr(&set));
    send(list, LVM_ENSUREVISIBLE, index, 0);
}

pub fn list_add_column(list: HWND, index: i32, text: &str, width: i32) {
    let mut text = wide(text);
    let column = LVCOLUMNW {
        mask: LVCF_TEXT | LVCF_WIDTH | LVCF_SUBITEM,
        cx: width,
        pszText: PWSTR(text.as_mut_ptr()),
        iSubItem: index,
        ..Default::default()
    };
    send(list, LVM_INSERTCOLUMNW, index as usize, ptr(&column));
}

pub fn list_set_column_width(list: HWND, index: usize, width: i32) {
    send(list, LVM_SETCOLUMNWIDTH, index, width as isize);
}

pub fn list_set_images(list: HWND, images: HIMAGELIST) {
    send(list, LVM_SETIMAGELIST, LVSIL_SMALL as usize, images.0);
}

/// Turns on extended styles, such as `LVS_EX_FULLROWSELECT`.
pub fn list_set_style(list: HWND, style: u32) {
    send(
        list,
        LVM_SETEXTENDEDLISTVIEWSTYLE,
        style as usize,
        style as isize,
    );
}

pub fn list_edit_label(list: HWND, index: usize) {
    send(list, LVM_EDITLABELW, index, 0);
}

// Combo boxes, track bars and tabs.

pub fn combo_add(combo: HWND, text: &str) {
    let text = wide(text);
    send(combo, CB_ADDSTRING, 0, text.as_ptr() as isize);
}

pub fn combo_select(combo: HWND, index: usize) {
    send(combo, CB_SETCURSEL, index, 0);
}

pub fn combo_selected(combo: HWND) -> Option<usize> {
    usize::try_from(send(combo, CB_GETCURSEL, 0, 0)).ok()
}

pub fn combo_item_height(combo: HWND) -> i32 {
    send(combo, CB_GETITEMHEIGHT, 0, 0) as i32
}

pub fn slider_set(slider: HWND, low: u32, high: u32, pos: u32) {
    send(
        slider,
        TBM_SETRANGE,
        0,
        ((high << 16) | (low & 0xFFFF)) as isize,
    );
    send(slider, TBM_SETPOS, 1, pos as isize);
}

pub fn slider_pos(slider: HWND) -> u32 {
    u32::try_from(send(slider, TBM_GETPOS, 0, 0)).unwrap_or(0)
}

pub fn tab_insert(tab: HWND, index: usize, text: &str) {
    let mut text = wide(text);
    let item = TCITEMW {
        mask: TCIF_TEXT,
        pszText: PWSTR(text.as_mut_ptr()),
        ..Default::default()
    };
    send(tab, TCM_INSERTITEMW, index, ptr(&item));
}

pub fn tab_select(tab: HWND, index: usize) {
    send(tab, TCM_SETCURSEL, index, 0);
}

pub fn tab_selected(tab: HWND) -> usize {
    usize::try_from(send(tab, TCM_GETCURSEL, 0, 0)).unwrap_or(0)
}

/// How far down the page under the tab strip starts.
pub fn tab_strip_height(tab: HWND) -> i32 {
    let r = window_rect(tab);
    let mut page = RECT {
        left: 0,
        top: 0,
        right: 100,
        bottom: 100,
    };
    send(tab, TCM_ADJUSTRECT, 0, mut_ptr(&mut page));
    (r.bottom - r.top).max(page.top)
}

// Date pickers.

pub fn date_get(picker: HWND) -> Option<Date> {
    let mut st = SYSTEMTIME::default();
    if send(picker, DTM_GETSYSTEMTIME, 0, mut_ptr(&mut st)) != GDT_VALID.0 as isize {
        return None;
    }
    Date::from_ymd(st.wYear.into(), st.wMonth.into(), st.wDay.into())
}

pub fn date_set(picker: HWND, date: Date) {
    let (y, m, d) = date.ymd();
    let (Ok(year), Ok(month), Ok(day)) = (u16::try_from(y), u16::try_from(m), u16::try_from(d))
    else {
        return;
    };
    let st = SYSTEMTIME {
        wYear: year,
        wMonth: month,
        wDay: day,
        ..Default::default()
    };
    send(picker, DTM_SETSYSTEMTIME, GDT_VALID.0 as usize, ptr(&st));
}

/// A tooltip shown by hand next to the mouse, for menu items: a menu's own tooltips
/// only work for items that don't fit.
pub struct TrackingTip {
    tip: HWND,
    owner: HWND,
}

impl TrackingTip {
    pub fn new(owner: HWND, max_width: i32) -> Option<TrackingTip> {
        // SAFETY: the class name is a static string; the window belongs to `owner` and
        // is destroyed with it.
        let tip = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST,
                TOOLTIPS_CLASSW,
                PCWSTR::null(),
                WS_POPUP | WINDOW_STYLE(TTS_NOPREFIX | TTS_ALWAYSTIP),
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                Some(owner),
                None,
                Some(instance()),
                None,
            )
        }
        .ok()?;
        let mut empty = [0u16];
        let info = TrackingTip::info(owner, PWSTR(empty.as_mut_ptr()));
        send(tip, TTM_ADDTOOLW, 0, ptr(&info));
        // Without a width the tips stay on one line, and these are sentences.
        send(tip, TTM_SETMAXTIPWIDTH, 0, max_width as isize);
        Some(TrackingTip { tip, owner })
    }

    fn info(owner: HWND, text: PWSTR) -> TTTOOLINFOW {
        TTTOOLINFOW {
            cbSize: size_of::<TTTOOLINFOW>() as u32,
            uFlags: TTF_IDISHWND | TTF_TRACK | TTF_ABSOLUTE,
            hwnd: owner,
            uId: owner.0 as usize,
            lpszText: text,
            ..Default::default()
        }
    }

    /// Shows `text` by the mouse pointer, or hides the tip for `None`.
    pub fn show(&self, text: Option<&str>) {
        let mut text = wide(text.unwrap_or(""));
        let info = TrackingTip::info(self.owner, PWSTR(text.as_mut_ptr()));
        if text.len() == 1 {
            send(self.tip, TTM_TRACKACTIVATE, 0, ptr(&info));
            return;
        }
        send(self.tip, TTM_UPDATETIPTEXTW, 0, ptr(&info));
        let mut at = POINT::default();
        // SAFETY: at is a valid POINT to fill.
        let _ = unsafe { GetCursorPos(&mut at) };
        let (x, y) = (at.x + 16, at.y + 16);
        send(
            self.tip,
            TTM_TRACKPOSITION,
            0,
            (((y as u32 & 0xFFFF) << 16) | (x as u32 & 0xFFFF)) as isize,
        );
        send(self.tip, TTM_TRACKACTIVATE, 1, ptr(&info));
    }
}

/// A brush that is deleted when dropped.
pub struct Brush(pub HBRUSH);

impl Brush {
    pub fn solid(color: u32) -> Brush {
        // SAFETY: no pointers involved.
        Brush(unsafe {
            windows::Win32::Graphics::Gdi::CreateSolidBrush(windows::Win32::Foundation::COLORREF(
                color,
            ))
        })
    }
}

impl Drop for Brush {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: a brush this created, which nothing has selected any more.
            let _ = unsafe { windows::Win32::Graphics::Gdi::DeleteObject(self.0.into()) };
        }
    }
}
