//! Benchmark results: per-run numbers, summaries, and the JSON and Markdown reports.

use serde::Serialize;

/// Everything measured in one run. Memory in KiB, times in milliseconds.
#[derive(Clone, Debug, Default, Serialize)]
pub struct RunMetrics {
    /// Launch until the main window exists.
    pub startup_window_ms: f64,
    /// Launch until the process first waits for input with nothing queued.
    pub startup_idle_ms: f64,
    /// Launch until the main window answers a message: the app is ready.
    pub startup_ms: f64,
    pub startup_cpu_ms: f64,
    pub ready_working_set_kib: u64,
    pub ready_private_kib: u64,
    pub idle_cpu_ms: f64,
    pub idle_cpu_percent: f64,
    pub idle_working_set_kib: u64,
    pub idle_private_kib: u64,
    pub stats_open_ms: Option<f64>,
    pub stats_painted_ms: Option<f64>,
    pub stats_working_set_kib: Option<u64>,
    pub stats_private_kib: Option<u64>,
    pub stats_close_ms: Option<f64>,
    pub save_ms: f64,
    pub saved_kib: u64,
    pub peak_working_set_kib: u64,
    pub peak_private_kib: u64,
    pub total_cpu_ms: f64,
    pub exit_ms: f64,
}

type Getter = fn(&RunMetrics) -> Option<f64>;

/// Key, label, unit, and how to read each reported metric from a run.
pub const METRICS: &[(&str, &str, &str, Getter)] = &[
    ("startup_ms", "Startup: launch to ready", "ms", |m| {
        Some(m.startup_ms)
    }),
    (
        "startup_window_ms",
        "Startup: launch to main window",
        "ms",
        |m| Some(m.startup_window_ms),
    ),
    ("startup_cpu_ms", "CPU used by startup", "ms", |m| {
        Some(m.startup_cpu_ms)
    }),
    (
        "ready_working_set_kib",
        "Working set when ready",
        "KiB",
        |m| Some(m.ready_working_set_kib as f64),
    ),
    (
        "ready_private_kib",
        "Private memory when ready",
        "KiB",
        |m| Some(m.ready_private_kib as f64),
    ),
    ("idle_cpu_percent", "CPU while idle", "% of one core", |m| {
        Some(m.idle_cpu_percent)
    }),
    (
        "idle_working_set_kib",
        "Working set after idling",
        "KiB",
        |m| Some(m.idle_working_set_kib as f64),
    ),
    (
        "stats_open_ms",
        "Stats window: open to responsive",
        "ms",
        |m| m.stats_open_ms,
    ),
    (
        "stats_painted_ms",
        "Stats window: open to painted",
        "ms",
        |m| m.stats_painted_ms,
    ),
    (
        "stats_working_set_kib",
        "Working set, stats window open",
        "KiB",
        |m| m.stats_working_set_kib.map(|v| v as f64),
    ),
    ("stats_close_ms", "Stats window: close", "ms", |m| {
        m.stats_close_ms
    }),
    ("save_ms", "Save (WM_QUERYENDSESSION)", "ms", |m| {
        Some(m.save_ms)
    }),
    ("saved_kib", "Database file after save", "KiB", |m| {
        Some(m.saved_kib as f64)
    }),
    ("peak_working_set_kib", "Peak working set", "KiB", |m| {
        Some(m.peak_working_set_kib as f64)
    }),
    ("peak_private_kib", "Peak private memory", "KiB", |m| {
        Some(m.peak_private_kib as f64)
    }),
    ("exit_ms", "Exit (saves again)", "ms", |m| Some(m.exit_ms)),
];

#[derive(Clone, Debug, Serialize)]
pub struct Summary {
    pub metric: &'static str,
    pub unit: &'static str,
    pub median: f64,
    pub min: f64,
    pub max: f64,
}

pub fn summarize(runs: &[RunMetrics]) -> Vec<Summary> {
    METRICS
        .iter()
        .filter_map(|&(metric, _, unit, get)| {
            let mut values: Vec<f64> = runs.iter().filter_map(get).collect();
            if values.is_empty() {
                return None;
            }
            values.sort_by(f64::total_cmp);
            let n = values.len();
            let median = if n % 2 == 1 {
                values[n / 2]
            } else {
                (values[n / 2 - 1] + values[n / 2]) / 2.0
            };
            Some(Summary {
                metric,
                unit,
                median,
                min: values[0],
                max: values[n - 1],
            })
        })
        .collect()
}

/// What the numbers were measured on. Nothing that identifies the user or the machine.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Machine {
    pub cpu: String,
    pub logical_cores: usize,
    pub ram_gib: f64,
    pub windows_build: String,
    pub windows_version: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Settings {
    pub runs: usize,
    pub warmup: usize,
    pub idle_secs: u64,
    pub stats_window: bool,
    pub reuse_data: bool,
}

/// The shape of a benchmark database, from `pt_legacy::TreeStats`.
#[derive(Clone, Debug, Serialize)]
pub struct Shape {
    pub nodes: usize,
    pub leaves: usize,
    pub one_child: usize,
    pub multi_child: usize,
    pub day_records: usize,
    pub max_depth: usize,
    pub hours: f64,
}

impl From<&pt_legacy::TreeStats> for Shape {
    fn from(s: &pt_legacy::TreeStats) -> Self {
        Shape {
            nodes: s.nodes,
            leaves: s.leaves,
            one_child: s.one_child,
            multi_child: s.multi_child,
            day_records: s.days,
            max_depth: s.max_depth,
            hours: (s.total_active_seconds as f64 / 360.0).round() / 10.0,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct DatasetResult {
    /// File name only: reports get committed, so no paths.
    pub file: String,
    pub kib: u64,
    pub shape: Shape,
    pub summary: Vec<Summary>,
    pub runs: Vec<RunMetrics>,
    /// Result of checking the database the app saved against the input, if asked for.
    pub verify: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub label: String,
    pub date: String,
    pub exe: String,
    pub exe_kib: u64,
    pub machine: Machine,
    pub settings: Settings,
    pub datasets: Vec<DatasetResult>,
}

impl Report {
    pub fn to_markdown(&self) -> String {
        let m = &self.machine;
        let s = &self.settings;
        let mut out = format!(
            "# Benchmark: {} ({})\n\n`{}` ({} KiB) on {}, {} logical cores, {} GiB RAM, \
             Windows {} (build {}).\n\n{} measured run(s) per database after {} warm-up run(s), \
             {} s idle window{}. Cells show the median, with the min and max in brackets.\n\n",
            self.label,
            self.date,
            self.exe,
            self.exe_kib,
            m.cpu,
            m.logical_cores,
            m.ram_gib,
            m.windows_version,
            m.windows_build,
            s.runs,
            s.warmup,
            s.idle_secs,
            if s.reuse_data {
                ", reusing the data folder between runs"
            } else {
                ", fresh data folder per run"
            },
        );

        out.push_str("| Metric |");
        for d in &self.datasets {
            out.push_str(&format!(" {} |", d.file));
        }
        out.push_str("\n|---|");
        out.push_str(&"---:|".repeat(self.datasets.len()));
        out.push('\n');
        for &(key, label, unit, _) in METRICS {
            let cells: Vec<String> = self
                .datasets
                .iter()
                .map(|d| match d.summary.iter().find(|s| s.metric == key) {
                    Some(s) => format!("{} ({} – {})", num(s.median), num(s.min), num(s.max)),
                    None => "–".into(),
                })
                .collect();
            if cells.iter().all(|c| c == "–") {
                continue;
            }
            out.push_str(&format!("| {label} ({unit}) | {} |\n", cells.join(" | ")));
        }

        out.push_str(
            "\n| Database | Nodes | Leaves | Day records | Depth | Tracked hours | File (KiB) |\n",
        );
        out.push_str("|---|---:|---:|---:|---:|---:|---:|\n");
        for d in &self.datasets {
            let sh = &d.shape;
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} | {} |\n",
                d.file, sh.nodes, sh.leaves, sh.day_records, sh.max_depth, sh.hours, d.kib
            ));
        }
        if self.datasets.iter().any(|d| d.verify.is_some()) {
            out.push_str("\nSaved database checked against the input:\n\n");
            for d in &self.datasets {
                if let Some(v) = &d.verify {
                    out.push_str(&format!("- {}: {}\n", d.file, v));
                }
            }
        }
        out
    }
}

/// Numbers with precision that fits their size.
fn num(v: f64) -> String {
    if v >= 100.0 {
        format!("{v:.0}")
    } else if v >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_min_max() {
        let runs: Vec<RunMetrics> = [5.0, 1.0, 3.0, 4.0]
            .iter()
            .map(|&v| RunMetrics {
                startup_ms: v,
                ..Default::default()
            })
            .collect();
        let s = summarize(&runs);
        let startup = s.iter().find(|s| s.metric == "startup_ms").unwrap();
        assert_eq!((startup.median, startup.min, startup.max), (3.5, 1.0, 5.0));
        assert!(
            s.iter().all(|s| s.metric != "stats_open_ms"),
            "metrics no run has are left out"
        );
    }

    #[test]
    fn markdown_has_a_row_per_measured_metric() {
        let runs = vec![RunMetrics {
            startup_ms: 12.5,
            stats_open_ms: Some(40.0),
            ..Default::default()
        }];
        let report = Report {
            label: "cpp".into(),
            date: "2026-12-20".into(),
            exe: "procrastitracker.exe".into(),
            exe_kib: 284,
            machine: Machine::default(),
            settings: Settings {
                runs: 1,
                warmup: 0,
                idle_secs: 1,
                stats_window: true,
                reuse_data: false,
            },
            datasets: vec![DatasetResult {
                file: "3y.PT".into(),
                kib: 965,
                shape: Shape {
                    nodes: 1,
                    leaves: 1,
                    one_child: 0,
                    multi_child: 0,
                    day_records: 0,
                    max_depth: 1,
                    hours: 0.0,
                },
                summary: summarize(&runs),
                runs,
                verify: Some("identical".into()),
            }],
        };
        let md = report.to_markdown();
        assert!(
            md.contains("| Startup: launch to ready (ms) | 12.5 (12.5 – 12.5) |"),
            "{md}"
        );
        assert!(md.contains("Stats window: open to responsive"));
        assert!(md.contains("- 3y.PT: identical"));
    }
}
