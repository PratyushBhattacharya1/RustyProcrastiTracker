//! ProcrastiTracker's legacy `.PT` database format, as the C++ app (upstream commit
//! 6400c8f) reads and writes it.
//!
//! The file is a gzip stream holding little-endian fields: a header (version, magic,
//! tags, view settings, preferences) followed by the root of a tree of nodes. Each
//! node has a name, a tag, a hidden flag, one record per day it was used, and its
//! children. See `docs/file_format.txt` and `src/nodedb.h` in the C++ sources.
//!
//! This crate only knows the format. The one piece of behaviour it also models is
//! [`cull::apply_load_culling`], because the C++ app changes the tree that way every
//! time it loads a file, and anything that wants to match it has to do the same.
//!
//! Reading accepts every version the C++ app accepts (1 to 14). Writing always
//! produces version 14.

pub mod compare;
pub mod cull;
pub mod date;
mod read;
mod stats;
mod write;

use std::borrow::Cow;

pub use date::DayStamp;
pub use read::{ReadError, read_file, read_from, read_uncompressed};
pub use stats::TreeStats;
pub use write::{write_file, write_to, write_uncompressed};

/// The version this crate writes, the newest one the C++ app knows.
pub const CURRENT_VERSION: i32 = 14;
/// The multi-character constant `'PTFF'` as MSVC evaluates it. Stored little-endian,
/// so it appears in the file as the bytes `FFTP`.
pub const MAGIC: i32 = 0x5054_4646;
/// The C++ app always writes this many tags and rejects files with more.
pub const MAX_TAGS: usize = 15;
/// Tag names are fixed 32-byte, NUL-terminated fields.
pub const TAG_NAME_LEN: usize = 32;
/// Number of preference values a version 14 file stores.
pub const NUM_PREFS: usize = 11;
/// The reader refuses trees nested deeper than this. A sample string is at most a few
/// thousand bytes, so the C++ app cannot produce anything close to it, and the limit
/// keeps the recursive parts of [`Node`] (derived `Clone` and `PartialEq`, and
/// dropping) well within the stack.
pub const MAX_DEPTH: usize = 2048;

/// Indices into [`Database::prefs`], named after the C++ `PREF_*` enum.
pub mod pref {
    /// Seconds between samples of the foreground window.
    pub const SAMPLE: usize = 0;
    /// Seconds without input before the user counts as idle and sampling stops.
    pub const IDLE: usize = 1;
    /// Seconds without input before a sample counts as semi-idle.
    pub const SEMI_IDLE: usize = 2;
    /// Minutes between automatic saves.
    pub const AUTOSAVE: usize = 3;
    /// Leaf days with fewer active seconds than this get folded into the parent on load.
    pub const CULL: usize = 4;
    /// Away-dialog threshold (0 turns the dialog off).
    pub const AWAY: usize = 5;
    /// How often game controller input is polled.
    pub const XINPUT_FREQUENCY: usize = 6;
    /// Whether game controller input counts as activity (0 or 1).
    pub const XINPUT: usize = 7;
    /// Whether a fullscreen foreground window counts as activity (0 or 1).
    pub const FOREGROUND_FULLSCREEN: usize = 8;
    /// Automatic away-time threshold (0 turns it off).
    pub const AWAY_AUTO: usize = 9;
    /// Hour of the day at which a new day starts.
    pub const DAY_START: usize = 10;
}

/// The C++ app's preference defaults, which also stand in for values older files lack.
pub const DEFAULT_PREFS: [i32; NUM_PREFS] = [5, 180, 10, 10, 300, 0, 5, 0, 1, 0, 0];

/// The C++ app's built-in tags. Colors are Win32 `COLORREF`s (`0x00BBGGRR`).
pub const DEFAULT_TAGS: [(&str, u32); MAX_TAGS] = [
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

/// A whole `.PT` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Database {
    /// The version the file was read as. Writing ignores it and always writes
    /// [`CURRENT_VERSION`].
    pub version: i32,
    /// The tags exactly as stored: version 14 files hold [`MAX_TAGS`], older ones may
    /// hold fewer (the C++ app keeps its defaults for the rest) or none at all.
    pub tags: Vec<Tag>,
    /// The stats view's minimum-time filter, in seconds (the C++ app shows minutes).
    pub min_filter_seconds: i32,
    /// How many tree levels the stats view expands by default.
    pub fold_level: i32,
    /// Preference values, indexed with [`pref`]. Values a file is too old to store hold
    /// [`DEFAULT_PREFS`], as they would in the C++ app.
    pub prefs: [i32; NUM_PREFS],
    pub root: Node,
}

impl Default for Database {
    /// What the C++ app writes on first run: default tags and settings and an empty root.
    fn default() -> Self {
        Database {
            version: CURRENT_VERSION,
            tags: DEFAULT_TAGS
                .iter()
                .map(|&(name, color)| Tag::new(name, color))
                .collect(),
            min_filter_seconds: 0,
            fold_level: 1,
            prefs: DEFAULT_PREFS,
            root: Node::new("(root)"),
        }
    }
}

/// A tag: a name and a color nodes can be marked with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// The raw 32-byte field. The name runs up to the first NUL; whatever follows it
    /// is kept so files round-trip byte for byte.
    pub name: [u8; TAG_NAME_LEN],
    /// A Win32 `COLORREF` (`0x00BBGGRR`).
    pub color: u32,
}

impl Tag {
    /// A tag with the given name, cut at a character boundary to fit in 31 bytes.
    pub fn new(name: &str, color: u32) -> Tag {
        let mut end = name.len().min(TAG_NAME_LEN - 1);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        let mut field = [0u8; TAG_NAME_LEN];
        field[..end].copy_from_slice(&name.as_bytes()[..end]);
        Tag { name: field, color }
    }

    /// The name's bytes, up to the first NUL.
    pub fn name_bytes(&self) -> &[u8] {
        let end = self
            .name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(TAG_NAME_LEN);
        &self.name[..end]
    }

    /// The name as text, with invalid UTF-8 replaced.
    pub fn name_lossy(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(self.name_bytes())
    }
}

/// One node of the tree: an exe, site or window-title fragment, depending on depth.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Node {
    /// The name's raw bytes, without the terminating NUL. The C++ app stores UTF-8
    /// (very old files may hold ANSI text).
    pub name: Vec<u8>,
    /// Index into [`Database::tags`]; 0 means "inherit the parent's tag".
    pub tag: i32,
    pub hidden: bool,
    /// One record per day this node was the end of a sample. The C++ app keeps the
    /// newest day first, and culling appends to the end, so the order means nothing.
    pub days: Vec<Day>,
    pub children: Vec<Node>,
}

impl Node {
    pub fn new(name: &str) -> Node {
        Node {
            name: name.as_bytes().to_vec(),
            ..Node::default()
        }
    }

    /// The name as text, with invalid UTF-8 replaced.
    pub fn name_lossy(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.name)
    }
}

/// What a node collected on one day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Day {
    pub day: DayStamp,
    /// Minutes after midnight (or after the configured day start) of the first sample.
    pub first_minute: u16,
    pub active_seconds: u32,
    /// The part of `active_seconds` sampled while input had been quiet for a while.
    pub semi_idle_seconds: u32,
    pub keys: i32,
    pub left_clicks: i32,
    pub right_clicks: i32,
    pub scroll_wheel: i32,
}

impl Day {
    /// Adds another record's counters to this one and keeps this one's day and first
    /// minute, like the C++ `daydata::accumulate(o, false)`. Counters wrap, as they
    /// do in the C++ app.
    pub fn accumulate(&mut self, other: &Day) {
        self.active_seconds = self.active_seconds.wrapping_add(other.active_seconds);
        self.semi_idle_seconds = self.semi_idle_seconds.wrapping_add(other.semi_idle_seconds);
        self.keys = self.keys.wrapping_add(other.keys);
        self.left_clicks = self.left_clicks.wrapping_add(other.left_clicks);
        self.right_clicks = self.right_clicks.wrapping_add(other.right_clicks);
        self.scroll_wheel = self.scroll_wheel.wrapping_add(other.scroll_wheel);
    }
}
