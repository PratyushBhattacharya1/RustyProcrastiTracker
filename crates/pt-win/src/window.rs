//! The hidden main window: the tray icon and its menu, the message loop, and the
//! messages the other threads and the benchmark harness send.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use pt_core::stats::reports::Format;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
use windows::Win32::UI::Controls::{LIM_LARGE, LIM_SMALL, LoadIconMetric};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, HICON,
    IDC_ARROW, IsDialogMessageW, KillTimer, LoadCursorW, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow,
    SetTimer, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WINDOW_EX_STYLE, WM_APP,
    WM_COMMAND, WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_TIMER,
    WM_USER, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::app::{self, App, Pause};
use crate::util::{instance, resource};
use crate::{dialogs, exports, limits, stats};

/// The tray icon's notifications.
pub const WM_TRAY: u32 = WM_USER + 1;
/// From the input threads: input resumed after a pause of `lparam` seconds.
pub const WM_AWAY: u32 = WM_APP + 1;
/// From the sampler thread: an observation is ready.
pub const WM_SAMPLED: u32 = WM_APP + 2;
/// Something went wrong that the user should hear about.
pub const WM_WARN: u32 = WM_APP + 3;

/// Commands, numbered as in the C++ app (two letters). The benchmark harness sends
/// [`CMD_STATS`] and [`CMD_EXIT`], and a second copy of the app sends [`CMD_STATS`].
pub const CMD_STATS: u16 = u16::from_be_bytes(*b"ST");
pub const CMD_SETTINGS: u16 = u16::from_be_bytes(*b"AS");
const CMD_TRACKING_RULES: u16 = u16::from_be_bytes(*b"TR");
const CMD_LIMITS: u16 = u16::from_be_bytes(*b"DL");
pub const CMD_ABOUT: u16 = u16::from_be_bytes(*b"AB");
pub const CMD_EXPORT_HTML: u16 = u16::from_be_bytes(*b"EH");
const CMD_EXPORT_PATH_CSV: u16 = u16::from_be_bytes(*b"EC");
const CMD_EXPORT_TAG_CSV: u16 = u16::from_be_bytes(*b"ET");
const CMD_EXPORT_JSON: u16 = u16::from_be_bytes(*b"EJ");
const CMD_EXPORT_TIMELINE_CSV: u16 = u16::from_be_bytes(*b"EI");
pub const CMD_EXPORT_VIEW: u16 = u16::from_be_bytes(*b"EF");
pub const CMD_MERGE: u16 = u16::from_be_bytes(*b"MD");
const CMD_PAUSE_SHORT: u16 = u16::from_be_bytes(*b"P1");
const CMD_PAUSE_HOUR: u16 = u16::from_be_bytes(*b"P2");
const CMD_PAUSE_MANUAL: u16 = u16::from_be_bytes(*b"PM");
const CMD_RESUME: u16 = u16::from_be_bytes(*b"RP");
pub const CMD_EXIT: u16 = u16::from_be_bytes(*b"EX");

/// Takes a sample.
pub const TIMER_SAMPLE: usize = 1;
/// Retries adding the tray icon, when Explorer wasn't ready for it.
const TIMER_TRAY: usize = 2;
pub const TIMER_PAUSE: usize = 3;

/// The app's icon, in `res/procrastitracker.rc`.
pub const IDI_APP: u16 = 107;
const IDI_PAUSED: u16 = 112;

/// The message Explorer broadcasts when it (re)starts, after which tray icons must be
/// added again.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// Creates the main window, which is never shown, with the given class name.
pub fn create(class: &str) -> Result<HWND, String> {
    let class = HSTRING::from(class);
    // SAFETY: the class and window names outlive the calls that read them, and the
    // window procedure is a function of this executable.
    unsafe {
        let icon = icon(true);
        let class_info = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            hInstance: instance(),
            hIcon: icon,
            hIconSm: self::icon(false),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as usize as *mut _),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        if RegisterClassExW(&class_info) == 0 {
            return Err(format!(
                "Can't register the main window class: {}",
                windows::core::Error::from_thread()
            ));
        }
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            &class,
            w!("procrastitracker"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            0,
            300,
            150,
            None,
            None,
            Some(instance()),
            None,
        )
        .map_err(|e| format!("Can't create the main window: {e}"))?;
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);
        Ok(window)
    }
}

thread_local! {
    /// The app's icons, small and large, once loaded. An icon from `LoadIconMetric`
    /// belongs to whoever loaded it, so loading one per use would leak each of them.
    static ICONS: Cell<[Option<HICON>; 2]> = const { Cell::new([None; 2]) };
    static PAUSED_ICON: Cell<Option<HICON>> = const { Cell::new(None) };
}

/// The app's icon, at the size the system uses for large or small icons. Loaded once
/// and kept for as long as the app runs.
pub fn icon(large: bool) -> HICON {
    ICONS.with(|icons| {
        let mut all = icons.get();
        if let Some(icon) = all[usize::from(large)] {
            return icon;
        }
        let size = if large { LIM_LARGE } else { LIM_SMALL };
        // SAFETY: loads a resource of this executable.
        let loaded = unsafe { LoadIconMetric(Some(instance()), resource(IDI_APP), size) };
        let Ok(icon) = loaded else {
            return HICON::default();
        };
        all[usize::from(large)] = Some(icon);
        icons.set(all);
        icon
    })
}

fn tray_icon(paused: bool) -> HICON {
    if !paused {
        return icon(false);
    }
    if let Some(icon) = PAUSED_ICON.get() {
        return icon;
    }
    // SAFETY: loads a resource of this executable, kept for the process lifetime.
    if let Ok(paused) = unsafe { LoadIconMetric(Some(instance()), resource(IDI_PAUSED), LIM_SMALL) }
    {
        PAUSED_ICON.set(Some(paused));
        paused
    } else {
        icon(false)
    }
}

fn tray_data(window: HWND, paused: bool) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: tray_icon(paused),
        ..Default::default()
    };
    let tip = if paused {
        "ProcrastiTracker (paused)"
    } else {
        "ProcrastiTracker (active)"
    };
    copy_text(&mut data.szTip, tip);
    data
}

/// Adds the tray icon. If Explorer isn't ready (it can start after the app at logon),
/// keeps trying every few seconds; the app tracks without the icon meanwhile.
pub fn show_tray_icon(window: HWND) {
    let paused = app::with(|app| app.is_paused()) == Some(true);
    show_tray_state(window, paused);
}

pub fn show_tray_state(window: HWND, paused: bool) {
    let data = tray_data(window, paused);
    // SAFETY: data describes our tray icon and lives through the call.
    if !unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool() && !add_tray_icon(window, paused)
    {
        // SAFETY: a timer on our own window.
        unsafe { SetTimer(Some(window), TIMER_TRAY, 5000, None) };
    }
}

fn add_tray_icon(window: HWND, paused: bool) -> bool {
    let data = tray_data(window, paused);
    // SAFETY: data is a valid NOTIFYICONDATAW. Adding fails if Explorer kept the icon
    // (it can say it restarted when it didn't), so then update it instead.
    unsafe {
        Shell_NotifyIconW(NIM_ADD, &data).as_bool()
            || Shell_NotifyIconW(NIM_MODIFY, &data).as_bool()
    }
}

/// Shows a notification, without a sound or a window of our own. Windows decides whether
/// it shows at once: it can hold it back while something is fullscreen. Without a tray
/// icon there is none.
pub fn notify(window: HWND, title: &str, text: &str) {
    let mut data = tray_data(window, false);
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = NIIF_INFO;
    copy_text(&mut data.szInfoTitle, title);
    copy_text(&mut data.szInfo, text);
    // SAFETY: data is a valid NOTIFYICONDATAW, and NIF_INFO leaves the icon as it is.
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

/// Copies as much of `text` as fits into a zeroed buffer with a terminator.
fn copy_text(to: &mut [u16], text: &str) {
    let room = to.len() - 1;
    for (to, from) in to[..room].iter_mut().zip(text.encode_utf16()) {
        *to = from;
    }
}

pub fn remove_tray_icon(window: HWND) {
    let data = tray_data(window, false);
    // SAFETY: data is a valid NOTIFYICONDATAW.
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
}

/// Pumps messages until the main window is destroyed.
pub fn run_loop() {
    let mut msg = MSG::default();
    // SAFETY: msg is a valid MSG to fill; the away dialog handle is checked before use.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            // The away dialog is modeless, so its keyboard handling happens here.
            let dialog = dialogs::away_dialog();
            if !dialog.is_invalid() && IsDialogMessageW(dialog, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_COMMAND => {
            if command(window, wparam.0 as u16) {
                return LRESULT(0);
            }
        }
        WM_TIMER if wparam.0 == TIMER_SAMPLE => {
            app::with(App::tick);
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == TIMER_PAUSE => {
            app::with(App::resume_if_due);
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == TIMER_TRAY => {
            let paused = app::with(|app| app.is_paused()) == Some(true);
            if add_tray_icon(window, paused) {
                // SAFETY: our own timer.
                let _ = unsafe { KillTimer(Some(window), TIMER_TRAY) };
            }
            return LRESULT(0);
        }
        WM_SAMPLED => {
            app::with(App::take_observations);
            return LRESULT(0);
        }
        WM_AWAY => {
            if crate::activity::ACTIVITY.current_away(wparam.0) {
                app::away(window, u32::try_from(lparam.0).unwrap_or(0));
            }
            return LRESULT(0);
        }
        WM_TRAY => {
            let event = lparam.0 as u32 & 0xFFFF;
            match event {
                // A click on a notification asks for more about it.
                WM_LBUTTONUP | NIN_BALLOONUSERCLICK => stats::show(window),
                WM_RBUTTONUP => show_menu(window),
                _ => {}
            }
            return LRESULT(0);
        }
        WM_WARN => {
            app::show_warnings(window);
            return LRESULT(0);
        }
        // Logoff, restart or shutdown: save now. Windows may end the process without
        // another message once the session ends.
        WM_QUERYENDSESSION => {
            app::with(App::save);
            return LRESULT(1);
        }
        WM_DESTROY => {
            // SAFETY: no preconditions.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => {}
    }
    let taskbar_created = TASKBAR_CREATED.load(Relaxed);
    if taskbar_created != 0 && message == taskbar_created {
        show_tray_icon(window);
        return LRESULT(0);
    }
    // SAFETY: passes the message on unchanged.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Runs a menu command; false for commands it doesn't know.
fn command(window: HWND, id: u16) -> bool {
    match id {
        CMD_STATS => stats::show(window),
        CMD_SETTINGS => dialogs::settings(window),
        CMD_TRACKING_RULES => crate::tracking_rules::show(window),
        CMD_LIMITS => limits::show(window),
        CMD_ABOUT => dialogs::about(window),
        CMD_EXPORT_HTML => exports::export_html(window),
        CMD_EXPORT_VIEW => exports::export_view(window),
        CMD_EXPORT_PATH_CSV => exports::report(window, Format::PathsCsv),
        CMD_EXPORT_TAG_CSV => exports::report(window, Format::TagsCsv),
        CMD_EXPORT_JSON => exports::report(window, Format::TreeJson),
        CMD_EXPORT_TIMELINE_CSV => exports::report(window, Format::TimelineCsv),
        CMD_MERGE => exports::merge(window),
        CMD_PAUSE_SHORT => {
            app::with(|app| app.pause_tracking(Pause::minutes(15)));
        }
        CMD_PAUSE_HOUR => {
            app::with(|app| app.pause_tracking(Pause::minutes(60)));
        }
        CMD_PAUSE_MANUAL => {
            app::with(|app| app.pause_tracking(Pause::Manual));
        }
        CMD_RESUME => {
            app::with(App::resume_tracking);
        }
        CMD_EXIT => {
            // SAFETY: our own window; the message loop ends when it is gone.
            let _ = unsafe { DestroyWindow(window) };
        }
        _ => return false,
    }
    true
}

fn show_menu(window: HWND) {
    let paused = app::with(|app| app.is_paused()) == Some(true);
    // SAFETY: the menu is created, shown and destroyed here; the strings are literals.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        for (id, text) in [
            (CMD_STATS, w!("View Statistics..")),
            (CMD_SETTINGS, w!("Advanced Settings..")),
            (CMD_TRACKING_RULES, w!("Tracking Rules...")),
            (CMD_LIMITS, w!("Daily Limits...")),
            (CMD_EXPORT_HTML, w!("Export HTML (view)..")),
            (CMD_EXPORT_VIEW, w!("Export database (view) ..")),
            (CMD_EXPORT_PATH_CSV, w!("Export Paths as CSV...")),
            (CMD_EXPORT_TAG_CSV, w!("Export Tags by Day as CSV...")),
            (CMD_EXPORT_JSON, w!("Export Activity as JSON...")),
            (CMD_EXPORT_TIMELINE_CSV, w!("Export Timeline as CSV...")),
            (CMD_MERGE, w!("Merge in database..")),
            (CMD_ABOUT, w!("About..")),
        ] {
            let _ = AppendMenuW(menu, MF_STRING, usize::from(id), text);
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        if paused {
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                usize::from(CMD_RESUME),
                w!("Resume Tracking"),
            );
        } else if let Ok(pause) = CreatePopupMenu() {
            for (id, text) in [
                (CMD_PAUSE_SHORT, w!("15 minutes")),
                (CMD_PAUSE_HOUR, w!("1 hour")),
                (CMD_PAUSE_MANUAL, w!("Until resumed")),
            ] {
                let _ = AppendMenuW(pause, MF_STRING, usize::from(id), text);
            }
            if AppendMenuW(menu, MF_POPUP, pause.0 as usize, w!("Pause Tracking")).is_err() {
                let _ = DestroyMenu(pause);
            }
        }
        let _ = AppendMenuW(menu, MF_STRING, usize::from(CMD_EXIT), w!("Exit"));
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Without this the menu doesn't close when clicking elsewhere.
        let _ = SetForegroundWindow(window);
        let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, at.x, at.y, None, window, None);
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
    }
}
