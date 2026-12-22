//! Preferences, view settings and tags.

use std::fmt;
use std::str::FromStr;

const DEFAULT_TAG_COUNT: usize = 15;

/// The C++ app's built-in tags, with Win32 `COLORREF` colors (`0x00BBGGRR`).
const DEFAULT_TAGS: [(&str, u32); DEFAULT_TAG_COUNT] = [
    ("UNTAGGED", 0xD0D0D0),
    ("work", 0x60FF60),
    ("games", 0x6060FF),
    ("surfing", 0x60FFFF),
    ("entertainment", 0xFF60FF),
    ("communication", 0xFFFF60),
    ("organization", 0xFF6060),
    ("project 1", 0x0000FF),
    ("project 2", 0x00FF00),
    ("project 3", 0xFF0000),
    ("project 4", 0xB0B060),
    ("project 5", 0xB060B0),
    ("project 6", 0x60B0B0),
    ("project 7", 0x606060),
    ("project 8", 0xB0B0B0),
];

/// A color.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }

    /// From a Win32 `COLORREF` (`0x00BBGGRR`); the top byte is ignored.
    pub const fn from_colorref(c: u32) -> Rgb {
        Rgb::new(c as u8, (c >> 8) as u8, (c >> 16) as u8)
    }

    pub const fn to_colorref(self) -> u32 {
        self.r as u32 | (self.g as u32) << 8 | (self.b as u32) << 16
    }
}

impl fmt::Display for Rgb {
    /// `#rrggbb`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

/// Why a string isn't an `#rrggbb` color.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseRgbError;

impl fmt::Display for ParseRgbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not an #rrggbb color")
    }
}

impl std::error::Error for ParseRgbError {}

impl FromStr for Rgb {
    type Err = ParseRgbError;

    fn from_str(s: &str) -> Result<Rgb, ParseRgbError> {
        let hex = s.strip_prefix('#').ok_or(ParseRgbError)?;
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ParseRgbError);
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| ParseRgbError);
        Ok(Rgb::new(byte(0)?, byte(2)?, byte(4)?))
    }
}

/// A tag nodes can be marked with, to group time across the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    pub color: Rgb,
    /// Minutes a day to spend on it before the user is told; 0 is no limit (see
    /// [`crate::limits`]).
    pub daily_limit: u16,
}

impl Tag {
    /// The C++ app's built-in tags, in order. Tag 0 is "UNTAGGED", which is also what a
    /// node's tag value 0 means: no tag of its own, inherit the parent's.
    pub fn defaults() -> Vec<Tag> {
        DEFAULT_TAGS
            .iter()
            .map(|&(name, color)| Tag {
                name: name.to_owned(),
                color: Rgb::from_colorref(color),
                daily_limit: 0,
            })
            .collect()
    }
}

/// Everything the user can set, with the C++ app's meanings and defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Seconds between samples of the foreground window (C++ range 1-60).
    pub sample_seconds: u32,
    /// Seconds without input after which the user counts as idle and nothing is
    /// recorded (5-3600).
    pub idle_seconds: u32,
    /// Seconds without input after which a sample counts as semi-idle (5-60).
    pub semi_idle_seconds: u32,
    /// Minutes between automatic saves (1-60).
    pub autosave_minutes: u32,
    /// Leaf days shorter than this many seconds fold into their parent each time the
    /// database is loaded (0-3600).
    pub cull_seconds: u32,
    /// Away periods shorter than this many minutes bring up the "what were you doing"
    /// dialog; 0 turns it off (0-9999).
    pub away_dialog_minutes: u32,
    /// How many times a second game controllers are polled (1-60).
    pub controller_polls_per_second: u32,
    /// Whether game controller input counts as activity.
    pub controller_counts_as_input: bool,
    /// Whether a fullscreen foreground window counts as activity (videos, games).
    pub fullscreen_counts_as_input: bool,
    /// Whether a camera or microphone in use keeps tracking active.
    pub capture_counts_as_input: bool,
    /// Whether to discard the time since the last activity if it leads to idle.
    pub discard_idle_tail: bool,
    /// Whether to record when time was spent, as intervals, next to each day's totals.
    pub record_intervals: bool,
    /// Away periods shorter than this many minutes are recorded as "Away : Other"
    /// without asking; 0 turns it off (0-9999).
    pub away_auto_minutes: u32,
    /// Hour at which a new day starts, for night owls (0-23).
    pub day_start_hour: u32,
    /// The statistics view hides items with less time than this, in minutes (0-1440).
    pub min_filter_minutes: u32,
    /// How many tree levels the statistics view expands by default.
    pub fold_level: u32,
    /// The tags in display order. Slot zero is the fallback for untagged nodes.
    pub tags: Vec<Tag>,
    /// Exclusions and title rewrites applied to the foreground window.
    pub rules: Vec<crate::rules::Rule>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            sample_seconds: 5,
            idle_seconds: 180,
            semi_idle_seconds: 10,
            autosave_minutes: 10,
            cull_seconds: 300,
            away_dialog_minutes: 0,
            controller_polls_per_second: 5,
            controller_counts_as_input: false,
            fullscreen_counts_as_input: true,
            capture_counts_as_input: false,
            discard_idle_tail: false,
            record_intervals: true,
            away_auto_minutes: 0,
            day_start_hour: 0,
            min_filter_minutes: 0,
            fold_level: 1,
            tags: Tag::defaults(),
            rules: Vec::new(),
        }
    }
}

/// Names of the numeric settings, as [`Settings::values`] and [`Settings::set_value`]
/// use them. Storage keys settings by these names, so they must never change.
pub const SETTING_NAMES: [&str; 16] = [
    "sample_seconds",
    "idle_seconds",
    "semi_idle_seconds",
    "autosave_minutes",
    "cull_seconds",
    "away_dialog_minutes",
    "controller_polls_per_second",
    "controller_counts_as_input",
    "fullscreen_counts_as_input",
    "away_auto_minutes",
    "day_start_hour",
    "min_filter_minutes",
    "fold_level",
    "capture_counts_as_input",
    "discard_idle_tail",
    "record_intervals",
];

/// The smallest and largest value of each setting in [`SETTING_NAMES`], as the C++ app's
/// settings dialog (`prefs[]` in `src/procrastitracker.cpp`), minimum-time box and fold
/// slider accept them. Flags are 0 or 1.
pub const SETTING_RANGES: [(u32, u32); SETTING_NAMES.len()] = [
    (1, 60),
    (5, 3600),
    (5, 60),
    (1, 60),
    (0, 3600),
    (0, 9999),
    (1, 60),
    (0, 1),
    (0, 1),
    (0, 9999),
    (0, 23),
    (0, 60 * 24),
    (1, 5),
    (0, 1),
    (0, 1),
    (0, 1),
];

impl Settings {
    /// The range of the setting called `name`, if there is one by that name.
    pub fn range(name: &str) -> Option<(u32, u32)> {
        let i = SETTING_NAMES.iter().position(|&n| n == name)?;
        Some(SETTING_RANGES[i])
    }

    /// Brings every numeric setting into its range ([`SETTING_RANGES`]), returning
    /// whether anything changed. Files only hold values outside it if they are damaged
    /// or were edited by hand, but the tracker can't work with some of them: a sample
    /// interval of 0, for one, would make it sample continuously.
    pub fn clamp_to_ranges(&mut self) -> bool {
        let mut changed = false;
        for ((name, value), (lo, hi)) in self.values().into_iter().zip(SETTING_RANGES) {
            let clamped = value.clamp(lo, hi);
            if clamped != value {
                self.set_value(name, clamped);
                changed = true;
            }
        }
        changed
    }

    /// Every setting except the tags, by name, with flags as 0 or 1.
    pub fn values(&self) -> [(&'static str, u32); SETTING_NAMES.len()] {
        let v = [
            self.sample_seconds,
            self.idle_seconds,
            self.semi_idle_seconds,
            self.autosave_minutes,
            self.cull_seconds,
            self.away_dialog_minutes,
            self.controller_polls_per_second,
            u32::from(self.controller_counts_as_input),
            u32::from(self.fullscreen_counts_as_input),
            self.away_auto_minutes,
            self.day_start_hour,
            self.min_filter_minutes,
            self.fold_level,
            u32::from(self.capture_counts_as_input),
            u32::from(self.discard_idle_tail),
            u32::from(self.record_intervals),
        ];
        std::array::from_fn(|i| (SETTING_NAMES[i], v[i]))
    }

    /// Sets a setting by name; flags take any nonzero value as true. Returns false for
    /// a name it doesn't know, which leaves everything unchanged.
    pub fn set_value(&mut self, name: &str, value: u32) -> bool {
        let field = match name {
            "sample_seconds" => &mut self.sample_seconds,
            "idle_seconds" => &mut self.idle_seconds,
            "semi_idle_seconds" => &mut self.semi_idle_seconds,
            "autosave_minutes" => &mut self.autosave_minutes,
            "cull_seconds" => &mut self.cull_seconds,
            "away_dialog_minutes" => &mut self.away_dialog_minutes,
            "controller_polls_per_second" => &mut self.controller_polls_per_second,
            "controller_counts_as_input" => {
                self.controller_counts_as_input = value != 0;
                return true;
            }
            "fullscreen_counts_as_input" => {
                self.fullscreen_counts_as_input = value != 0;
                return true;
            }
            "away_auto_minutes" => &mut self.away_auto_minutes,
            "day_start_hour" => &mut self.day_start_hour,
            "min_filter_minutes" => &mut self.min_filter_minutes,
            "fold_level" => &mut self.fold_level,
            "capture_counts_as_input" => {
                self.capture_counts_as_input = value != 0;
                return true;
            }
            "discard_idle_tail" => {
                self.discard_idle_tail = value != 0;
                return true;
            }
            "record_intervals" => {
                self.record_intervals = value != 0;
                return true;
            }
            _ => return false,
        };
        *field = value;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_convert() {
        let c = Rgb::from_colorref(0x00_60_FF_30);
        assert_eq!(c, Rgb::new(0x30, 0xFF, 0x60));
        assert_eq!(c.to_colorref(), 0x60_FF_30);
        assert_eq!(c.to_string(), "#30ff60");
        assert_eq!("#30FF60".parse(), Ok(c));
        for bad in ["30ff60", "#30ff6", "#30ff600", "#30fg60", "#+0ff60"] {
            assert_eq!(bad.parse::<Rgb>(), Err(ParseRgbError), "{bad}");
        }
    }

    #[test]
    fn values_round_trip_through_names() {
        let s = Settings {
            controller_counts_as_input: true,
            day_start_hour: 4,
            fold_level: 3,
            ..Settings::default()
        };
        let mut copy = Settings {
            tags: s.tags.clone(),
            ..Settings::default()
        };
        for (name, value) in s.values() {
            assert!(copy.set_value(name, value), "{name}");
        }
        assert_eq!(copy, s);
        assert!(!copy.set_value("no_such_setting", 1));
        assert_eq!(copy, s);
    }

    #[test]
    fn defaults_match_the_cpp_app() {
        let s = Settings::default();
        assert_eq!(s.tags.len(), DEFAULT_TAG_COUNT);
        assert_eq!(s.tags[2].name, "games");
        assert_eq!(s.tags[2].color.to_colorref(), 0x6060FF);
        assert_eq!(
            (s.sample_seconds, s.cull_seconds, s.fold_level),
            (5, 300, 1)
        );
    }

    #[test]
    fn defaults_are_in_range_and_bad_values_are_clamped() {
        let mut s = Settings::default();
        assert!(!s.clamp_to_ranges());
        assert_eq!(s, Settings::default());

        s.sample_seconds = 0;
        s.idle_seconds = 1_000_000;
        s.day_start_hour = 24;
        s.fold_level = 0;
        assert!(s.clamp_to_ranges());
        assert_eq!(
            (
                s.sample_seconds,
                s.idle_seconds,
                s.day_start_hour,
                s.fold_level
            ),
            (1, 3600, 23, 1)
        );
        assert_eq!(Settings::range("away_dialog_minutes"), Some((0, 9999)));
        assert_eq!(Settings::range("no_such_setting"), None);
    }
}
