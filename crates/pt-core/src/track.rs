//! How the tracker turns what it observes into tree data.
//!
//! Every few seconds (the sample setting) the tracker looks at the foreground window
//! and at how long ago the last input was. Unless the user is idle ([`is_idle`]), it
//! builds a sample such as `"chrome - github.com - Pull requests"` ([`sample_text`])
//! and [`record`]s it. When input resumes after a long pause, [`away_action`] decides
//! whether that stretch is recorded as away time. [`SaveSchedule`] decides when to save.
//!
//! This follows the C++ app (upstream commit 6400c8f): `timerfunc` in
//! `src/timercallback.h`, `addtodatabase` in `src/nodedb.h`, `daydata::hit` in
//! `src/day.h`, `CheckAway` and `TrackAwayTime` in `src/away.h`, and `inputhookstats`
//! in `src/IdleTracker.cpp`. Nothing here reads a clock or a window: the platform layer
//! does that and passes in what it saw.

use crate::intervals::WallSeconds;
use crate::split::split_sample;
use crate::{Database, Date, Day, Interval, NodeId, Settings, Span};

const MINUTES_PER_DAY: i32 = 24 * 60;

/// A local wall-clock time, to the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub date: Date,
    /// Minutes after midnight, 0 to 1439.
    pub minute: u16,
    /// Seconds into the minute, 0 to 59.
    pub second: u8,
}

impl LocalTime {
    /// `hour`:`minute` on `date`, if that is a time of day.
    pub fn new(date: Date, hour: u32, minute: u32) -> Option<LocalTime> {
        (hour < 24 && minute < 60).then(|| LocalTime {
            date,
            minute: (hour * 60 + minute) as u16,
            second: 0,
        })
    }

    /// The same time, `second` seconds into the minute.
    pub fn with_second(self, second: u32) -> LocalTime {
        LocalTime {
            second: second.min(59) as u8,
            ..self
        }
    }

    /// The time as intervals keep it.
    pub fn wall_seconds(self) -> WallSeconds {
        i64::from(self.date.days_since_epoch()) * 86_400
            + i64::from(self.minute) * 60
            + i64::from(self.second)
    }

    /// The same moment counted in days that start `day_start_hour` hours after
    /// midnight, as the C++ app records it: with days starting at 4:00, 3:30 belongs to
    /// the day before, at minute 23:30, and 4:15 becomes minute 0:15.
    pub fn in_day_starting_at(self, day_start_hour: u32) -> LocalTime {
        let minute = i32::from(self.minute) - day_start_hour.min(23) as i32 * 60;
        if minute >= 0 {
            return LocalTime {
                minute: minute as u16,
                ..self
            };
        }
        match self.date.add_days(-1) {
            Some(date) => LocalTime {
                date,
                minute: (minute + MINUTES_PER_DAY) as u16,
                ..self
            },
            // 0001-01-01 has no day before it.
            None => LocalTime {
                minute: 0,
                second: 0,
                ..self
            },
        }
    }
}

/// Input the hooks counted since the last recorded sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RawInput {
    /// Keyboard events: every key down and key up, auto-repeats included.
    pub key_events: u32,
    pub left_clicks: u32,
    pub right_clicks: u32,
    /// Vertical wheel movement in the units Windows reports, 120 to a notch.
    pub wheel_delta: u32,
}

impl RawInput {
    /// Key presses: half the events, rounded up, since a press is a down and an up.
    pub fn keys(self) -> u32 {
        self.key_events.div_ceil(2)
    }

    /// Wheel notches, rounded up.
    pub fn wheel_notches(self) -> u32 {
        self.wheel_delta.div_ceil(120)
    }
}

/// What one call to [`record`] adds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// A sample of the foreground window. It counts for `seconds` (the sample
    /// interval), was taken `idle_seconds` after the last input, and carries the input
    /// since the last recorded sample.
    Sample {
        seconds: u32,
        idle_seconds: u32,
        input: RawInput,
    },
    /// Time away from the computer, `seconds` long, that the user accounted for. It
    /// ended `ended_ago` seconds back: answering what it was can take a while.
    Away { seconds: u32, ended_ago: u32 },
}

/// Adds a sample or an away period to the database.
///
/// `text` is cut into a path of node names ([`split_sample`]). The node at the end of
/// the path, created if needed, gets the time in its record for the day of `at`,
/// counted from the day start setting; a new record starts at `at`'s minute. A sample
/// is semi-idle if it was taken more than the semi-idle setting after the last input.
/// Unless the setting is off, the time also becomes an interval, or makes the last one
/// longer ([`Tree::extend_interval`](crate::Tree::extend_interval)).
///
/// Returns that node: the root if `text` holds no names, as in the C++ app.
pub fn record(db: &mut Database, text: &str, at: LocalTime, hit: Hit) -> NodeId {
    let now = at.wall_seconds();
    let at = at.in_day_starting_at(db.settings.day_start_hour);
    let id = db.tree.insert_path(&split_sample(text));
    let mut day = Day::new(at.date);
    day.first_minute = at.minute;
    match hit {
        Hit::Sample {
            seconds,
            idle_seconds,
            input,
        } => {
            day.active_seconds = seconds;
            if idle_seconds > db.settings.semi_idle_seconds {
                day.semi_idle_seconds = seconds;
            }
            day.keys = input.keys();
            day.left_clicks = input.left_clicks;
            day.right_clicks = input.right_clicks;
            day.scroll_wheel = input.wheel_notches();
        }
        Hit::Away { seconds, .. } => day.active_seconds = seconds,
    }
    db.tree.add_day(id, day);
    match hit {
        _ if !db.settings.record_intervals => db.tree.end_interval(),
        Hit::Sample { seconds, .. } => db.tree.extend_interval(id, at.date, now, seconds),
        Hit::Away { seconds, ended_ago } => db.tree.add_interval(Interval {
            node: id,
            day: at.date,
            span: Span {
                start: now - i64::from(ended_ago) - i64::from(seconds),
                seconds,
            },
        }),
    }
    id
}

/// Records a foreground sample after applying the configured title and auto-tag rules.
pub fn record_foreground(
    db: &mut Database,
    rules: &crate::rules::Rules,
    program: &str,
    site: &str,
    title: &str,
    at: LocalTime,
    hit: Hit,
) -> Option<NodeId> {
    let text = foreground_text(rules, program, site, title)?;
    Some(record_tagged(db, rules, &text, at, hit))
}

/// Applies exclusions and title rewrites before building the recorded text.
pub fn foreground_text(
    rules: &crate::rules::Rules,
    program: &str,
    site: &str,
    title: &str,
) -> Option<String> {
    let title = rules.title(program, title)?;
    let text = sample_text(program, site, &title);
    (!text.is_empty()).then_some(text)
}

/// Records time and tags any newly created nodes on its path.
pub fn record_tagged(
    db: &mut Database,
    rules: &crate::rules::Rules,
    text: &str,
    at: LocalTime,
    hit: Hit,
) -> NodeId {
    let first = db.tree.id_bound();
    let id = record(db, text, at, hit);
    rules.tag_new_nodes(&mut db.tree, first, db.settings.tags.len());
    id
}

/// How long the user has been idle, as the tracker counts it: the time since the last
/// input, or none while a fullscreen window is in front (a video, a game played with a
/// controller) if the settings count that as input.
pub fn idle_seconds(settings: &Settings, since_input: u32, fullscreen: bool) -> u32 {
    if fullscreen && settings.fullscreen_counts_as_input {
        0
    } else {
        since_input
    }
}

/// Whether the user counts as idle `idle_seconds` after the last input, in which case
/// samples are not recorded.
pub fn is_idle(settings: &Settings, idle_seconds: u32) -> bool {
    idle_seconds > settings.idle_seconds
}

/// What happens to a stretch without input once input resumes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AwayAction {
    /// Nothing: too short to count as away (samples covered it), or long enough that it
    /// was probably a night or a holiday.
    Ignore,
    /// Recorded as [`AWAY_OTHER`] without asking.
    RecordOther,
    /// The user is asked what they were doing; the answer is recorded as
    /// [`away_text`].
    Ask,
}

/// The sample for away time recorded without asking.
pub const AWAY_OTHER: &str = "Away : Other";

/// What to do with `away_seconds` without input, now that input has resumed: away
/// periods shorter than the "Away : Other" setting are recorded without asking, and
/// ones shorter than the away dialog setting bring up the dialog. Both settings are in
/// minutes, and 0 turns them off.
pub fn away_action(settings: &Settings, away_seconds: u32) -> AwayAction {
    if away_seconds <= settings.idle_seconds {
        return AwayAction::Ignore;
    }
    let minutes = away_seconds / 60;
    if minutes < settings.away_auto_minutes {
        AwayAction::RecordOther
    } else if minutes < settings.away_dialog_minutes {
        AwayAction::Ask
    } else {
        AwayAction::Ignore
    }
}

/// The sample for away time the user described as `activity`, such as
/// `"Away : Reading"`.
pub fn away_text(activity: &str) -> String {
    format!("Away : {activity}")
}

/// When to save, as the C++ `timerfunc` decides: once the autosave interval has passed
/// since the last save, if there is anything to save. While the user is idle with
/// nothing to save the interval starts over, so coming back doesn't trigger a save
/// straight away.
///
/// Times are milliseconds on any clock that only moves forward.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveSchedule {
    last_save_ms: u64,
}

impl SaveSchedule {
    /// Starts the first interval at `now_ms`.
    pub fn new(now_ms: u64) -> SaveSchedule {
        SaveSchedule {
            last_save_ms: now_ms,
        }
    }

    /// Whether to save now.
    pub fn is_due(&self, now_ms: u64, unsaved: bool, settings: &Settings) -> bool {
        unsaved
            && now_ms.saturating_sub(self.last_save_ms)
                > u64::from(settings.autosave_minutes) * 60_000
    }

    /// Starts the next interval after a save.
    pub fn saved(&mut self, now_ms: u64) {
        self.last_save_ms = now_ms;
    }

    /// Called for each sample skipped because the user is idle.
    pub fn idle(&mut self, now_ms: u64, unsaved: bool) {
        if !unsaved {
            self.last_save_ms = now_ms;
        }
    }
}

/// The name the tracker records for a program: its file name without the extension, in
/// lower case (ASCII letters only, like the C++ `tolower`). So
/// `C:\Program Files\Mozilla Firefox\firefox.exe` is `firefox`.
pub fn process_name(image_path: &str) -> String {
    let file = image_path.rsplit(['\\', '/']).next().unwrap_or(image_path);
    let stem = file.rfind('.').map_or(file, |dot| &file[..dot]);
    stem.to_ascii_lowercase()
}

/// Processes that host other programs' windows (Windows Store apps). The tracker looks
/// through them to the program inside.
pub fn is_window_host(process: &str) -> bool {
    matches!(process, "applicationframehost" | "wwahost")
}

/// Processes whose windows are never recorded: the lock screen.
pub fn is_ignored(process: &str) -> bool {
    process == "lockapp"
}

/// Browsers whose address bar the tracker reads, so the site becomes a level between
/// the browser and the page title.
pub fn reads_address_bar(process: &str) -> bool {
    matches!(process, "chrome" | "msedge")
}

/// The site in an address bar's text, shortened as the C++ app does it: without the
/// scheme and a leading `www.`, and cut at the first `/`, `"`, `:` or `@`. So
/// `https://www.github.com/rust-lang` is `github.com`.
pub fn url_site(url: &str) -> &str {
    let rest = url.find("://").map_or(url, |at| &url[at + 3..]);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let end = rest.find(['/', '"', ':', '@']).unwrap_or(rest.len());
    &rest[..end]
}

/// The sample for a window: the process, the site (if any) and the title, joined by
/// `" - "`, leaving out the empty ones.
pub fn sample_text(process: &str, site: &str, title: &str) -> String {
    let parts = [process, site, title];
    let parts: Vec<&str> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    parts.join(" - ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i32, m: u32, d: u32, hour: u32, minute: u32) -> LocalTime {
        LocalTime::new(Date::from_ymd(y, m, d).unwrap(), hour, minute).unwrap()
    }

    fn sample(seconds: u32, idle_seconds: u32, input: RawInput) -> Hit {
        Hit::Sample {
            seconds,
            idle_seconds,
            input,
        }
    }

    fn away(seconds: u32) -> Hit {
        Hit::Away {
            seconds,
            ended_ago: 0,
        }
    }

    #[test]
    fn samples_become_intervals_of_the_day_they_count_for() {
        let mut db = Database::default();
        db.settings.day_start_hour = 4;
        let input = RawInput::default();
        // Before 4:00 the time still counts for the day before; the clock time stays.
        for (minute, second) in [(59, 50), (59, 55)] {
            let at = at(2026, 12, 20, 3, minute).with_second(second);
            record(&mut db, "x", at, sample(5, 0, input));
        }
        record(&mut db, "x", at(2026, 12, 20, 4, 0), sample(5, 0, input));
        let intervals: Vec<_> = db
            .tree
            .changes()
            .intervals()
            .map(|i| (i.day.to_yyyymmdd(), i.span.start, i.span.seconds))
            .collect();
        let four = at(2026, 12, 20, 4, 0).wall_seconds();
        assert_eq!(
            intervals,
            [(20_261_219, four - 10, 10), (20_261_220, four, 5)]
        );

        let mut off = Database::default();
        off.settings.record_intervals = false;
        record(&mut off, "x", at(2026, 12, 20, 4, 0), sample(5, 0, input));
        assert_eq!(off.tree.changes().intervals().count(), 0);
        assert_eq!(off.tree.shape().active_seconds, 5);
    }

    #[test]
    fn samples_add_up_in_one_record_per_day() {
        let mut db = Database::default();
        let input = RawInput {
            key_events: 3,
            left_clicks: 1,
            right_clicks: 2,
            wheel_delta: 121,
        };
        let text = "code - main.rs - project";
        let id = record(&mut db, text, at(2026, 12, 20, 9, 5), sample(5, 0, input));
        let again = record(&mut db, text, at(2026, 12, 20, 9, 7), sample(5, 11, input));
        assert_eq!(id, again);
        assert_eq!(db.tree.path(id), ["code", "main.rs", "project"]);
        assert!(!db.tree.changes().is_empty());

        let days = db.tree.node(id).days();
        assert_eq!(days.len(), 1);
        let d = days[0];
        assert_eq!(d.date, Date::from_ymd(2026, 12, 20).unwrap());
        assert_eq!(d.first_minute, 9 * 60 + 5);
        assert_eq!(d.active_seconds, 10);
        // Only the second sample came more than 10 seconds after input.
        assert_eq!(d.semi_idle_seconds, 5);
        assert_eq!((d.keys, d.left_clicks, d.right_clicks), (4, 2, 4));
        assert_eq!(d.scroll_wheel, 4);

        record(&mut db, text, at(2026, 12, 21, 0, 1), sample(5, 0, input));
        assert_eq!(db.tree.node(id).days().len(), 2);
    }

    #[test]
    fn away_time_counts_without_input() {
        let mut db = Database::default();
        let id = record(
            &mut db,
            AWAY_OTHER,
            at(2026, 12, 20, 13, 0).with_second(30),
            Hit::Away {
                seconds: 600,
                ended_ago: 90,
            },
        );
        assert_eq!(db.tree.path(id), ["Away", "Other"]);
        let d = db.tree.node(id).days()[0];
        assert_eq!((d.active_seconds, d.semi_idle_seconds, d.keys), (600, 0, 0));
        assert_eq!(away_text("Reading"), "Away : Reading");
        // The answer came 90 seconds after the time away ended.
        let intervals: Vec<_> = db.tree.changes().intervals().collect();
        assert_eq!(intervals.len(), 1);
        assert_eq!((intervals[0].node, intervals[0].day), (id, d.date));
        assert_eq!(
            intervals[0].span.end(),
            at(2026, 12, 20, 12, 59).wall_seconds()
        );
        assert_eq!(intervals[0].span.seconds, 600);
    }

    #[test]
    fn text_without_names_lands_on_the_root() {
        let mut db = Database::default();
        let id = record(&mut db, " - ", at(2026, 1, 1, 0, 0), away(1));
        assert_eq!(id, db.tree.root());
    }

    #[test]
    fn days_can_start_after_midnight() {
        assert_eq!(
            at(2026, 3, 1, 3, 30).in_day_starting_at(4),
            at(2026, 2, 28, 23, 30)
        );
        assert_eq!(
            at(2026, 3, 1, 4, 15).in_day_starting_at(4),
            at(2026, 3, 1, 0, 15)
        );
        assert_eq!(
            at(2026, 3, 1, 3, 30).in_day_starting_at(0),
            at(2026, 3, 1, 3, 30)
        );
        let first = LocalTime::new(Date::MIN, 1, 0).unwrap();
        assert_eq!(first.in_day_starting_at(4).date, Date::MIN);

        let mut db = Database::default();
        db.settings.day_start_hour = 4;
        let id = record(&mut db, "x", at(2026, 3, 1, 3, 30), away(1));
        let d = db.tree.node(id).days()[0];
        assert_eq!(d.date, Date::from_ymd(2026, 2, 28).unwrap());
        assert_eq!(d.first_minute, 23 * 60 + 30);
    }

    #[test]
    fn idle_and_away_follow_the_settings() {
        let mut s = Settings::default();
        assert!(!is_idle(&s, 180));
        assert!(is_idle(&s, 181));
        assert_eq!(idle_seconds(&s, 500, true), 0);
        s.fullscreen_counts_as_input = false;
        assert_eq!(idle_seconds(&s, 500, true), 500);

        // Both away settings are off by default.
        assert_eq!(away_action(&s, 600), AwayAction::Ignore);
        s.away_auto_minutes = 10;
        s.away_dialog_minutes = 60;
        assert_eq!(away_action(&s, 180), AwayAction::Ignore);
        assert_eq!(away_action(&s, 181), AwayAction::RecordOther);
        assert_eq!(away_action(&s, 599), AwayAction::RecordOther);
        assert_eq!(away_action(&s, 600), AwayAction::Ask);
        assert_eq!(away_action(&s, 3599), AwayAction::Ask);
        assert_eq!(away_action(&s, 3600), AwayAction::Ignore);
    }

    #[test]
    fn saves_wait_for_the_interval_and_for_changes() {
        let s = Settings::default();
        let ten_minutes = 10 * 60_000;
        let mut schedule = SaveSchedule::new(1000);
        assert!(!schedule.is_due(1000 + ten_minutes, true, &s));
        assert!(schedule.is_due(1001 + ten_minutes, true, &s));
        assert!(!schedule.is_due(1001 + ten_minutes, false, &s));

        // Idle with nothing to save: the interval restarts.
        schedule.idle(5 * ten_minutes, false);
        assert!(!schedule.is_due(5 * ten_minutes + 1000, true, &s));
        // Idle with something to save: it doesn't.
        schedule.idle(9 * ten_minutes, true);
        assert!(schedule.is_due(9 * ten_minutes, true, &s));
        schedule.saved(9 * ten_minutes);
        assert!(!schedule.is_due(9 * ten_minutes + 1, true, &s));
    }

    #[test]
    fn windows_become_sample_text() {
        assert_eq!(
            process_name(r"C:\Program Files\Mozilla Firefox\Firefox.EXE"),
            "firefox"
        );
        assert_eq!(process_name("my.app.exe"), "my.app");
        assert_eq!(process_name("noext"), "noext");
        assert_eq!(process_name(""), "");
        assert!(is_window_host("applicationframehost"));
        assert!(is_ignored("lockapp"));
        assert!(reads_address_bar("msedge") && !reads_address_bar("firefox"));

        for (url, site) in [
            ("https://www.github.com/rust-lang", "github.com"),
            ("github.com/rust-lang", "github.com"),
            ("http://localhost:8080/x", "localhost"),
            ("user@example.com", "user"),
            ("how to cook rice", "how to cook rice"),
            ("", ""),
        ] {
            assert_eq!(url_site(url), site, "{url}");
        }

        assert_eq!(
            sample_text("chrome", "github.com", "Pull requests"),
            "chrome - github.com - Pull requests"
        );
        assert_eq!(
            sample_text("notepad", "", "notes.txt"),
            "notepad - notes.txt"
        );
        assert_eq!(sample_text("", "", "title"), "title");
        assert_eq!(sample_text("explorer", "", ""), "explorer");
    }
}
