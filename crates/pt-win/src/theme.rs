//! The Windows app theme. Native controls keep their input and accessibility behavior.

use windows::Win32::Foundation::{COLORREF, ERROR_SUCCESS, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, COLOR_WINDOW, COLOR_WINDOWTEXT, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DrawFocusRect, DrawTextW, EndPaint, FillRect, FrameRect, GetSysColor, HDC, PAINTSTRUCT,
    RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RedrawWindow, SelectObject, SetBkColor,
    SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Controls::{
    CDDS_PREPAINT, CDIS_DEFAULT, CDIS_DISABLED, CDIS_FOCUS, CDIS_HOT, CDIS_SELECTED,
    CDRF_SKIPDEFAULT, LVM_SETBKCOLOR, LVM_SETTEXTBKCOLOR, LVM_SETTEXTCOLOR, NM_CUSTOMDRAW,
    NMCUSTOMDRAW, NMHDR, SetWindowTheme, TCIF_TEXT, TCITEMW, TCM_GETCURSEL, TCM_GETITEMCOUNT,
    TCM_GETITEMRECT, TCM_GETITEMW, TVM_GETITEMHEIGHT, TVM_SETBKCOLOR, TVM_SETITEMHEIGHT,
    TVM_SETLINECOLOR, TVM_SETTEXTCOLOR,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::Shell::{
    DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BS_DEFPUSHBUTTON, BS_PUSHBUTTON, BS_TYPEMASK, GW_CHILD, GW_HWNDNEXT, GWL_STYLE, GetClassNameW,
    GetWindow, GetWindowLongPtrW, GetWindowTextW, SPI_GETHIGHCONTRAST,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageW, SystemParametersInfoW, WM_CTLCOLORBTN,
    WM_CTLCOLORDLG, WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_GETFONT,
    WM_NCDESTROY, WM_NOTIFY, WM_PAINT, WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_THEMECHANGED,
};
use windows::core::{PCWSTR, PWSTR, w};

use crate::controls::{Brush, client_rect};

const TEXT: COLORREF = COLORREF(0xE8_E8_E8);
const MUTED_TEXT: COLORREF = COLORREF(0xA6_A6_A6);
const BACKGROUND: COLORREF = COLORREF(0x20_20_20);
const SURFACE: COLORREF = COLORREF(0x29_29_29);
const BORDER: COLORREF = COLORREF(0x0064_6464);
const SUBCLASS_ID: usize = 1;

thread_local! {
    pub static DARK: DarkBrushes = DarkBrushes {
        background: Brush::solid(BACKGROUND.0),
        surface: Brush::solid(SURFACE.0),
        raised: Brush::solid(0x38_38_38),
        border: Brush::solid(BORDER.0),
        selected: Brush::solid(0x0054_4332),
        accent: Brush::solid(0xEA_B9_75),
    };
}

pub struct DarkBrushes {
    pub background: Brush,
    pub surface: Brush,
    raised: Brush,
    pub border: Brush,
    pub selected: Brush,
    pub accent: Brush,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum Theme {
    Light,
    Dark,
    HighContrast,
}

impl Theme {
    fn from_data(data: usize) -> Self {
        match data {
            1 => Self::Dark,
            2 => Self::HighContrast,
            _ => Self::Light,
        }
    }
}

/// This is the app setting in Windows Personalization, independent of the taskbar theme.
fn system_theme() -> Theme {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: contrast and its size match SPI_GETHIGHCONTRAST.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some((&mut contrast as *mut HIGHCONTRASTW).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if read.is_ok() && contrast.dwFlags.contains(HCF_HIGHCONTRASTON) {
        return Theme::HighContrast;
    }
    let mut light = 1u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the output buffer and size are for one DWORD.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut light as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status == ERROR_SUCCESS && light == 0 {
        Theme::Dark
    } else {
        Theme::Light
    }
}

/// Applies the theme after the dialog has created its controls.
pub fn attach(dialog: HWND) {
    let theme = system_theme();
    // SAFETY: a dialog on this thread with a procedure in this executable.
    let attached =
        unsafe { SetWindowSubclass(dialog, Some(dialog_proc), SUBCLASS_ID, theme as usize) };
    if attached.as_bool() && theme != Theme::Light {
        apply(dialog, theme);
    }
}

/// The theme already applied to this dialog. Painting never reads system settings.
pub fn of(dialog: HWND) -> Theme {
    let mut data = Theme::Light as usize;
    // SAFETY: data is a valid output, and the dialog belongs to this thread.
    let _ = unsafe { GetWindowSubclass(dialog, Some(dialog_proc), SUBCLASS_ID, Some(&mut data)) };
    Theme::from_data(data)
}

/// What text on a theme's window background is drawn in.
pub fn text_color(theme: Theme) -> COLORREF {
    match theme {
        Theme::Dark => TEXT,
        // SAFETY: a system color query.
        _ => COLORREF(unsafe { GetSysColor(COLOR_WINDOWTEXT) }),
    }
}

fn apply(dialog: HWND, theme: Theme) {
    let dark = theme == Theme::Dark;
    let enabled = i32::from(dark);
    // SAFETY: enabled is a BOOL and lives through the call. Older versions of Windows
    // can reject this attribute and still use the client colors below.
    let _ = unsafe {
        DwmSetWindowAttribute(
            dialog,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&enabled as *const i32).cast(),
            size_of::<i32>() as u32,
        )
    };
    // SAFETY: the children belong to this dialog on this thread.
    unsafe {
        let mut child = GetWindow(dialog, GW_CHILD).ok();
        while let Some(window) = child {
            style_control(window, dark);
            child = GetWindow(window, GW_HWNDNEXT).ok();
        }
        let _ = RedrawWindow(
            Some(dialog),
            None,
            None,
            RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN,
        );
    }
}

fn class_is(window: HWND, class: &str) -> bool {
    let mut name = [0u16; 32];
    // SAFETY: name is a valid output buffer.
    let count = unsafe { GetClassNameW(window, &mut name) }.max(0) as usize;
    name[..count].iter().copied().eq(class.encode_utf16())
}

fn send(window: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: plain messages with scalar arguments to our own controls.
    unsafe { SendMessageW(window, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0 }
}

fn style_control(window: HWND, dark: bool) {
    // Use the shell's dark parts if this Windows build has them. Explicit colors
    // below cover the tree and list contents even without those parts.
    let explorer = if dark {
        w!("DarkMode_Explorer")
    } else {
        PCWSTR::null()
    };
    if class_is(window, "SysTreeView32") {
        let background = if dark { SURFACE.0 as isize } else { -1 };
        let foreground = if dark { TEXT.0 as isize } else { -1 };
        let lines = if dark { BORDER.0 as isize } else { -1 };
        // SAFETY: this is a control belonging to our dialog.
        let _ = unsafe { SetWindowTheme(window, explorer, PCWSTR::null()) };
        send(window, TVM_SETBKCOLOR, 0, background);
        send(window, TVM_SETTEXTCOLOR, 0, foreground);
        send(window, TVM_SETLINECOLOR, 0, lines);
        // Start from the native height on each theme change. Dark mode needs an
        // extra band below the label to show the time bar at a shared scale.
        send(window, TVM_SETITEMHEIGHT, usize::MAX, 0);
        if dark {
            let native_height = send(window, TVM_GETITEMHEIGHT, 0, 0) as usize;
            // SAFETY: the tree belongs to this dialog.
            let dpi = unsafe { GetDpiForWindow(window) }.max(96) as usize;
            // The control rounds odd heights down. Add both margins in even pixels.
            let padding = (6 * dpi).div_ceil(96);
            send(window, TVM_SETITEMHEIGHT, native_height + 2 * padding, 0);
        }
    } else if class_is(window, "SysListView32") {
        // SAFETY: system color queries and a control belonging to our dialog.
        let (background, foreground) = unsafe {
            let _ = SetWindowTheme(window, explorer, PCWSTR::null());
            if dark {
                (SURFACE.0, TEXT.0)
            } else {
                (GetSysColor(COLOR_WINDOW), GetSysColor(COLOR_WINDOWTEXT))
            }
        };
        send(window, LVM_SETBKCOLOR, 0, background as isize);
        send(window, LVM_SETTEXTBKCOLOR, 0, background as isize);
        send(window, LVM_SETTEXTCOLOR, 0, foreground as isize);
    } else if class_is(window, "SysTabControl32") {
        // SAFETY: our tab control on the dialog thread.
        unsafe {
            if dark {
                let _ = SetWindowSubclass(window, Some(tab_proc), SUBCLASS_ID, 0);
            } else {
                let _ = RemoveWindowSubclass(window, Some(tab_proc), SUBCLASS_ID);
            }
        }
    } else if [
        "Button",
        "Edit",
        "ComboBox",
        "SysDateTimePick32",
        "msctls_trackbar32",
    ]
    .into_iter()
    .any(|class| class_is(window, class))
    {
        // SAFETY: this is a control belonging to our dialog.
        let _ = unsafe { SetWindowTheme(window, explorer, PCWSTR::null()) };
    }
}

extern "system" fn dialog_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let theme = Theme::from_data(data);
    match message {
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED => {
            // SAFETY: forwards the original message to the dialog.
            let result = unsafe { DefSubclassProc(dialog, message, wparam, lparam) };
            let updated = system_theme();
            if updated != theme {
                // Update the reference data before sending any more control messages.
                // SAFETY: this dialog is still on this thread handling the message.
                if unsafe {
                    SetWindowSubclass(dialog, Some(dialog_proc), SUBCLASS_ID, updated as usize)
                }
                .as_bool()
                {
                    apply(dialog, updated);
                }
            } else if message == WM_SYSCOLORCHANGE && theme == Theme::HighContrast {
                // A change between contrast palettes keeps the same theme enum.
                apply(dialog, updated);
            }
            return result;
        }
        WM_CTLCOLORDLG | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_CTLCOLOREDIT
        | WM_CTLCOLORLISTBOX
            if theme == Theme::Dark =>
        {
            let dc = HDC(wparam.0 as *mut _);
            let field = matches!(message, WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX);
            // SAFETY: WM_CTLCOLOR supplies the control's device context.
            unsafe {
                SetTextColor(dc, TEXT);
                SetBkColor(dc, if field { SURFACE } else { BACKGROUND });
            }
            return DARK.with(|colors| {
                let brush = if field {
                    &colors.surface
                } else {
                    &colors.background
                };
                LRESULT(brush.0.0 as isize)
            });
        }
        WM_NOTIFY if theme == Theme::Dark && lparam.0 != 0 => {
            // SAFETY: WM_NOTIFY's lparam points to a notification header.
            let header = unsafe { &*(lparam.0 as *const NMHDR) };
            if header.code == NM_CUSTOMDRAW {
                // SAFETY: custom draw notifications include an NMCUSTOMDRAW.
                let draw = unsafe { &*(lparam.0 as *const NMCUSTOMDRAW) };
                if draw.dwDrawStage == CDDS_PREPAINT
                    && class_is(header.hwndFrom, "Button")
                    && draw_button(draw)
                {
                    return LRESULT(CDRF_SKIPDEFAULT as isize);
                }
            }
        }
        WM_NCDESTROY => {
            // SAFETY: remove only our subclass while this window is still valid.
            let _ = unsafe { RemoveWindowSubclass(dialog, Some(dialog_proc), SUBCLASS_ID) };
        }
        _ => {}
    }
    // SAFETY: forwards the original message unchanged.
    unsafe { DefSubclassProc(dialog, message, wparam, lparam) }
}

/// Paint push buttons without changing their style, focus, or default button behavior.
fn draw_button(draw: &NMCUSTOMDRAW) -> bool {
    let button = draw.hdr.hwndFrom;
    // SAFETY: the button and paint DC come from its custom draw notification.
    unsafe {
        let style = GetWindowLongPtrW(button, GWL_STYLE) as i32 & BS_TYPEMASK;
        if !matches!(style, BS_PUSHBUTTON | BS_DEFPUSHBUTTON) {
            return false;
        }
        let mut text = [0u16; 256];
        let count = GetWindowTextW(button, &mut text).max(0) as usize;
        let dc = draw.hdc;
        let disabled = draw.uItemState.contains(CDIS_DISABLED);
        let pressed = draw.uItemState.contains(CDIS_SELECTED);
        let hot = draw.uItemState.contains(CDIS_HOT);
        let focused = draw.uItemState.contains(CDIS_FOCUS);
        let default = style == BS_DEFPUSHBUTTON || draw.uItemState.contains(CDIS_DEFAULT);
        DARK.with(|colors| {
            let fill = if pressed {
                &colors.selected
            } else if hot {
                &colors.raised
            } else {
                &colors.surface
            };
            let frame = if default {
                &colors.accent
            } else {
                &colors.border
            };
            let mut rect = draw.rc;
            FillRect(dc, &rect, fill.0);
            FrameRect(dc, &rect, frame.0);
            let old_text = SetTextColor(dc, if disabled { MUTED_TEXT } else { TEXT });
            let old_mode = SetBkMode(dc, TRANSPARENT);
            DrawTextW(
                dc,
                &mut text[..count],
                &mut rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SetTextColor(dc, old_text);
            SetBkMode(
                dc,
                windows::Win32::Graphics::Gdi::BACKGROUND_MODE(old_mode as u32),
            );
            if focused {
                rect.left += 3;
                rect.top += 3;
                rect.right -= 3;
                rect.bottom -= 3;
                let _ = DrawFocusRect(dc, &rect);
            }
        });
    }
    true
}

extern "system" fn tab_proc(
    tab: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if message == WM_PAINT {
        let mut paint = PAINTSTRUCT::default();
        // SAFETY: the tab is our control and paint is valid through EndPaint.
        unsafe {
            let dc = BeginPaint(tab, &mut paint);
            paint_tabs(tab, dc);
            let _ = EndPaint(tab, &paint);
        }
        return LRESULT(0);
    }
    if message == WM_NCDESTROY {
        // SAFETY: remove only our subclass while the tab is still valid.
        let _ = unsafe { RemoveWindowSubclass(tab, Some(tab_proc), SUBCLASS_ID) };
    }
    // SAFETY: keep all native tab input and accessibility handling.
    unsafe { DefSubclassProc(tab, message, wparam, lparam) }
}

fn paint_tabs(tab: HWND, dc: HDC) {
    let area = client_rect(tab);
    let selected = send(tab, TCM_GETCURSEL, 0, 0);
    let count = send(tab, TCM_GETITEMCOUNT, 0, 0).max(0) as usize;
    // SAFETY: dc is the current tab's paint DC. The font belongs to the tab and
    // is selected out before painting finishes.
    unsafe {
        let font = windows::Win32::Graphics::Gdi::HGDIOBJ(send(tab, WM_GETFONT, 0, 0) as *mut _);
        let old_font = (!font.is_invalid()).then(|| SelectObject(dc, font));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, TEXT);
        DARK.with(|colors| {
            FillRect(dc, &area, colors.background.0);
            for i in 0..count {
                let mut rect = RECT::default();
                let mut text = [0u16; 64];
                let mut item = TCITEMW {
                    mask: TCIF_TEXT,
                    pszText: PWSTR(text.as_mut_ptr()),
                    cchTextMax: text.len() as i32,
                    ..Default::default()
                };
                if SendMessageW(
                    tab,
                    TCM_GETITEMRECT,
                    Some(WPARAM(i)),
                    Some(LPARAM(&mut rect as *mut RECT as isize)),
                )
                .0 == 0
                    || SendMessageW(
                        tab,
                        TCM_GETITEMW,
                        Some(WPARAM(i)),
                        Some(LPARAM(&mut item as *mut TCITEMW as isize)),
                    )
                    .0 == 0
                {
                    continue;
                }
                let active = i as isize == selected;
                FillRect(
                    dc,
                    &rect,
                    if active {
                        colors.raised.0
                    } else {
                        colors.surface.0
                    },
                );
                FrameRect(
                    dc,
                    &rect,
                    if active {
                        colors.accent.0
                    } else {
                        colors.border.0
                    },
                );
                let len = text.iter().position(|&ch| ch == 0).unwrap_or(text.len());
                DrawTextW(
                    dc,
                    &mut text[..len],
                    &mut rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                if active && GetFocus() == tab {
                    rect.left += 3;
                    rect.top += 3;
                    rect.right -= 3;
                    rect.bottom -= 3;
                    let _ = DrawFocusRect(dc, &rect);
                }
            }
        });
        if let Some(old_font) = old_font {
            SelectObject(dc, old_font);
        }
    }
}
