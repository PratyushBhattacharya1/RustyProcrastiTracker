//! The app's state on the main thread: startup, sampling, away time, settings, saving
//! and shutdown.
//!
//! The state lives in a thread-local cell that window and dialog procedures borrow for
//! the length of one message ([`with`]). Nothing that runs a message loop (dialogs,
//! menus, message boxes) runs while it is borrowed; a message that arrives while it is
//! (there should be none) is skipped rather than allowed to panic.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pt_core::track::{self, AWAY_OTHER, AwayAction, Hit, SaveSchedule};
use pt_core::{Database, Date, Settings};
use pt_store::{Opened, Store, backup, open_or_import};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, FindWindowW, IDYES, KillTimer, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_YESNO,
    PostMessageW, SendMessageW, SetTimer, WM_COMMAND,
};
use windows::core::{HSTRING, PCWSTR};

use crate::activity::{ACTIVITY, HookThread};
use crate::dialogs;
use crate::sampler::{Observation, Sampler};
use crate::util::{Config, local_now, message, tick_ms};
use crate::window::{self, CMD_STATS, TIMER_SAMPLE, WM_WARN};

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app, unless it isn't running (before startup finished or after
/// shutdown began) or is busy with another message.
pub fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|app| {
        let mut app = app.try_borrow_mut().ok()?;
        Some(f(app.as_mut()?))
    })
}

pub struct App {
    window: HWND,
    data_dir: PathBuf,
    store: Store,
    db: Database,
    schedule: SaveSchedule,
    /// The sample timer's interval, which each sample counts for.
    sample_seconds: u32,
    sampler: Sampler,
    hooks: HookThread,
    /// The last day this run made sure there is a daily backup for.
    backed_up: Option<Date>,
    /// Messages for the user, shown once the current message is handled.
    warnings: Vec<String>,
    /// Whether the last save failed, so a failing disk warns once, not every save.
    save_failing: bool,
}

impl App {
    pub fn settings(&self) -> &Settings {
        &self.db.settings
    }

    /// The sample timer fired: save if it is time, and ask for a sample.
    pub fn tick(&mut self) {
        let unsaved = self.store.has_unsaved(&self.db);
        if self.schedule.is_due(tick_ms(), unsaved, &self.db.settings) {
            self.save();
            self.hooks.reinstall();
        }
        self.sampler.request(&self.db.settings);
    }

    /// The sampler answered.
    pub fn take_observations(&mut self) {
        while let Some(seen) = self.sampler.take() {
            match seen {
                Observation::Nothing => {}
                Observation::Idle => {
                    let unsaved = self.store.has_unsaved(&self.db);
                    self.schedule.idle(tick_ms(), unsaved);
                }
                Observation::Window {
                    text,
                    idle_seconds,
                    at,
                } => {
                    let hit = Hit::Sample {
                        seconds: self.sample_seconds,
                        idle_seconds,
                        input: ACTIVITY.take_input(),
                    };
                    track::record(&mut self.db, &text, at, hit);
                }
            }
        }
    }

    /// Records `seconds` of away time as `text`, now.
    pub fn record_away(&mut self, text: &str, seconds: u32) {
        track::record(&mut self.db, text, local_now(), Hit::Away { seconds });
    }

    /// Changes a setting from the settings dialog, keeping it in range, and applies it.
    pub fn change_setting(&mut self, name: &str, value: u32) {
        let Some((low, high)) = Settings::range(name) else {
            return;
        };
        let value = value.clamp(low, high);
        let current = self.db.settings.values().into_iter().find(|v| v.0 == name);
        if current.is_none_or(|(_, v)| v == value) {
            return;
        }
        self.db.settings.set_value(name, value);
        match name {
            "sample_seconds" => self.start_sample_timer(),
            "idle_seconds" => ACTIVITY.set_idle_seconds(value),
            _ => {}
        }
    }

    /// (Re)starts the sample timer at the sample setting. The C++ app only reads the
    /// setting at startup.
    fn start_sample_timer(&mut self) {
        self.sample_seconds = self.db.settings.sample_seconds;
        // SAFETY: a timer on our own window; setting it again replaces it.
        unsafe {
            SetTimer(
                Some(self.window),
                TIMER_SAMPLE,
                self.sample_seconds * 1000,
                None,
            )
        };
    }

    /// Saves whatever changed. Before the first save of each day, copies the database
    /// as last saved to that day's backup. The C++ app makes that copy on the first save
    /// of every run, so a restart costs it a copy of the whole database; here a backup
    /// already made that day is kept.
    pub fn save(&mut self) {
        if self.store.has_unsaved(&self.db) {
            let today = local_now().date;
            if self.backed_up != Some(today) {
                // A failed backup isn't worth bothering the user about; the C++ app
                // doesn't either. Try again tomorrow.
                self.backed_up = Some(today);
                let path = backup::daily_backup_path(&self.data_dir, today);
                if !path.try_exists().unwrap_or(false) {
                    let _ = backup::write_daily_backup(&self.store, &self.data_dir, today);
                }
            }
            match self.store.save(&mut self.db) {
                Ok(_) => self.save_failing = false,
                Err(e) => {
                    if !self.save_failing {
                        self.warn(format!(
                            "ProcrastiTracker can't save its database in {}: {e}\n\n\
                             It keeps what it tracked and tries again at the next autosave.",
                            self.data_dir.display()
                        ));
                    }
                    self.save_failing = true;
                }
            }
        }
        self.schedule.saved(tick_ms());
    }

    fn warn(&mut self, text: String) {
        self.warnings.push(text);
        // SAFETY: posting only queues a message for our own window.
        let _ = unsafe { PostMessageW(Some(self.window), WM_WARN, WPARAM(0), LPARAM(0)) };
    }

    fn shutdown(mut self) {
        // SAFETY: our own timer.
        let _ = unsafe { KillTimer(Some(self.window), TIMER_SAMPLE) };
        self.hooks.stop();
        self.save();
        window::remove_tray_icon(self.window);
        // Dropping the sampler ends its thread once it finishes what it is doing.
    }
}

/// Input resumed after `seconds` without any: record it as away time, ask what it was,
/// or ignore it, as the settings say.
pub fn away(window: HWND, seconds: u32) {
    let ask = with(|app| match track::away_action(&app.db.settings, seconds) {
        AwayAction::RecordOther => {
            app.record_away(AWAY_OTHER, seconds);
            false
        }
        AwayAction::Ask => true,
        AwayAction::Ignore => false,
    });
    if ask == Some(true) {
        dialogs::ask_away(window, seconds);
    }
}

/// Shows the warnings that piled up, one message box at a time.
pub fn show_warnings(window: HWND) {
    while let Some(text) =
        with(|app| (!app.warnings.is_empty()).then(|| app.warnings.remove(0))).flatten()
    {
        message(Some(window), &text, MB_ICONWARNING | MB_OK);
    }
}

/// Starts the app, runs it until it exits, and saves.
pub fn run() -> ExitCode {
    std::panic::set_hook(Box::new(|info| {
        let text = format!("ProcrastiTracker stopped because of a bug:\n\n{info}");
        message(None, &text, MB_ICONERROR | MB_OK);
    }));
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(e) => return fail(&e),
    };
    let class = HSTRING::from(&config.window_class);
    // Already running (or the C++ app is): show its statistics, as the C++ app does.
    // SAFETY: the class name outlives the call.
    if let Ok(running) = unsafe { FindWindowW(&class, PCWSTR::null()) } {
        // SAFETY: a plain message to another window.
        unsafe {
            SendMessageW(
                running,
                WM_COMMAND,
                Some(WPARAM(usize::from(CMD_STATS))),
                Some(LPARAM(0)),
            )
        };
        return ExitCode::SUCCESS;
    }
    // Two copies started at once both find no window; only one gets past this.
    let Some(_only_copy) = OnlyCopy::claim(&config.window_class) else {
        return ExitCode::SUCCESS;
    };

    let window = match window::create(&config.window_class) {
        Ok(window) => window,
        Err(e) => return fail(&e),
    };
    window::show_tray_icon(window);
    let abandon = |text: Option<&str>| {
        window::remove_tray_icon(window);
        // SAFETY: our own window.
        let _ = unsafe { DestroyWindow(window) };
        text.map_or(ExitCode::FAILURE, fail)
    };

    // The benchmark harness expects the database loaded before the message loop runs.
    let Some(Opened { store, mut db, .. }) = open_database(&config.data_dir) else {
        return abandon(None);
    };
    db.settings.clamp_to_ranges();
    ACTIVITY.start(window, db.settings.idle_seconds);
    let hooks = match HookThread::start() {
        Ok(hooks) => hooks,
        Err(e) => return abandon(Some(&e)),
    };
    let sampler = match Sampler::start(window) {
        Ok(sampler) => sampler,
        Err(e) => return abandon(Some(&e)),
    };
    let mut app = App {
        window,
        data_dir: config.data_dir,
        store,
        db,
        schedule: SaveSchedule::new(tick_ms()),
        sample_seconds: 0,
        sampler,
        hooks,
        backed_up: None,
        warnings: Vec::new(),
        save_failing: false,
    };
    app.start_sample_timer();
    APP.with(|cell| *cell.borrow_mut() = Some(app));

    window::run_loop();

    if let Some(app) = APP.with(|cell| cell.borrow_mut().take()) {
        app.shutdown();
    }
    ExitCode::SUCCESS
}

fn fail(text: &str) -> ExitCode {
    message(None, text, MB_ICONERROR | MB_OK);
    ExitCode::FAILURE
}

/// Opens the database (see [`open_or_import`]). If it is damaged and there is a daily
/// backup, offers to restore that, as the C++ app does; otherwise explains and gives
/// up.
fn open_database(dir: &Path) -> Option<Opened> {
    let mut restored = false;
    loop {
        let error = match open_or_import(dir) {
            Ok(opened) => return Some(opened),
            Err(error) => error,
        };
        if error.is_damage()
            && !restored
            && let Ok(Some((date, backup))) = backup::latest_backup(dir)
        {
            let (y, m, d) = date.ymd();
            let question = format!(
                "ProcrastiTracker can't open its database in {}: {error}\n\n\
                 Restore the backup from {y:04}-{m:02}-{d:02}? The damaged database is \
                 kept, renamed to db_DAMAGED.",
                dir.display()
            );
            if message(None, &question, MB_YESNO | MB_ICONWARNING) != IDYES {
                return None;
            }
            if let Err(e) = backup::restore_backup(dir, &backup) {
                let text = format!("Restoring the backup failed: {e}");
                message(None, &text, MB_ICONERROR | MB_OK);
                return None;
            }
            restored = true;
            continue;
        }
        let advice = match error {
            pt_store::Error::Legacy(_) => {
                "\n\nMove db.PT out of that folder to start with an empty database."
            }
            _ => "",
        };
        let text = format!(
            "ProcrastiTracker can't open its database in {}: {error}{advice}",
            dir.display()
        );
        message(None, &text, MB_ICONERROR | MB_OK);
        return None;
    }
}

/// A named mutex that only one copy of the app (per window class) can hold.
struct OnlyCopy(HANDLE);

impl OnlyCopy {
    fn claim(window_class: &str) -> Option<OnlyCopy> {
        let name = format!(
            "Local\\ProcrastiTracker-{}",
            window_class.replace('\\', "_")
        );
        // SAFETY: the name outlives the call; the handle is closed on drop.
        unsafe {
            let handle = CreateMutexW(None, false, &HSTRING::from(name)).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return None;
            }
            Some(OnlyCopy(handle))
        }
    }
}

impl Drop for OnlyCopy {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateMutexW and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}
