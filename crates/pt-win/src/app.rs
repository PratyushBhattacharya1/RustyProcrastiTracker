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

use std::sync::Arc;

use pt_core::idle_tail::IdleTail;
use pt_core::limits::{self, Watch};
use pt_core::rules::{Rule, Rules};
use pt_core::track::{self, AWAY_OTHER, AwayAction, Hit, LocalTime, SaveSchedule};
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

use crate::activity::{self, ACTIVITY, HookThread};
use crate::dialogs;
use crate::sampler::{Observation, Sampler};
use crate::util::{Config, local_now, message, tick_ms};
use crate::window::{self, CMD_STATS, TIMER_PAUSE, TIMER_SAMPLE, WM_WARN};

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
    pause: Option<Pause>,
    tracking_rules: Option<Arc<Rules>>,
    idle_tail: IdleTail<PendingSample>,
    limits: Watch,
    hooks: HookThread,
    /// The last day this run made sure there is a daily backup for.
    backed_up: Option<Date>,
    /// Messages for the user, shown once the current message is handled.
    warnings: Vec<String>,
    /// Whether the last save failed, so a failing disk warns once, not every save.
    save_failing: bool,
    /// When the hooks were last put back in because they missed input.
    hooks_reinstalled_ms: u64,
}

/// A pause is either ended by the user or has a monotonic deadline.
#[derive(Clone, Copy)]
pub enum Pause {
    Manual,
    Until(u64),
}

impl Pause {
    pub fn minutes(minutes: u32) -> Self {
        Self::Until(tick_ms().saturating_add(u64::from(minutes) * 60_000))
    }

    fn passed(self, now: u64) -> bool {
        matches!(self, Self::Until(deadline) if now >= deadline)
    }
}

struct PendingSample {
    text: String,
    at: track::LocalTime,
    hit: Hit,
}

/// How much newer than the hooks' last input the system's may be before the hooks
/// count as gone. Both see the same events, a few milliseconds apart.
const MISSED_INPUT_SLACK_MS: u64 = 2000;

impl App {
    pub fn settings(&self) -> &Settings {
        &self.db.settings
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    /// The open database file, for what the tree doesn't hold.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// The database, for the statistics window's edits. The tree records what changes,
    /// so the next autosave writes it.
    pub fn db_mut(&mut self) -> &mut Database {
        self.limits.changed();
        &mut self.db
    }

    /// Adds another database's tree to this one (C++ `mergedb`). The other one is culled
    /// first, with this database's culling setting, as the C++ app culls a database it
    /// loads to merge. Tags match by name; local preferences still apply.
    pub fn merge_in(&mut self, mut other: Database) {
        self.limits.changed();
        other.tree.cull(self.db.settings.cull_seconds);
        let first = self.db.tree.id_bound();
        self.db.merge_in(&other);
        if let Some(rules) = &self.tracking_rules {
            rules.tag_new_nodes(&mut self.db.tree, first, self.db.settings.tags.len());
        }
    }

    /// Whether `path` is one of this copy of the app's database files: the one it has
    /// open, the files SQLite keeps beside it, or the C++ app's `db.PT` in the same
    /// folder, which the first run imported. Merging one of them in would count its time
    /// twice, and writing an export over one would lose what it holds.
    pub fn is_own_database(&self, path: &Path) -> bool {
        let existing = path.canonicalize().ok();
        let parent = path.parent().and_then(|parent| parent.canonicalize().ok());
        let data_dir = self.data_dir.canonicalize().ok();
        let same_folder = parent.is_some() && parent == data_dir;
        let own = self.data_dir.join(pt_store::DB_FILE);
        let open = ["", "-journal", "-wal", "-shm"].map(|suffix| {
            let mut name = own.clone().into_os_string();
            name.push(suffix);
            PathBuf::from(name)
        });
        let imported = self.data_dir.join(pt_store::LEGACY_FILE);
        open.iter().chain([&imported]).any(|name| {
            let alias = existing.as_ref().is_some_and(|path| {
                name.canonicalize()
                    .is_ok_and(|protected| &protected == path)
            });
            alias || (same_folder && same_database_name(path, name))
        })
    }

    /// The sample timer fired: save if it is time, and ask for a sample.
    pub fn tick(&mut self) {
        let now = tick_ms();
        let was_paused = self.is_paused();
        self.resume_if_due();
        if !self.is_paused() {
            self.check_hooks(now);
        }
        let unsaved = self.store.has_unsaved(&self.db);
        if self.schedule.is_due(now, unsaved, &self.db.settings) {
            self.save();
            self.hooks.reinstall();
        }
        // Normally taken when the sampler's message arrives; this catches one whose
        // message got lost, which would otherwise stop sampling for good.
        self.take_observations();
        if !was_paused && !self.is_paused() {
            self.sampler
                .request(&self.db.settings, self.tracking_rules.as_ref());
        }
    }

    pub fn is_paused(&self) -> bool {
        self.pause.is_some()
    }

    pub fn pause_tracking(&mut self, pause: Pause) {
        self.take_observations();
        self.pause = Some(pause);
        self.reset_after_pause_change();
    }

    pub fn resume_if_due(&mut self) {
        if self.pause.is_some_and(|pause| pause.passed(tick_ms())) {
            self.resume_tracking();
        }
    }

    pub fn resume_tracking(&mut self) {
        if self.pause.take().is_some() {
            self.reset_after_pause_change();
            self.start_sample_timer();
        }
    }

    fn reset_after_pause_change(&mut self) {
        self.sampler.discard_current();
        self.idle_tail = IdleTail::default();
        let paused = self.is_paused();
        ACTIVITY.set_tracking_paused(paused, self.db.settings.discard_idle_tail);
        // SAFETY: these timers belong to the main window.
        unsafe {
            let _ = KillTimer(Some(self.window), TIMER_PAUSE);
            if let Some(Pause::Until(deadline)) = self.pause {
                let delay = deadline
                    .saturating_sub(tick_ms())
                    .clamp(1, u64::from(u32::MAX)) as u32;
                SetTimer(Some(self.window), TIMER_PAUSE, delay, None);
            }
        }
        window::show_tray_state(self.window, paused);
    }

    /// Windows removes a low-level hook whose callback is too slow, for example on a
    /// heavily loaded machine, without telling the app that set it. The user would then
    /// look idle from then on, nothing would be tracked, so nothing saved, and saving is
    /// what puts the hooks back in. So when Windows saw input more recently than the
    /// hooks did, that input counts, and the hooks go back in (at most once a minute).
    /// The C++ app has the same gap and no such check.
    fn check_hooks(&mut self, now: u64) {
        let Some(system) = activity::system_last_input_ms(now) else {
            return;
        };
        if system <= ACTIVITY.last_input_ms() + MISSED_INPUT_SLACK_MS {
            return;
        }
        ACTIVITY.input(system);
        if now.saturating_sub(self.hooks_reinstalled_ms) >= 60_000 {
            self.hooks_reinstalled_ms = now;
            self.hooks.reinstall();
        }
    }

    /// The sampler answered.
    pub fn take_observations(&mut self) {
        if self.db.settings.discard_idle_tail {
            self.resolve_idle_tail();
        }
        let mut received = false;
        while let Some(seen) = self.sampler.take() {
            received = true;
            match seen {
                Observation::Nothing => {}
                Observation::Idle => {
                    let unsaved = self.store.has_unsaved(&self.db);
                    self.schedule.idle(tick_ms(), unsaved);
                }
                Observation::Window {
                    program,
                    site,
                    title,
                    idle_seconds,
                    activity_ms,
                    input,
                    at,
                } => {
                    let hit = Hit::Sample {
                        seconds: self.sample_seconds,
                        idle_seconds,
                        input,
                    };
                    let Some(text) = self
                        .tracking_rules
                        .as_deref()
                        .and_then(|rules| track::foreground_text(rules, &program, &site, &title))
                    else {
                        continue;
                    };
                    let sample = PendingSample { text, at, hit };
                    let confirmed = if self.db.settings.discard_idle_tail && idle_seconds > 0 {
                        self.resolve_idle_tail();
                        self.idle_tail.hold(sample, activity_ms)
                    } else {
                        Some(sample)
                    };
                    if let Some(sample) = confirmed {
                        self.record_sample(sample);
                    }
                }
            }
        }
        if received && self.db.settings.discard_idle_tail {
            self.resolve_idle_tail();
            self.idle_tail.prune_old_epochs();
        }
    }

    fn record_sample(&mut self, sample: PendingSample) {
        if let Some(rules) = &self.tracking_rules {
            let day = tracking_day(sample.at, &self.db.settings);
            self.limits.start_day(&self.db, day);
            track::record_tagged(&mut self.db, rules, &sample.text, sample.at, sample.hit);
            self.check_limits(sample.hit);
        }
    }

    /// Tells the user about the daily limits that the time just recorded reached.
    fn check_limits(&mut self, hit: Hit) {
        let (Hit::Sample { seconds, .. } | Hit::Away { seconds, .. }) = hit;
        let reached = self.limits.recorded(&self.db, seconds);
        if !reached.is_empty() {
            let text = limits::announcement(&self.db, &reached);
            window::notify(self.window, "Daily limit reached", &text);
        }
    }

    fn resolve_idle_tail(&mut self) {
        let (now_ms, activity_ms, expired) = ACTIVITY.activity_snapshot();
        let confirmed =
            self.idle_tail
                .advance(now_ms, activity_ms, self.db.settings.idle_seconds, expired);
        for sample in confirmed {
            self.record_sample(sample);
        }
    }

    /// Records `seconds` of away time as `text`, now. They ended `ended_ago` seconds back.
    pub fn record_away(&mut self, text: &str, seconds: u32, ended_ago: u32) {
        let at = local_now();
        let hit = Hit::Away { seconds, ended_ago };
        let day = tracking_day(at, &self.db.settings);
        self.limits.start_day(&self.db, day);
        if let Some(rules) = &self.tracking_rules {
            track::record_tagged(&mut self.db, rules, text, at, hit);
        } else {
            track::record(&mut self.db, text, at, hit);
        }
        self.check_limits(hit);
    }

    /// Installs the rules validated by the editor, and saves so exclusions survive a restart.
    pub fn set_tracking_rules(&mut self, rules: Vec<Rule>, compiled: Rules, tag_existing: bool) {
        if tag_existing {
            let tag_count = self.db.settings.tags.len();
            compiled.tag_existing(&mut self.db.tree, tag_count);
        }
        if self.db.settings.rules != rules || tag_existing {
            self.limits.changed();
            if self.db.settings.rules != rules {
                // Resolve confirmed data under the old rules. The remaining titles
                // may be excluded by the new rules, so discard them.
                self.resolve_idle_tail();
                self.idle_tail.take();
            }
            self.db.settings.rules = rules;
            self.tracking_rules = Some(Arc::new(compiled));
            self.save();
        }
    }

    /// Removes a tag and refreshes the compiled rules with the remaining slots.
    pub fn remove_tag(&mut self, index: usize) -> bool {
        if !self.db.remove_tag(index) {
            return false;
        }
        self.tracking_rules = Rules::compile(&self.db.settings.rules).ok().map(Arc::new);
        self.limits.tag_removed(index);
        true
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
            "discard_idle_tail" if value == 0 => {
                self.resolve_idle_tail();
                ACTIVITY.set_retain_expired(false);
                for sample in self.idle_tail.take() {
                    self.record_sample(sample);
                }
                self.idle_tail = IdleTail::default();
            }
            "discard_idle_tail" => ACTIVITY.set_retain_expired(true),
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

    /// Saves whatever changed (an autosave, or at logoff). If that fails, warns once,
    /// keeps what it has, and tries again at the next autosave.
    pub fn save(&mut self) {
        match self.try_save() {
            Ok(()) => self.save_failing = false,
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

    /// Saves whatever changed. Before the first save of each day, copies the database
    /// as last saved to that day's backup. The C++ app makes that copy on the first save
    /// of every run, so a restart costs it a copy of the whole database; here a backup
    /// already made that day is kept.
    fn try_save(&mut self) -> Result<(), pt_store::Error> {
        if self.db.settings.discard_idle_tail {
            self.resolve_idle_tail();
        }
        self.schedule.saved(tick_ms());
        if !self.store.has_unsaved(&self.db) {
            return Ok(());
        }
        let today = local_now().date;
        if self.backed_up != Some(today) {
            // A failed backup isn't worth bothering the user about; the C++ app doesn't
            // either. Try again tomorrow.
            self.backed_up = Some(today);
            let path = backup::daily_backup_path(&self.data_dir, today);
            if !path.try_exists().unwrap_or(false) {
                let _ = backup::write_daily_backup(&self.store, &self.data_dir, today);
            }
        }
        self.store.save(&mut self.db).map(drop)
    }

    /// Queues a message box, which shows once nothing is borrowed.
    pub fn warn(&mut self, text: String) {
        self.warnings.push(text);
        // SAFETY: posting only queues a message for our own window.
        let _ = unsafe { PostMessageW(Some(self.window), WM_WARN, WPARAM(0), LPARAM(0)) };
    }

    /// Saves for the last time, and says so if that fails: the window is gone by now, so
    /// warnings can't wait for a message, and what wasn't saved is lost.
    fn shutdown(mut self) -> ExitCode {
        // SAFETY: our own timer.
        let _ = unsafe { KillTimer(Some(self.window), TIMER_SAMPLE) };
        self.hooks.stop();
        let saved = self.try_save();
        window::remove_tray_icon(self.window);
        for text in std::mem::take(&mut self.warnings) {
            message(None, &text, MB_ICONWARNING | MB_OK);
        }
        // Dropping the sampler ends its thread once it finishes what it is doing.
        match saved {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => fail(&format!(
                "ProcrastiTracker couldn't save its database in {} before exiting: {e}\n\n\
                 What it tracked since the last save is lost.",
                self.data_dir.display()
            )),
        }
    }
}

/// Input resumed after `seconds` without any: record it as away time, ask what it was,
/// or ignore it, as the settings say.
pub fn away(window: HWND, seconds: u32) {
    let ask = with(|app| {
        if app.is_paused() {
            return false;
        }
        match track::away_action(&app.db.settings, seconds) {
            AwayAction::RecordOther => {
                app.record_away(AWAY_OTHER, seconds, 0);
                false
            }
            AwayAction::Ask => true,
            AwayAction::Ignore => false,
        }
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

fn same_database_name(candidate: &Path, reserved: &Path) -> bool {
    candidate
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            reserved
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|reserved| {
                    name.trim_end_matches([' ', '.'])
                        .eq_ignore_ascii_case(reserved)
                })
        })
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
    let Some(Opened { store, db, .. }) = open_database(&config.data_dir) else {
        return abandon(None);
    };
    ACTIVITY.start(
        window,
        db.settings.idle_seconds,
        db.settings.discard_idle_tail,
    );
    let hooks = match HookThread::start() {
        Ok(hooks) => hooks,
        Err(e) => return abandon(Some(&e)),
    };
    let sampler = match Sampler::start(window) {
        Ok(sampler) => sampler,
        Err(e) => return abandon(Some(&e)),
    };
    let tracking_rules = match Rules::compile(&db.settings.rules) {
        Ok(rules) => Some(Arc::new(rules)),
        Err(error) => {
            message(
                Some(window),
                &format!("Foreground tracking is paused until the rules are corrected.\n\n{error}"),
                MB_ICONERROR | MB_OK,
            );
            None
        }
    };
    let limits = Watch::new(&db, today(&db.settings));
    let mut app = App {
        window,
        data_dir: config.data_dir,
        store,
        db,
        schedule: SaveSchedule::new(tick_ms()),
        sample_seconds: 0,
        sampler,
        pause: None,
        tracking_rules,
        idle_tail: IdleTail::default(),
        limits,
        hooks,
        backed_up: None,
        warnings: Vec::new(),
        save_failing: false,
        hooks_reinstalled_ms: 0,
    };
    app.start_sample_timer();
    APP.with(|cell| *cell.borrow_mut() = Some(app));

    window::run_loop();

    match APP.with(|cell| cell.borrow_mut().take()) {
        Some(app) => app.shutdown(),
        None => ExitCode::SUCCESS,
    }
}

/// The day that time recorded at `at` counts for.
fn tracking_day(at: LocalTime, settings: &Settings) -> Date {
    at.in_day_starting_at(settings.day_start_hour).date
}

/// The tracking day it is now.
pub fn today(settings: &Settings) -> Date {
    tracking_day(local_now(), settings)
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
            pt_store::Error::OrphanedLog(_) => {
                "\n\nIt may hold your latest changes. Move it out of that folder to start \
                 again from db.PT, or with an empty database."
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

#[cfg(test)]
mod tests {
    use super::{Path, Pause, same_database_name};

    #[test]
    fn reserved_database_names_match_before_the_file_exists() {
        let reserved = Path::new("db.sqlite-wal");
        assert!(same_database_name(Path::new("DB.SQLITE-WAL"), reserved));
        assert!(same_database_name(Path::new("db.sqlite-wal."), reserved));
        assert!(!same_database_name(Path::new("db.sqlite.csv"), reserved));
    }

    #[test]
    fn timed_pauses_end_at_the_deadline_and_manual_pauses_remain() {
        assert!(!Pause::Until(100).passed(99));
        assert!(Pause::Until(100).passed(100));
        assert!(!Pause::Manual.passed(u64::MAX));
    }
}
