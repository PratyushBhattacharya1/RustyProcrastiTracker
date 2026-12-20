//! Thin safe wrappers over the Win32 calls the harness needs.

use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::time::Duration;

use pt_legacy::DayStamp;
use windows_sys::Win32::Foundation::{FILETIME, HANDLE, HWND, LPARAM, SYSTEMTIME, WAIT_OBJECT_0};
use windows_sys::Win32::Graphics::Gdi::GetUpdateRect;
use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, WaitForInputIdle, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, FindWindowW, GetWindowTextW, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, PostMessageW, SMTO_NORMAL, SendMessageTimeoutW,
};
use windows_sys::core::BOOL;

use crate::report::Machine;

pub type Hwnd = HWND;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn millis(d: Duration) -> u32 {
    u32::try_from(d.as_millis()).unwrap_or(u32::MAX - 1)
}

/// The first top-level window with this class, if any.
pub fn find_window(class: &str) -> Option<Hwnd> {
    let class = wide(class);
    // SAFETY: `class` is NUL-terminated UTF-16 and outlives the call; a null window name
    // means "any".
    let h = unsafe { FindWindowW(class.as_ptr(), null()) };
    (!h.is_null()).then_some(h)
}

pub fn window_pid(h: Hwnd) -> u32 {
    let mut pid = 0;
    // SAFETY: `pid` is a valid out pointer; an invalid `h` just yields 0.
    unsafe { GetWindowThreadProcessId(h, &mut pid) };
    pid
}

unsafe extern "system" fn collect_window(h: HWND, list: LPARAM) -> BOOL {
    // SAFETY: `list` is the `&mut Vec<HWND>` handed to EnumWindows/EnumChildWindows by
    // the functions below, which outlives the enumeration.
    let list = unsafe { &mut *(list as *mut Vec<HWND>) };
    list.push(h);
    1
}

/// Visible top-level windows that belong to a process.
pub fn visible_windows_of(pid: u32) -> Vec<Hwnd> {
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback only pushes into `all`, which lives across the call.
    unsafe { EnumWindows(Some(collect_window), &mut all as *mut Vec<HWND> as LPARAM) };
    all.into_iter()
        .filter(|&h| window_pid(h) == pid && is_visible(h))
        .collect()
}

/// All descendants of a window.
pub fn child_windows(parent: Hwnd) -> Vec<Hwnd> {
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: as in `visible_windows_of`.
    unsafe {
        EnumChildWindows(
            parent,
            Some(collect_window),
            &mut all as *mut Vec<HWND> as LPARAM,
        )
    };
    all
}

pub fn is_window(h: Hwnd) -> bool {
    // SAFETY: IsWindow accepts any value.
    unsafe { IsWindow(h) != 0 }
}

pub fn is_visible(h: Hwnd) -> bool {
    // SAFETY: IsWindowVisible accepts any value.
    unsafe { IsWindowVisible(h) != 0 }
}

pub fn window_text(h: Hwnd) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: the buffer length passed matches the buffer.
    let n = unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Sends a message and waits for the window's thread to handle it. `None` on timeout
/// or if the window is gone.
///
/// Deliberately not `SMTO_ABORTIFHUNG`: that gives up at once on a thread that hasn't
/// pumped messages for 5 seconds, and a slow but healthy operation (the C++ app takes
/// about 10 s to close its statistics window on a big database) looks exactly like that.
pub fn send(h: Hwnd, msg: u32, wparam: usize, lparam: isize, timeout: Duration) -> Option<usize> {
    let mut result = 0usize;
    // SAFETY: plain values only; `result` is a valid out pointer.
    let ok = unsafe {
        SendMessageTimeoutW(
            h,
            msg,
            wparam,
            lparam,
            SMTO_NORMAL,
            millis(timeout),
            &mut result,
        )
    };
    (ok != 0).then_some(result)
}

pub fn post(h: Hwnd, msg: u32, wparam: usize, lparam: isize) -> bool {
    // SAFETY: plain values only.
    unsafe { PostMessageW(h, msg, wparam, lparam) != 0 }
}

/// True while part of the window still waits to be painted.
pub fn has_pending_paint(h: Hwnd) -> bool {
    // SAFETY: a null rect asks only whether the update region is empty.
    unsafe { GetUpdateRect(h, null_mut(), 0) != 0 }
}

/// Waits until a GUI process first waits for input with nothing queued (for an app
/// that loads before its message loop, that's when loading is done).
pub fn wait_for_input_idle(process: HANDLE, timeout: Duration) -> Result<(), String> {
    // SAFETY: `process` is a live process handle owned by the caller.
    match unsafe { WaitForInputIdle(process, millis(timeout)) } {
        0 => Ok(()),
        258 => Err(format!("the app didn't become idle within {timeout:?}")),
        _ => Err("WaitForInputIdle failed (not a GUI app, or it exited)".into()),
    }
}

pub fn wait_for_exit(process: HANDLE, timeout: Duration) -> bool {
    // SAFETY: `process` is a live process handle owned by the caller.
    unsafe { WaitForSingleObject(process, millis(timeout)) == WAIT_OBJECT_0 }
}

/// User plus kernel time the process has used so far.
pub fn cpu_time(process: HANDLE) -> Duration {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: all four out pointers are valid FILETIMEs.
    let ok = unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) };
    if ok == 0 {
        return Duration::ZERO;
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}

/// Process memory, in bytes.
#[derive(Clone, Copy, Debug, Default)]
pub struct Memory {
    pub working_set: u64,
    pub peak_working_set: u64,
    /// Private committed memory.
    pub private: u64,
    pub peak_private: u64,
}

pub fn memory(process: HANDLE) -> Memory {
    // SAFETY: an all-zero PROCESS_MEMORY_COUNTERS_EX is a valid value.
    let mut c: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
    c.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: the EX struct starts with PROCESS_MEMORY_COUNTERS and `cb` says how big it
    // really is, which is how the API is meant to be called.
    let ok = unsafe {
        GetProcessMemoryInfo(
            process,
            &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
            c.cb,
        )
    };
    if ok == 0 {
        return Memory::default();
    }
    Memory {
        working_set: c.WorkingSetSize as u64,
        peak_working_set: c.PeakWorkingSetSize as u64,
        private: c.PrivateUsage as u64,
        peak_private: c.PeakPagefileUsage as u64,
    }
}

fn local_time() -> SYSTEMTIME {
    // SAFETY: an all-zero SYSTEMTIME is valid and GetLocalTime fills it in.
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: `st` is a valid out pointer.
    unsafe { GetLocalTime(&mut st) };
    st
}

fn day_of(st: &SYSTEMTIME) -> DayStamp {
    DayStamp::from_ymd(
        i32::from(st.wYear),
        u32::from(st.wMonth),
        u32::from(st.wDay),
    )
    .expect("the clock is between 2000 and 2127")
}

/// Today in local time.
pub fn local_today() -> DayStamp {
    day_of(&local_time())
}

/// The day the C++ app files a sample taken now under: local time moved back by its
/// day-start preference (in hours), as `addtodatabase()` does.
pub fn local_sample_day(day_start_hours: i32) -> DayStamp {
    let st = local_time();
    let today = day_of(&st);
    let minutes =
        i64::from(st.wHour) * 60 + i64::from(st.wMinute) - i64::from(day_start_hours) * 60;
    today.add_days(minutes.div_euclid(24 * 60)).unwrap_or(today)
}

pub fn machine() -> Machine {
    const CPU_KEY: &str = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
    const OS_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    // SAFETY: an all-zero MEMORYSTATUSEX with dwLength set is what the API expects.
    let mut mem: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    mem.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `mem` is a valid, sized out pointer.
    let ram = if unsafe { GlobalMemoryStatusEx(&mut mem) } != 0 {
        mem.ullTotalPhys
    } else {
        0
    };
    let build = registry_string(OS_KEY, "CurrentBuild").unwrap_or_default();
    let ubr = registry_dword(OS_KEY, "UBR")
        .map(|u| format!(".{u}"))
        .unwrap_or_default();
    Machine {
        cpu: registry_string(CPU_KEY, "ProcessorNameString")
            .unwrap_or_default()
            .trim()
            .to_string(),
        logical_cores: std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(0),
        ram_gib: (ram as f64 / (1u64 << 30) as f64 * 10.0).round() / 10.0,
        windows_build: format!("{build}{ubr}"),
        windows_version: registry_string(OS_KEY, "DisplayVersion").unwrap_or_default(),
    }
}

fn registry_string(key: &str, value: &str) -> Option<String> {
    let (key, value) = (wide(key), wide(value));
    let mut bytes = 0u32;
    // SAFETY: a null data pointer asks for the size only; strings are NUL-terminated.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut bytes,
        )
    };
    if status != 0 || bytes == 0 {
        return None;
    }
    let mut buf = vec![0u16; bytes as usize / 2 + 1];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: `buf` holds `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn registry_dword(key: &str, value: &str) -> Option<u32> {
    let (key, value) = (wide(key), wide(value));
    let mut data = 0u32;
    let mut bytes = 4u32;
    // SAFETY: `data` holds the 4 bytes promised in `bytes`.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut data as *mut u32).cast(),
            &mut bytes,
        )
    };
    (status == 0).then_some(data)
}
