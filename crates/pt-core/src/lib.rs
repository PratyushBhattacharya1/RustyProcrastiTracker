//! ProcrastiTracker's data model, independent of storage and platform.
//!
//! A [`Database`] is the user's [`Settings`] and a [`Tree`] of everything tracked.
//! Every sample is a string like `"chrome - github.com - Pull requests"`, which
//! [`split::split_sample`] cuts into a path of node names. The node at the end of the
//! path gets the sample's time and input counts, in its [`Day`] record for the day the
//! sample was taken.
//!
//! The tree follows the C++ app (upstream commit 6400c8f): the same splitting, the same
//! culling of short leaf days every time the database loads ([`Tree::cull`]), the same
//! merging. Where this crate differs, the method's documentation says so.
//!
//! The tree records what it changes ([`Changes`]), so storage writes only that, and
//! [`TreeBuilder`] puts it back together from stored rows.

mod build;
pub mod date;
mod day;
pub mod idle_tail;
pub mod intervals;
pub mod limits;
pub mod rules;
mod settings;
pub mod split;
pub mod stats;
mod tagging;
pub mod track;
mod tree;

pub use build::{BuildReport, MAX_KEY, TreeBuilder};
pub use date::Date;
pub use day::Day;
pub use intervals::{Interval, IntervalEdit, Span};
pub use settings::{Rgb, SETTING_NAMES, SETTING_RANGES, Settings, Tag};
pub use tree::{Changes, CullStats, Descendants, MergeError, Node, NodeId, Shape, Tree};

/// Everything the app keeps: the settings and the tree.
#[derive(Clone, Debug, Default)]
pub struct Database {
    pub settings: Settings,
    pub tree: Tree,
}
