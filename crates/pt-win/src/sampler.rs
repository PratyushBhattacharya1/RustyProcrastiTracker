//! Looks at the foreground window, on a thread of its own.
//!
//! For each request the thread finds the foreground window and checks whether the user
//! is idle. If not, it builds the sample text: the program, the site in a browser's
//! address bar, and the window title. This is `timerfunc` in `src/timercallback.h` of
//! the C++ app, apart from saving and recording, which stay on the main thread.
//!
//! Reading a browser's address bar is a cross-process UI Automation call that can take
//! a while if the browser is busy, which the C++ app notes can block it. Here only this
//! thread waits; the main thread doesn't send another request until it answers.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

use pt_core::Settings;
use pt_core::rules::Rules;
use pt_core::track::{self, LocalTime, RawInput};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, PostMessageW,
};
use windows::core::{BOOL, PWSTR};

use crate::activity::ACTIVITY;
use crate::address_bar::AddressBar;
use crate::controller::Controllers;
use crate::util::{from_wide, local_now, tick_ms};
use crate::window::WM_SAMPLED;

/// What a look at the foreground window found.
#[derive(Debug)]
pub enum Observation {
    /// Nothing to record: no foreground window, the lock screen, or a process that
    /// can't be inspected.
    Nothing,
    /// The user is idle; nothing recorded.
    Idle,
    /// A sample to record.
    Window {
        program: String,
        site: String,
        title: String,
        idle_seconds: u32,
        activity_ms: u64,
        input: RawInput,
        at: LocalTime,
    },
}

struct Request {
    settings: Settings,
    rules: Option<Arc<Rules>>,
    generation: usize,
}

/// The main thread's end of the sampler thread.
pub struct Sampler {
    requests: Sender<Request>,
    observations: Receiver<Observation>,
    waiting: bool,
    discard: bool,
}

impl Sampler {
    /// Starts the thread. It posts [`WM_SAMPLED`] to `notify` whenever an observation
    /// is ready.
    pub fn start(notify: HWND) -> Result<Sampler, String> {
        let (requests, incoming) = mpsc::channel::<Request>();
        let (outgoing, observations) = mpsc::channel();
        let notify = notify.0 as usize;
        thread::Builder::new()
            .name("sampler".into())
            .spawn(move || {
                // SAFETY: initializes COM for this thread, which UI Automation needs. The
                // multithreaded apartment is what UI Automation clients should use.
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let mut address_bar = None;
                let mut controllers = Controllers::default();
                for request in incoming {
                    let seen = observe(&request, &mut address_bar, &mut controllers);
                    if outgoing.send(seen).is_err() {
                        break;
                    }
                    // SAFETY: posting only queues a message; if the window is gone, it
                    // fails.
                    let _ = unsafe {
                        PostMessageW(
                            Some(HWND(notify as *mut _)),
                            WM_SAMPLED,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    };
                }
            })
            .map_err(|e| format!("Can't start the sampler thread: {e}"))?;
        Ok(Sampler {
            requests,
            observations,
            waiting: false,
            discard: false,
        })
    }

    /// Asks for a look at the foreground window, unless the last one hasn't come back.
    pub fn request(&mut self, settings: &Settings, rules: Option<&Arc<Rules>>) {
        if !self.waiting {
            let request = Request {
                settings: settings.clone(),
                rules: rules.cloned(),
                generation: ACTIVITY.tracking_generation(),
            };
            self.waiting = self.requests.send(request).is_ok();
        }
    }

    /// Ignore a result that crossed the start or end of a pause.
    pub fn discard_current(&mut self) {
        self.discard = self.waiting;
    }

    /// The observation that came back, if there is one.
    pub fn take(&mut self) -> Option<Observation> {
        match self.observations.try_recv() {
            Ok(seen) => {
                self.waiting = false;
                (!std::mem::take(&mut self.discard)).then_some(seen)
            }
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => None,
        }
    }
}

/// Looks at the foreground window. `address_bar` starts as `None` and holds the UI
/// Automation client (or `Some(None)` if it couldn't be made) once a browser whose
/// address bar is read comes to the front: loading UI Automation costs more CPU than the
/// rest of startup, and many sessions never need it.
fn observe(
    request: &Request,
    address_bar: &mut Option<Option<AddressBar>>,
    controllers: &mut Controllers,
) -> Observation {
    let settings = &request.settings;
    let rules = request.rules.as_deref();
    let generation = request.generation;
    // SAFETY: no preconditions.
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() {
        ACTIVITY.continuous(generation, tick_ms(), settings.sample_seconds, false);
        return Observation::Nothing;
    }
    let fullscreen = is_fullscreen(window);
    controllers.update(settings);
    let now = tick_ms();
    let configured =
        settings.capture_counts_as_input || rules.is_some_and(Rules::has_active_programs);
    let mut process = configured.then(|| process_name(window)).flatten();
    if configured && process.as_deref().is_none_or(track::is_ignored) {
        ACTIVITY.continuous(generation, now, settings.sample_seconds, false);
        return Observation::Nothing;
    }
    let program_active = process
        .as_deref()
        .is_some_and(|name| rules.is_some_and(|rules| rules.active_program(name)));
    let device_active = settings.capture_counts_as_input && crate::capture_activity::active();
    ACTIVITY.continuous(
        generation,
        now,
        settings.sample_seconds,
        program_active || device_active,
    );
    let activity_ms = ACTIVITY.activity_ms();
    let since_input = u32::try_from(now.saturating_sub(activity_ms) / 1000).unwrap_or(u32::MAX);
    let idle_seconds = track::idle_seconds(settings, since_input, fullscreen);
    if track::is_idle(settings, idle_seconds) {
        return Observation::Idle;
    }
    let at = local_now();
    if !configured {
        process = process_name(window);
    }
    let Some(process) = process else {
        return Observation::Nothing;
    };
    if track::is_ignored(&process) {
        return Observation::Nothing;
    }
    let Some(title) = window_title(window) else {
        return Observation::Nothing;
    };
    // Take input before a slow browser request can span the next activity epoch.
    let Some(input) = ACTIVITY.take_sample_input(generation) else {
        return Observation::Nothing;
    };
    let url = if track::reads_address_bar(&process) {
        address_bar
            .get_or_insert_with(|| AddressBar::new().ok())
            .as_ref()
            .map_or_else(String::new, |bar| bar.read(window))
    } else {
        String::new()
    };
    Observation::Window {
        program: process,
        site: track::url_site(&url).to_owned(),
        title,
        idle_seconds,
        activity_ms,
        input,
        at,
    }
}

/// Whether `window` covers exactly the primary monitor, as a fullscreen video or game
/// does. The desktop and the shell don't count.
fn is_fullscreen(window: HWND) -> bool {
    // SAFETY: plain window queries; the rectangles are valid to fill.
    unsafe {
        let desktop = GetDesktopWindow();
        if window == desktop || window == GetShellWindow() {
            return false;
        }
        let (mut ours, mut screen) = (RECT::default(), RECT::default());
        GetWindowRect(window, &mut ours).is_ok()
            && GetWindowRect(desktop, &mut screen).is_ok()
            && ours == screen
    }
}

/// The name of the program that owns `window` (see [`track::process_name`]). For a
/// Windows Store app, whose windows belong to a host process, the app's own process.
/// `None` if the process can't be opened.
fn process_name(window: HWND) -> Option<String> {
    let mut pid = 0;
    // SAFETY: pid is a valid u32 to fill.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    let name = process_name_of(pid)?;
    if track::is_window_host(&name) {
        return process_name_of(child_process(window, pid));
    }
    Some(name)
}

/// The text the C++ app reads at most of a window title or process path (its
/// `MAXTMPSTR` buffers), less the terminating null.
const MAX_TEXT: usize = 999;

fn process_name_of(pid: u32) -> Option<String> {
    // The C++ app asks for more access, which fails for elevated programs, and then
    // skips the sample: time in them went unrecorded. This much is all it needs.
    // SAFETY: the handle is closed below; the buffer and its length match.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0u16; MAX_TEXT + 1];
        let mut len = path.len() as u32;
        let found = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(process);
        // Like the C++ app, record the window without a program name if this fails.
        let path = if found {
            String::from_utf16_lossy(&path[..len as usize])
        } else {
            String::new()
        };
        Some(track::process_name(&path))
    }
}

/// A process other than `pid` that owns a child window of `window`, or `pid` if there
/// is none: for Store apps, the app inside the host.
fn child_process(window: HWND, pid: u32) -> u32 {
    struct Search {
        host: u32,
        found: u32,
    }
    extern "system" fn visit(child: HWND, search: LPARAM) -> BOOL {
        // SAFETY: search is the address of the Search below, which outlives the
        // enumeration, and nothing else touches it meanwhile.
        let search = unsafe { &mut *(search.0 as *mut Search) };
        let mut pid = 0;
        // SAFETY: pid is a valid u32 to fill.
        unsafe { GetWindowThreadProcessId(child, Some(&mut pid)) };
        if pid != search.host {
            search.found = pid;
        }
        true.into()
    }
    let mut search = Search {
        host: pid,
        found: pid,
    };
    // SAFETY: the callback only uses search, passed by address, during this call.
    let _ =
        unsafe { EnumChildWindows(Some(window), Some(visit), LPARAM(&raw mut search as isize)) };
    search.found
}

/// Read the whole title so an exclusion can match even past the storage limit.
fn window_title(window: HWND) -> Option<String> {
    const MAX_READ_UNITS: usize = 65_536;
    for _ in 0..3 {
        // SAFETY: queries the title length of a foreground window.
        let length = unsafe { GetWindowTextLengthW(window) }.max(0) as usize;
        if length >= MAX_READ_UNITS {
            return None;
        }
        // Leave space beyond the reported length in case the title changes.
        let mut buf = vec![0u16; length + 2];
        // SAFETY: buf is a valid buffer of the length passed.
        let read = unsafe { GetWindowTextW(window, &mut buf) }.max(0) as usize;
        if read < buf.len() - 1 {
            return Some(from_wide(&buf[..read]));
        }
    }
    // It is safer to skip the changing sample than match an exclusion on a prefix.
    None
}
