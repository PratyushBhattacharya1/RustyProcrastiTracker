//! Input: when the last one was, how much there was, and noticing the user come back.
//!
//! Low-level keyboard and mouse hooks see every input event in the session. They run on
//! a thread of their own, which must keep pumping messages for them to be called, and
//! only update counters and the input clock in [`ACTIVITY`]. Windows quietly removes a low-level hook
//! whose callback takes too long. The game controller poller reports through the same
//! [`Activity::input`].
//!
//! This is `src/IdleTracker.cpp` and `CheckAway` in `src/away.h` of the C++ app.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::Duration;

use pt_core::idle_tail::IdleClock;
use pt_core::track::RawInput;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, HHOOK, KillTimer, MSG,
    MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW, PostMessageW, PostThreadMessageW, SetTimer,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_TIMER,
};

use crate::util::{instance, tick_ms};
use crate::window::WM_AWAY;

/// Input state shared by the hook, controller, sampler and main threads.
pub static ACTIVITY: Activity = Activity::new();

pub struct Activity {
    clock: Mutex<Option<IdleClock>>,
    tracking_paused: AtomicBool,
    tracking_generation: AtomicUsize,
    key_events: AtomicU32,
    left_clicks: AtomicU32,
    right_clicks: AtomicU32,
    wheel_delta: AtomicU32,
    /// Input after a longer pause than this tells the main window (the idle setting).
    idle_seconds: AtomicU32,
    /// The main window, as an address, or 0 before there is one.
    notify: AtomicUsize,
}

impl Activity {
    const fn new() -> Activity {
        Activity {
            clock: Mutex::new(None),
            tracking_paused: AtomicBool::new(false),
            tracking_generation: AtomicUsize::new(1),
            key_events: AtomicU32::new(0),
            left_clicks: AtomicU32::new(0),
            right_clicks: AtomicU32::new(0),
            wheel_delta: AtomicU32::new(0),
            idle_seconds: AtomicU32::new(u32::MAX),
            notify: AtomicUsize::new(0),
        }
    }

    /// Starts counting: input counts as just now, and the user coming back after more
    /// than `idle_seconds` posts [`WM_AWAY`] to `notify`.
    pub fn start(&self, notify: HWND, idle_seconds: u32, retain_expired: bool) {
        self.with_clock(|clock| clock.start(tick_ms(), retain_expired));
        self.idle_seconds.store(idle_seconds, Relaxed);
        self.notify.store(notify.0 as usize, Relaxed);
    }

    /// Discards idle history and input counts at either edge of a tracking pause.
    pub fn set_tracking_paused(&self, paused: bool, retain_expired: bool) {
        self.tracking_paused.store(true, Relaxed);
        self.with_clock(|clock| {
            self.tracking_generation.fetch_add(1, Relaxed);
            clock.start(tick_ms(), retain_expired && !paused);
        });
        self.take_input();
        self.tracking_paused.store(paused, Relaxed);
    }

    pub fn set_idle_seconds(&self, idle_seconds: u32) {
        self.idle_seconds.store(idle_seconds, Relaxed);
    }

    /// Notes an input event at `now_ms`. If the one before it was more than the idle
    /// setting ago, tells the main window how long the pause was, which decides whether
    /// it counts as away time. An event older than the last one changes nothing.
    pub fn input(&self, now_ms: u64) {
        let limit = self.idle_seconds.load(Relaxed);
        let pause = self.with_clock(|clock| {
            if self.tracking_paused.load(Relaxed) {
                None
            } else {
                clock
                    .input(now_ms, limit)
                    .map(|seconds| (seconds, self.tracking_generation.load(Relaxed)))
            }
        });
        if let Some((pause, generation)) = pause {
            let window = self.notify.load(Relaxed);
            if window != 0 {
                // SAFETY: posting only queues a message; if the window is gone, it fails.
                let _ = unsafe {
                    PostMessageW(
                        Some(HWND(window as *mut _)),
                        WM_AWAY,
                        WPARAM(generation),
                        LPARAM(pause as isize),
                    )
                };
            }
        }
    }

    /// Rejects an away notification queued before the most recent pause or resume.
    pub fn current_away(&self, generation: usize) -> bool {
        generation == 0 || generation == self.tracking_generation.load(Relaxed)
    }

    /// The hook and sampler take this lock only to update timestamps and move
    /// expired epochs. No window calls or registry reads take place under it.
    fn with_clock<T>(&self, f: impl FnOnce(&mut IdleClock) -> T) -> T {
        let mut clock = self.clock.lock().unwrap_or_else(|error| error.into_inner());
        f(clock.get_or_insert_with(IdleClock::default))
    }

    pub fn tracking_generation(&self) -> usize {
        self.tracking_generation.load(Relaxed)
    }

    pub fn continuous(&self, generation: usize, now_ms: u64, sample_seconds: u32, active: bool) {
        let limit = self.idle_seconds.load(Relaxed);
        self.with_clock(|clock| {
            if self.is_current_sample(generation) {
                clock.continuous(now_ms, sample_seconds, limit, active);
            }
        });
    }

    /// A stale request must not drain input that arrived after tracking resumed.
    pub fn take_sample_input(&self, generation: usize) -> Option<RawInput> {
        self.with_clock(|_| {
            self.is_current_sample(generation)
                .then(|| self.take_input())
        })
    }

    fn is_current_sample(&self, generation: usize) -> bool {
        !self.tracking_paused.load(Relaxed) && self.tracking_generation() == generation
    }

    pub fn activity_snapshot(&self) -> (u64, u64, Vec<u64>) {
        self.with_clock(|clock| (tick_ms(), clock.activity_ms(), clock.take_expired()))
    }

    pub fn activity_ms(&self) -> u64 {
        self.with_clock(|clock| clock.activity_ms())
    }

    pub fn set_retain_expired(&self, retain: bool) {
        self.with_clock(|clock| clock.set_retain_expired(retain));
    }

    /// When the last real input was, on the tick clock.
    pub fn last_input_ms(&self) -> u64 {
        self.with_clock(|clock| clock.last_input_ms())
    }

    /// The input counted since the last call, resetting the counts.
    pub fn take_input(&self) -> RawInput {
        RawInput {
            key_events: self.key_events.swap(0, Relaxed),
            left_clicks: self.left_clicks.swap(0, Relaxed),
            right_clicks: self.right_clicks.swap(0, Relaxed),
            wheel_delta: self.wheel_delta.swap(0, Relaxed),
        }
    }
}

/// When Windows last saw keyboard or mouse input in this session, on the [`tick_ms`]
/// clock, given that clock's `now_ms`. Doesn't depend on the hooks.
pub fn system_last_input_ms(now_ms: u64) -> Option<u64> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: info is a valid LASTINPUTINFO with its size filled in.
    if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        return None;
    }
    // dwTime is on the GetTickCount clock: the low 32 bits of GetTickCount64, wrapping
    // every 49.7 days.
    let ago = (now_ms as u32).wrapping_sub(info.dwTime);
    Some(now_ms.saturating_sub(u64::from(ago)))
}

thread_local! {
    /// Where the mouse was at its last event, so moves that don't move it don't count.
    static MOUSE_AT: Cell<POINT> = const { Cell::new(POINT { x: -1, y: -1 }) };
}

extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        ACTIVITY.key_events.fetch_add(1, Relaxed);
        ACTIVITY.input(tick_ms());
    }
    // SAFETY: passes the hook's own arguments on, as every hook must.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for WH_MOUSE_LL with HC_ACTION, lparam points to an MSLLHOOKSTRUCT
        // that is valid for the duration of the call.
        let event = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let message = wparam.0 as u32;
        match message {
            WM_LBUTTONDOWN => {
                ACTIVITY.left_clicks.fetch_add(1, Relaxed);
            }
            WM_RBUTTONDOWN => {
                ACTIVITY.right_clicks.fetch_add(1, Relaxed);
            }
            WM_MOUSEWHEEL => {
                let delta = (event.mouseData >> 16) as u16 as i16;
                ACTIVITY
                    .wheel_delta
                    .fetch_add(u32::from(delta.unsigned_abs()), Relaxed);
            }
            _ => {}
        }
        // Buttons and the wheel count even when the cursor stays put.
        let moved = MOUSE_AT.replace(event.pt) != event.pt;
        if message != WM_MOUSEMOVE || moved {
            ACTIVITY.input(tick_ms());
        }
    }
    // SAFETY: passes the hook's own arguments on, as every hook must.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Tells the hook thread to put its hooks back in.
const WM_REINSTALL: u32 = WM_APP + 1;

struct Hooks {
    keyboard: Option<HHOOK>,
    mouse: Option<HHOOK>,
}

impl Hooks {
    fn install() -> Hooks {
        // SAFETY: the callbacks are functions of this executable, which stays loaded, and
        // this thread pumps messages for as long as the hooks are in.
        unsafe {
            Hooks {
                keyboard: SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(keyboard_hook),
                    Some(instance()),
                    0,
                )
                .ok(),
                mouse: SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), Some(instance()), 0).ok(),
            }
        }
    }

    fn installed(&self) -> bool {
        self.keyboard.is_some() && self.mouse.is_some()
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for hook in [self.keyboard.take(), self.mouse.take()]
            .into_iter()
            .flatten()
        {
            // SAFETY: the hook was set by this thread and is removed once.
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
    }
}

/// The thread that runs the input hooks.
pub struct HookThread {
    thread_id: u32,
    done: mpsc::Receiver<()>,
}

impl HookThread {
    /// Starts the thread and puts the hooks in. Fails if the hooks can't be set:
    /// without them every sample would look idle.
    pub fn start() -> Result<HookThread, String> {
        let (started_tx, started) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        thread::Builder::new()
            .name("input hooks".into())
            .spawn(move || {
                let mut msg = MSG::default();
                // SAFETY: msg is a valid MSG to fill. Peeking creates this thread's
                // message queue, so messages posted to it from now on arrive.
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                }
                let mut hooks = Hooks::install();
                // SAFETY: no preconditions.
                let id = unsafe { GetCurrentThreadId() };
                if started_tx.send((id, hooks.installed())).is_err() || !hooks.installed() {
                    return;
                }
                // A thread timer that retries while putting the hooks back in fails:
                // without them the user looks idle, nothing gets recorded, so nothing
                // gets saved, and saving is what normally triggers a reinstall. (Hooks
                // that Windows removed without telling are noticed by the main thread,
                // in `App::check_hooks`.)
                let mut retry = 0;
                // SAFETY: msg is a valid MSG to fill, messages are dispatched as usual, and
                // the timer is this thread's own.
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        let ours = msg.hwnd.is_invalid()
                            && (msg.message == WM_REINSTALL || msg.message == WM_TIMER);
                        if !ours {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                            continue;
                        }
                        if msg.message == WM_REINSTALL || !hooks.installed() {
                            drop(hooks);
                            hooks = Hooks::install();
                        }
                        if hooks.installed() && retry != 0 {
                            let _ = KillTimer(None, retry);
                            retry = 0;
                        } else if !hooks.installed() && retry == 0 {
                            retry = SetTimer(None, 0, 5000, None);
                        }
                    }
                }
                drop(hooks);
                let _ = done_tx.send(());
            })
            .map_err(|e| format!("Can't start the input hook thread: {e}"))?;
        match started.recv() {
            Ok((thread_id, true)) => Ok(HookThread { thread_id, done }),
            _ => Err("Can't set the keyboard and mouse hooks.".to_owned()),
        }
    }

    /// Puts the hooks back in, in case Windows removed them. The C++ app does this
    /// after every autosave.
    pub fn reinstall(&self) {
        // SAFETY: posting to a thread only queues a message.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_REINSTALL, WPARAM(0), LPARAM(0)) };
    }

    /// Removes the hooks and ends the thread, waiting for it up to a second.
    pub fn stop(&self) {
        // SAFETY: posting to a thread only queues a message.
        if unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok() {
            let _ = self.done.recv_timeout(Duration::from_secs(1));
        }
    }
}

#[cfg(test)]
mod pause_tests {
    use super::*;

    #[test]
    fn old_sampler_requests_do_not_consume_resumed_input() {
        let activity = Activity::new();
        let before = activity.tracking_generation();
        activity.set_tracking_paused(true, false);
        assert!(
            activity
                .take_sample_input(activity.tracking_generation())
                .is_none()
        );
        activity.set_tracking_paused(false, false);
        activity.key_events.store(14, Relaxed);
        assert!(!activity.current_away(before));
        assert!(activity.take_sample_input(before).is_none());
        assert_eq!(
            activity
                .take_sample_input(activity.tracking_generation())
                .unwrap()
                .keys(),
            7
        );
    }
}
