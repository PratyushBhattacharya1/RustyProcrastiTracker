//! Deterministic synthetic ProcrastiTracker databases, for benchmarks and tests.
//!
//! [`generate`] simulates someone using a computer day by day (browsers, editors,
//! chat, games, music...), builds the tree the C++ app would build from those samples,
//! and culls it the way the C++ app does on load. The result can be written as a
//! `.PT` file both the C++ app and the Rust port load.
//!
//! The same seed and settings always give the same database, on every platform.

pub mod names;
pub mod rng;
mod sim;
pub mod split;

pub use sim::{Config, Preset, generate};

#[cfg(test)]
mod tests {
    use super::*;
    use pt_legacy::{DEFAULT_PREFS, DayStamp, TreeStats, cull, pref, read_from, write_to};

    fn tiny(seed: u64, end: DayStamp) -> pt_legacy::Database {
        generate(&Preset::Tiny.config(seed, end))
    }

    #[test]
    fn same_seed_same_database() {
        let end = DayStamp::from_ymd(2026, 12, 19).unwrap();
        assert_eq!(tiny(1, end), tiny(1, end));
        assert_ne!(tiny(1, end), tiny(2, end));
    }

    #[test]
    fn end_date_only_relabels_days() {
        let a = tiny(3, DayStamp::from_ymd(2026, 12, 19).unwrap());
        let b = tiny(3, DayStamp::from_ymd(2031, 3, 2).unwrap());
        assert_eq!(TreeStats::of(&a.root), TreeStats::of(&b.root));
        assert_ne!(a, b);
    }

    #[test]
    fn loading_in_the_cpp_app_would_change_nothing() {
        let db = tiny(4, DayStamp::from_ymd(2024, 3, 1).unwrap());
        let mut culled = db.root.clone();
        cull::apply_load_culling(&mut culled, DEFAULT_PREFS[pref::CULL]);
        assert_eq!(culled, db.root);
    }

    #[test]
    fn round_trips_and_stays_valid() {
        let end = DayStamp::from_ymd(2026, 12, 19).unwrap();
        let db = tiny(5, end);
        assert_eq!(
            read_from(write_to(&db, Vec::new()).unwrap().as_slice()).unwrap(),
            db
        );
        let start = end.add_days(-29).unwrap();
        let mut stack = vec![&db.root];
        while let Some(node) = stack.pop() {
            for d in &node.days {
                assert!(
                    d.day >= start && d.day <= end && d.day.is_valid(),
                    "{}",
                    d.day
                );
                assert!(d.semi_idle_seconds <= d.active_seconds);
                assert!(d.first_minute < 24 * 60);
            }
            let mut names: Vec<&[u8]> = node.children.iter().map(|c| c.name.as_slice()).collect();
            names.sort();
            names.dedup();
            assert_eq!(
                names.len(),
                node.children.len(),
                "sibling names must be unique"
            );
            stack.extend(&node.children);
        }
    }

    #[test]
    fn more_machines_merge_into_more_data() {
        let end = DayStamp::from_ymd(2026, 12, 19).unwrap();
        let one = TreeStats::of(&tiny(6, end).root);
        let mut config = Preset::Tiny.config(6, end);
        config.machines = 2;
        let two = TreeStats::of(&generate(&config).root);
        assert!(two.nodes > one.nodes && two.days > one.days);
        assert!(two.total_active_seconds > one.total_active_seconds);
    }
}
