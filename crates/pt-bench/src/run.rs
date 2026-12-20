//! Drives one app instance through a benchmark run, from launch to exit.

use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDCANCEL, WM_COMMAND, WM_NULL, WM_QUERYENDSESSION,
};

use crate::report::RunMetrics;
use crate::win::{self, Hwnd};

/// Tray menu command ids, the multi-character constants the C++ app uses
/// (`'ST'` is `('S' << 8) | 'T'`).
const CMD_STATS: usize = 0x5354;
const CMD_EXIT: usize = 0x4558;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(120);
const STEP_TIMEOUT: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(1);

pub struct RunConfig<'a> {
    pub exe: &'a Path,
    /// Given to the app as PT_DATA_DIR: where it finds its database.
    pub data_dir: PathBuf,
    /// Given to the app as PT_WINDOW_CLASS: its single-instance window class.
    pub window_class: &'a str,
    /// The file in `data_dir` the app saves, whose size is reported after saving.
    pub data_file: &'a str,
    pub idle: Duration,
    pub stats_window: bool,
}

/// Kills the app if a run ends early, so no stray instance keeps its tray icon.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// Launches the app on its data folder and measures, in order:
///
/// 1. startup: launch until it is idle and its main window answers;
/// 2. memory once ready, and CPU and memory over an idle stretch (sampling keeps running);
/// 3. the statistics window: open until it answers and has painted, then closing it;
/// 4. saving, triggered the way logoff does it (`WM_QUERYENDSESSION`);
/// 5. exiting through the tray menu's Exit command (which saves once more).
pub fn run_once(cfg: &RunConfig) -> Result<RunMetrics, String> {
    // The C++ baseline reads PT_DATA_DIR as an ANSI string into a MAX_PATH buffer and
    // appends file names of up to 23 characters (db_BACKUP_YYYY_MM_DD.PT) to it. UTF-8
    // takes at least as many bytes as any ANSI code page, so this errs on the safe side.
    const MAX_DATA_DIR: usize = 260 - 1 - 1 - 23; // MAX_PATH less the NUL, a '\' and that name
    let dir_len = cfg.data_dir.to_string_lossy().len();
    if dir_len > MAX_DATA_DIR {
        return Err(format!(
            "the data folder {} is {dir_len} bytes long, more than the {MAX_DATA_DIR} the app can \
             use: pick a shorter --work-dir or --label",
            cfg.data_dir.display()
        ));
    }
    if let Some(h) = win::find_window(cfg.window_class) {
        return Err(format!(
            "a window of class {} is already open (pid {}): is an earlier benchmark instance still running?",
            cfg.window_class,
            win::window_pid(h)
        ));
    }
    let started = Instant::now();
    let child = Command::new(cfg.exe)
        .env("PT_DATA_DIR", &cfg.data_dir)
        .env("PT_WINDOW_CLASS", cfg.window_class)
        .current_dir(&cfg.data_dir)
        .spawn()
        .map_err(|e| format!("starting {}: {e}", cfg.exe.display()))?;
    let mut app = Running(child);
    let process = app.0.as_raw_handle();
    let pid = app.0.id();
    let mut m = RunMetrics::default();

    // 1. Startup, in phases: the main window appears, the process first waits for input,
    // the main window answers.
    let main = wait_for(STARTUP_TIMEOUT, || {
        win::find_window(cfg.window_class).filter(|&h| win::window_pid(h) == pid)
    })
    .ok_or("the app never created its main window")?;
    m.startup_window_ms = ms(started.elapsed());
    win::wait_for_input_idle(process, STARTUP_TIMEOUT)?;
    m.startup_idle_ms = ms(started.elapsed());
    win::send(main, WM_NULL, 0, 0, STARTUP_TIMEOUT).ok_or("the main window doesn't answer")?;
    m.startup_ms = ms(started.elapsed());
    m.startup_cpu_ms = ms(win::cpu_time(process));
    if let Some(&dialog) = win::visible_windows_of(pid).first() {
        return Err(format!(
            "the app showed a window at startup: {:?}",
            win::window_text(dialog)
        ));
    }
    let ready = win::memory(process);
    m.ready_working_set_kib = ready.working_set / 1024;
    m.ready_private_kib = ready.private / 1024;

    // 2. Idle.
    let cpu_before = win::cpu_time(process);
    sleep(cfg.idle);
    let idle_cpu = win::cpu_time(process).saturating_sub(cpu_before);
    m.idle_cpu_ms = ms(idle_cpu);
    m.idle_cpu_percent = idle_cpu.as_secs_f64() / cfg.idle.as_secs_f64() * 100.0;
    let idle = win::memory(process);
    m.idle_working_set_kib = idle.working_set / 1024;
    m.idle_private_kib = idle.private / 1024;

    // 3. Statistics window.
    if cfg.stats_window {
        let asked = Instant::now();
        if !win::post(main, WM_COMMAND, CMD_STATS, 0) {
            return Err("couldn't ask for the statistics window".into());
        }
        let stats = wait_for(STEP_TIMEOUT, || {
            win::visible_windows_of(pid)
                .into_iter()
                .find(|&h| h != main)
        })
        .ok_or("the statistics window never appeared")?;
        win::send(stats, WM_NULL, 0, 0, STEP_TIMEOUT)
            .ok_or("the statistics window doesn't answer")?;
        m.stats_open_ms = Some(ms(asked.elapsed()));
        let painted = wait_for(STEP_TIMEOUT, || all_painted(stats).then_some(()));
        m.stats_painted_ms = painted.map(|()| ms(asked.elapsed()));
        let open = win::memory(process);
        m.stats_working_set_kib = Some(open.working_set / 1024);
        m.stats_private_kib = Some(open.private / 1024);

        let closing = Instant::now();
        win::post(stats, WM_COMMAND, IDCANCEL as usize, 0);
        wait_for(STEP_TIMEOUT, || (!win::is_window(stats)).then_some(()))
            .ok_or("the statistics window didn't close")?;
        win::send(main, WM_NULL, 0, 0, STEP_TIMEOUT)
            .ok_or("the app hangs after closing statistics")?;
        m.stats_close_ms = Some(ms(closing.elapsed()));
    }

    // 4. Save.
    let saving = Instant::now();
    win::send(main, WM_QUERYENDSESSION, 0, 0, STEP_TIMEOUT).ok_or("saving timed out")?;
    m.save_ms = ms(saving.elapsed());
    m.saved_kib = std::fs::metadata(cfg.data_dir.join(cfg.data_file))
        .map(|f| f.len() / 1024)
        .unwrap_or(0);

    // 5. Exit.
    let before_exit = win::memory(process);
    m.peak_working_set_kib = before_exit.peak_working_set / 1024;
    m.peak_private_kib = before_exit.peak_private / 1024;
    m.total_cpu_ms = ms(win::cpu_time(process));
    let exiting = Instant::now();
    win::post(main, WM_COMMAND, CMD_EXIT, 0);
    if !win::wait_for_exit(process, STEP_TIMEOUT) {
        return Err("the app didn't exit".into());
    }
    m.exit_ms = ms(exiting.elapsed());
    let status = app.0.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("the app exited with {status}"));
    }
    Ok(m)
}

/// True once neither the window nor any of its descendants waits to be painted.
fn all_painted(window: Hwnd) -> bool {
    !win::has_pending_paint(window)
        && win::child_windows(window)
            .into_iter()
            .all(|c| !win::has_pending_paint(c))
}

fn wait_for<T>(timeout: Duration, mut check: impl FnMut() -> Option<T>) -> Option<T> {
    let until = Instant::now() + timeout;
    loop {
        if let Some(v) = check() {
            return Some(v);
        }
        if Instant::now() > until {
            return None;
        }
        sleep(POLL);
    }
}

fn ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 1e5).round() / 100.0
}
