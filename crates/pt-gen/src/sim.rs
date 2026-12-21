//! The usage model: a simulated person using apps, sites, files and chats day by day,
//! sampled into a tree the way the C++ app would build it.

use std::collections::HashMap;

use pt_legacy::{DEFAULT_PREFS, Database, Day, DayStamp, Node, cull, pref};

use crate::names;
use crate::rng::Rng;
use pt_core::split::split_sample;

/// Ready-made sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// A month: quick enough for unit tests.
    Tiny,
    /// One year.
    Year,
    /// Three years, sized after the "3 year stats" in upstream's TODO list (`docs/TODO.txt`)
    /// (about 12k nodes and 60k day records).
    ThreeYears,
    /// Ten times the three-year database in nodes and day records, for scaling: ten
    /// years of three machines merged into one database, the way the C++ app's "merge
    /// in database" feature combines computers.
    TenX,
}

impl Preset {
    pub const ALL: [Preset; 4] = [Preset::Tiny, Preset::Year, Preset::ThreeYears, Preset::TenX];

    pub fn name(self) -> &'static str {
        match self {
            Preset::Tiny => "tiny",
            Preset::Year => "1y",
            Preset::ThreeYears => "3y",
            Preset::TenX => "10x",
        }
    }

    pub fn parse(s: &str) -> Option<Preset> {
        Preset::ALL.into_iter().find(|p| p.name() == s)
    }

    pub fn config(self, seed: u64, end: DayStamp) -> Config {
        let (days, machines, novelty) = match self {
            Preset::Tiny => (30, 1, NOVELTY),
            Preset::Year => (365, 1, NOVELTY),
            Preset::ThreeYears => (1095, 1, NOVELTY),
            Preset::TenX => (3650, 3, NOVELTY),
        };
        Config {
            seed,
            days,
            end,
            machines,
            novelty,
        }
    }
}

/// Novelty for every preset, calibrated so the three-year preset matches upstream's
/// "3 year stats" (12k nodes: 5k leaves, 6.5k one-child, 500 multi-child; 60k day
/// records). With it the ten-year, three-machine preset comes out ten times as big.
const NOVELTY: f64 = 0.4;

/// What to generate.
#[derive(Clone, Debug)]
pub struct Config {
    pub seed: u64,
    /// Days to simulate, ending at `end`.
    pub days: u32,
    /// The last simulated day.
    pub end: DayStamp,
    /// Computers whose use is simulated separately and merged into one database.
    pub machines: u32,
    /// Scales how often new sites, pages, files, songs and so on turn up. More novelty
    /// means more nodes for the same number of days.
    pub novelty: f64,
}

/// Simulates `config.days` days of use and returns the database the C++ app would have
/// saved, after one load: short leaf days are already culled, so loading the file in
/// the C++ app changes nothing.
///
/// The day-to-day pattern depends only on the day's position in the run, not on its
/// date, so the same seed gives the same tree and totals whatever `end` is.
///
/// # Panics
/// If the simulated range would start before 2000 (the earliest a `.PT` file can hold).
pub fn generate(config: &Config) -> Database {
    let start = config
        .end
        .add_days(-(i64::from(config.days) - 1))
        .expect("the simulated days must lie between 2000 and 2127");
    let mut items = Vec::new();
    let mut tags = HashMap::new();
    for machine in 0..config.machines.max(1) {
        let rng = match machine {
            0 => Rng::new(config.seed),
            m => Rng::new(config.seed).fork(u64::from(m)),
        };
        let mut world = World::new(config, rng);
        for day in 0..config.days {
            world.simulate_day(day);
        }
        for app in &world.apps {
            tags.entry(app.exe.clone()).or_insert(app.tag);
        }
        items.extend(world.items);
    }
    let mut db = Database {
        root: build_tree(&items, &tags, Rng::new(config.seed).fork(0x7a65), start),
        ..Database::default()
    };
    cull::apply_load_culling(&mut db.root, DEFAULT_PREFS[pref::CULL]);
    db
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    BrowserWithUrl,
    BrowserNoUrl,
    Code,
    VisualStudio,
    PathEditor,
    Terminal,
    Office,
    Mail,
    Discord,
    Slack,
    Teams,
    Explorer,
    Music,
    Video,
    Game,
    Fixed,
}

impl Kind {
    /// Per active second: keys, left clicks, right clicks, wheel notches, and the share
    /// of time that counts as semi-idle.
    fn rates(self) -> (f64, f64, f64, f64, f64) {
        match self {
            Kind::BrowserWithUrl | Kind::BrowserNoUrl => (0.4, 0.15, 0.01, 0.6, 0.30),
            Kind::Code | Kind::VisualStudio | Kind::PathEditor => (2.0, 0.08, 0.01, 0.15, 0.15),
            Kind::Terminal => (1.5, 0.03, 0.01, 0.05, 0.25),
            Kind::Office | Kind::Mail => (1.2, 0.2, 0.02, 0.3, 0.20),
            Kind::Discord | Kind::Slack | Kind::Teams => (1.0, 0.12, 0.01, 0.2, 0.35),
            Kind::Explorer | Kind::Fixed => (0.1, 0.35, 0.04, 0.15, 0.20),
            Kind::Game => (1.2, 1.0, 0.3, 0.1, 0.10),
            Kind::Video => (0.01, 0.01, 0.0, 0.0, 0.90),
            Kind::Music => (0.05, 0.05, 0.0, 0.0, 0.80),
        }
    }
}

/// exe, kind, weekday weight, weekend weight, tag, title suffix.
const APPS: &[(&str, Kind, f64, f64, i32, &str)] = &[
    (
        "chrome",
        Kind::BrowserWithUrl,
        26.0,
        30.0,
        3,
        "Google Chrome",
    ),
    (
        "firefox",
        Kind::BrowserNoUrl,
        6.0,
        7.0,
        3,
        "Mozilla Firefox",
    ),
    (
        "msedge",
        Kind::BrowserWithUrl,
        3.0,
        3.0,
        3,
        "Microsoft\u{200b} Edge",
    ),
    ("code", Kind::Code, 14.0, 4.0, 1, "Visual Studio Code"),
    (
        "devenv",
        Kind::VisualStudio,
        5.0,
        1.0,
        1,
        "Microsoft Visual Studio",
    ),
    ("notepad++", Kind::PathEditor, 2.0, 1.0, 0, "Notepad++"),
    ("windowsterminal", Kind::Terminal, 5.0, 1.5, 1, ""),
    ("winword", Kind::Office, 3.0, 0.5, 6, "Word"),
    ("excel", Kind::Office, 3.0, 0.5, 6, "Excel"),
    (
        "acrord32",
        Kind::Office,
        1.5,
        0.5,
        6,
        "Adobe Acrobat Reader (64-bit)",
    ),
    ("outlook", Kind::Mail, 4.0, 0.5, 5, "Outlook"),
    ("discord", Kind::Discord, 4.0, 8.0, 5, "Discord"),
    ("slack", Kind::Slack, 5.0, 0.5, 5, "Slack"),
    ("ms-teams", Kind::Teams, 2.0, 0.2, 5, "Microsoft Teams"),
    ("explorer", Kind::Explorer, 4.0, 3.0, 0, ""),
    ("spotify", Kind::Music, 3.0, 3.0, 4, ""),
    ("vlc", Kind::Video, 1.0, 4.0, 4, "VLC media player"),
    ("taskmgr", Kind::Fixed, 0.4, 0.3, 0, "Task Manager"),
    ("searchhost", Kind::Fixed, 0.6, 0.5, 0, "Search"),
    ("systemsettings", Kind::Fixed, 0.3, 0.3, 0, "Settings"),
];

/// A second-level grouping inside an app (a site, project, server, artist...) and the
/// items under it (pages, files, channels, songs...).
struct Group {
    name: String,
    /// A display name that goes with the group, such as a site's name.
    label: String,
    /// Which title pattern the group's items follow.
    style: usize,
    items: Vec<String>,
}

struct App {
    exe: String,
    kind: Kind,
    weekday: f64,
    weekend: f64,
    tag: i32,
    suffix: String,
    /// Days (positions in the run) the app is in use; games and odd tools come and go.
    first_day: u32,
    last_day: u32,
    groups: Vec<Group>,
    /// People to message directly, for chat apps.
    people: Vec<String>,
}

#[derive(Clone, Copy, Default)]
struct Agg {
    first_minute: u16,
    seconds: u32,
    semi_idle: u32,
    keys: i32,
    left: i32,
    right: i32,
    wheel: i32,
}

/// One distinct sample string and the time recorded on it, per day of the run.
struct Item {
    sample: String,
    days: Vec<(u32, Agg)>,
}

struct World {
    rng: Rng,
    novelty: f64,
    apps: Vec<App>,
    user_domain: String,
    items: Vec<Item>,
    item_index: HashMap<String, usize>,
}

impl World {
    fn new(config: &Config, mut rng: Rng) -> World {
        let mut apps: Vec<App> = APPS
            .iter()
            .map(|&(exe, kind, weekday, weekend, tag, suffix)| App {
                exe: exe.to_string(),
                kind,
                weekday,
                weekend,
                tag,
                suffix: suffix.to_string(),
                first_day: 0,
                last_day: u32::MAX,
                groups: Vec::new(),
                people: Vec::new(),
            })
            .collect();
        // Games get played for a few weeks or months at a time.
        let games = 4 + (config.days / 90) as usize;
        for _ in 0..games {
            let first_day = rng.below(config.days as usize) as u32;
            let span = rng.lognormal(60.0, 0.8).clamp(7.0, 400.0) as u32;
            apps.push(App {
                exe: names::exe(&mut rng),
                kind: Kind::Game,
                weekday: 0.8,
                weekend: 5.0,
                tag: 2,
                suffix: names::title(&mut rng, 1, 3),
                first_day,
                last_day: first_day + span,
                groups: Vec::new(),
                people: Vec::new(),
            });
        }
        let user_domain = names::domain(&mut rng);
        World {
            rng,
            novelty: config.novelty,
            apps,
            user_domain,
            items: Vec::new(),
            item_index: HashMap::new(),
        }
    }

    fn simulate_day(&mut self, day: u32) {
        // Now and then some new tool gets used for a day or two.
        if self.rng.chance(0.03 * self.novelty) {
            let exe = names::exe(&mut self.rng);
            let suffix = names::title(&mut self.rng, 1, 3);
            self.apps.push(App {
                exe,
                kind: Kind::Fixed,
                weekday: 0.6,
                weekend: 0.6,
                tag: 0,
                suffix,
                first_day: day,
                last_day: day + self.rng.below(3) as u32,
                groups: Vec::new(),
                people: Vec::new(),
            });
        }

        let weekend = day % 7 >= 5;
        if !self.rng.chance(if weekend { 0.75 } else { 0.93 }) {
            return;
        }
        let hours = self
            .rng
            .normal(if weekend { 3.0 } else { 6.5 }, 1.5)
            .clamp(0.2, 14.0);
        let target = (hours * 3600.0) as u32;
        let mut minute = self
            .rng
            .normal(if weekend { 630.0 } else { 510.0 }, 60.0)
            .clamp(300.0, 900.0);

        let weights: Vec<(usize, f64)> = self
            .apps
            .iter()
            .enumerate()
            .filter(|(_, a)| (a.first_day..=a.last_day).contains(&day))
            .map(|(i, a)| (i, if weekend { a.weekend } else { a.weekday }))
            .collect();
        let total: f64 = weights.iter().map(|w| w.1).sum();

        let mut used = 0;
        while used < target && minute < 23.0 * 60.0 + 55.0 {
            let mut pick = self.rng.f64() * total;
            let app = weights.iter().find(|&&(_, w)| {
                pick -= w;
                pick < 0.0
            });
            let app = app
                .unwrap_or_else(|| weights.last().expect("built-in apps are always active"))
                .0;
            // Samples come every 5 seconds, so time is recorded in steps of 5.
            let secs = self.rng.lognormal(150.0, 1.1).clamp(5.0, 7200.0) as u32;
            let secs = secs.div_ceil(5) * 5;
            let sample = self.sample(app);
            self.record(sample, day, minute as u16, secs, self.apps[app].kind);
            used += secs;
            minute += f64::from(secs) / 60.0;
            let gap = self.rng.f64();
            if gap > 0.95 {
                minute += self.rng.range(30, 90) as f64;
            } else if gap > 0.7 {
                minute += self.rng.range(1, 10) as f64;
            }
        }
    }

    fn record(&mut self, sample: String, day: u32, minute: u16, secs: u32, kind: Kind) {
        let (keys, left, right, wheel, semi) = kind.rates();
        let s = f64::from(secs);
        let rng = &mut self.rng;
        let add = Agg {
            first_minute: minute,
            seconds: secs,
            semi_idle: ((s * semi * rng.jitter(0.5)).min(s) as u32) / 5 * 5,
            keys: (s * keys * rng.jitter(0.5)) as i32,
            left: (s * left * rng.jitter(0.5)) as i32,
            right: (s * right * rng.jitter(0.5)) as i32,
            wheel: (s * wheel * rng.jitter(0.5)) as i32,
        };
        let index = match self.item_index.get(&sample) {
            Some(&i) => i,
            None => {
                self.item_index.insert(sample.clone(), self.items.len());
                self.items.push(Item {
                    sample,
                    days: Vec::new(),
                });
                self.items.len() - 1
            }
        };
        let days = &mut self.items[index].days;
        match days.last_mut() {
            Some((d, agg)) if *d == day => {
                agg.seconds += add.seconds;
                agg.semi_idle += add.semi_idle;
                agg.keys += add.keys;
                agg.left += add.left;
                agg.right += add.right;
                agg.wheel += add.wheel;
            }
            _ => days.push((day, add)),
        }
    }

    /// The sample string for one session of an app: `"exe - url - title"` as the C++
    /// app would put it together.
    fn sample(&mut self, app: usize) -> String {
        let nov = self.novelty;
        let user_domain = self.user_domain.clone();
        let rng = &mut self.rng;
        let a = &mut self.apps[app];
        let (exe, suffix, kind) = (a.exe.clone(), a.suffix.clone(), a.kind);
        match kind {
            Kind::BrowserWithUrl | Kind::BrowserNoUrl => {
                let g = choose(rng, &mut a.groups, 0.04 * nov, |r| {
                    let name = names::domain(r);
                    let label = names::capitalized(r);
                    Group {
                        name,
                        label,
                        style: r.below(6),
                        items: Vec::new(),
                    }
                });
                let g = &mut a.groups[g];
                let p_new = [0.5, 0.3, 0.1, 0.25, 0.7, 0.15][g.style] * nov;
                let (style, label, domain) = (g.style, g.label.clone(), g.name.clone());
                let page = choose(rng, &mut g.items, p_new, |r| match style {
                    0 => format!("{} - {label}", names::title(r, 2, 6)),
                    1 if r.chance(0.5) => format!("{}/{}", names::word(r), names::word(r)),
                    1 => format!(
                        "Issue #{} · {}/{}",
                        r.range(1, 5000),
                        names::word(r),
                        names::word(r)
                    ),
                    2 => format!(
                        "Inbox ({}) - {}@{domain} - {label}",
                        r.range(1, 40),
                        names::word(r)
                    ),
                    3 => format!("{} - {label}", names::title(r, 1, 4)),
                    4 => format!("{} - {label} Search", names::title(r, 1, 4).to_lowercase()),
                    _ => names::title(r, 1, 5),
                });
                let page = &g.items[page];
                if kind == Kind::BrowserWithUrl {
                    format!("{exe} - {domain} - {page} - {suffix}")
                } else {
                    // Firefox gives no URL, and ends its titles with an em dash, which
                    // isn't a separator.
                    format!("{exe} - {page} \u{2014} {suffix}")
                }
            }
            Kind::Code => {
                let g = choose(rng, &mut a.groups, 0.006 * nov, |r| group(names::word(r)));
                let g = &mut a.groups[g];
                let file = choose(rng, &mut g.items, 0.1 * nov, names::code_file);
                let dirty = if rng.chance(0.12) { "\u{25cf} " } else { "" };
                format!("{exe} - {dirty}{} - {} - {suffix}", g.items[file], g.name)
            }
            Kind::VisualStudio => {
                let g = choose(rng, &mut a.groups, 0.01 * nov, |r| {
                    group(names::capitalized(r))
                });
                let state = *rng.pick(&["", "", " (Running)", " (Debugging)"]);
                format!("{exe} - {}{state} - {suffix}", a.groups[g].name)
            }
            Kind::PathEditor => {
                let g = choose(rng, &mut a.groups, 0.05 * nov, |r| {
                    group(format!(
                        r"C:\Users\dev\{}\{}",
                        names::capitalized(r),
                        names::word(r)
                    ))
                });
                let g = &mut a.groups[g];
                let file = choose(rng, &mut g.items, 0.25 * nov, names::text_file);
                let dirty = if rng.chance(0.1) { "*" } else { "" };
                format!(r"{exe} - {dirty}{}\{} - {suffix}", g.name, g.items[file])
            }
            Kind::Terminal => {
                if rng.chance(0.15) {
                    let shell = *rng.pick(&[
                        "Windows PowerShell",
                        "Command Prompt",
                        "Administrator: Windows PowerShell",
                    ]);
                    return format!("{exe} - {shell}");
                }
                let g = choose(rng, &mut a.groups, 0.01 * nov, |r| {
                    group(format!("dev@{}", names::word(r)))
                });
                let g = &mut a.groups[g];
                let dir = choose(rng, &mut g.items, 0.1 * nov, |r| {
                    if r.chance(0.5) {
                        format!("~/{}", names::word(r))
                    } else {
                        format!("~/{}/{}", names::word(r), names::word(r))
                    }
                });
                format!("{exe} - {}: {}", g.name, g.items[dir])
            }
            Kind::Office => {
                let ext = match suffix.as_str() {
                    "Word" => "docx",
                    "Excel" => "xlsx",
                    _ => "pdf",
                };
                let g = choose(rng, &mut a.groups, 0.15 * nov, |r| {
                    group(format!("{}.{ext}", names::title(r, 1, 3)))
                });
                format!("{exe} - {} - {suffix}", a.groups[g].name)
            }
            Kind::Mail => {
                if a.groups.is_empty() {
                    for folder in ["Inbox", "Sent Items", "Drafts"] {
                        a.groups.push(group(folder.to_string()));
                    }
                }
                let g = choose(rng, &mut a.groups, 0.01 * nov, |r| {
                    group(names::capitalized(r))
                });
                format!(
                    "{exe} - {} - dev@{user_domain} - {suffix}",
                    a.groups[g].name
                )
            }
            Kind::Discord => {
                if rng.chance(0.25) {
                    let who = choose(rng, &mut a.people, 0.05 * nov, |r| {
                        format!("@{}", names::word(r))
                    });
                    return format!("{exe} - {} - {suffix}", a.people[who]);
                }
                let g = choose(rng, &mut a.groups, 0.02 * nov, |r| {
                    group(names::title(r, 1, 2))
                });
                let g = &mut a.groups[g];
                let ch = choose(rng, &mut g.items, 0.05 * nov, |r| {
                    format!("#{}", names::word(r))
                });
                format!("{exe} - {} | {} - {suffix}", g.items[ch], g.name)
            }
            Kind::Slack => {
                let g = choose(rng, &mut a.groups, 0.003 * nov, |r| {
                    group(names::capitalized(r))
                });
                let g = &mut a.groups[g];
                let ch = choose(rng, &mut g.items, 0.03 * nov, names::word);
                format!("{exe} - {} (Channel) - {} - {suffix}", g.items[ch], g.name)
            }
            Kind::Teams => {
                let who = choose(rng, &mut a.people, 0.03 * nov, names::person);
                format!("{exe} - Chat | {} | {suffix}", a.people[who])
            }
            Kind::Explorer => {
                if rng.chance(0.1) {
                    return exe;
                }
                if a.groups.is_empty() {
                    for folder in ["Downloads", "Documents", "Desktop", "Pictures"] {
                        a.groups.push(group(folder.to_string()));
                    }
                }
                let g = choose(rng, &mut a.groups, 0.05 * nov, |r| {
                    group(names::capitalized(r))
                });
                format!("{exe} - {}", a.groups[g].name)
            }
            Kind::Music => {
                if rng.chance(0.1) {
                    return format!("{exe} - Spotify Premium");
                }
                let g = choose(rng, &mut a.groups, 0.08 * nov, |r| {
                    let name = if r.chance(0.5) {
                        names::person(r)
                    } else {
                        names::title(r, 1, 3)
                    };
                    group(name)
                });
                let g = &mut a.groups[g];
                let song = choose(rng, &mut g.items, 0.35 * nov, |r| names::title(r, 1, 5));
                format!("{exe} - {} - {}", g.name, g.items[song])
            }
            Kind::Video => {
                let g = choose(rng, &mut a.groups, 0.3 * nov, |r| {
                    let ext = *r.pick(&["mkv", "mp4"]);
                    group(format!("{}.{ext}", names::title(r, 1, 4)))
                });
                format!("{exe} - {} - {suffix}", a.groups[g].name)
            }
            Kind::Game if rng.chance(0.05) => exe,
            Kind::Game | Kind::Fixed => format!("{exe} - {suffix}"),
        }
    }
}

/// Turns the recorded samples into the tree the C++ app would have built.
fn build_tree(items: &[Item], tags: &HashMap<String, i32>, mut rng: Rng, start: DayStamp) -> Node {
    struct Building {
        name: String,
        children: Vec<usize>,
        index: HashMap<String, usize>,
        days: Vec<(u32, Agg)>,
        tag: i32,
        hidden: bool,
    }
    let new = |name: &str| Building {
        name: name.to_string(),
        children: Vec::new(),
        index: HashMap::new(),
        days: Vec::new(),
        tag: 0,
        hidden: false,
    };
    let mut nodes = vec![new("(root)")];
    for item in items {
        let mut at = 0;
        for (depth, part) in split_sample(&item.sample).into_iter().enumerate() {
            at = match nodes[at].index.get(part) {
                Some(&child) => child,
                None => {
                    let child = nodes.len();
                    let mut node = new(part);
                    if depth == 0 {
                        node.tag = tags.get(part).copied().unwrap_or(0);
                    } else {
                        // Some sites and projects get tags of their own, a few get hidden.
                        if depth == 1 && rng.chance(0.12) {
                            node.tag = *rng.pick(&[1, 1, 7, 8, 9]);
                        }
                        node.hidden = rng.chance(0.003);
                    }
                    nodes.push(node);
                    nodes[at].children.push(child);
                    nodes[at].index.insert(part.to_string(), child);
                    child
                }
            };
        }
        let days = &mut nodes[at].days;
        for &(day, add) in &item.days {
            match days.iter_mut().find(|(d, _)| *d == day) {
                Some((_, agg)) => {
                    agg.first_minute = agg.first_minute.min(add.first_minute);
                    agg.seconds += add.seconds;
                    agg.semi_idle += add.semi_idle;
                    agg.keys += add.keys;
                    agg.left += add.left;
                    agg.right += add.right;
                    agg.wheel += add.wheel;
                }
                None => days.push((day, add)),
            }
        }
    }

    fn convert(nodes: &[Building], at: usize, start: DayStamp) -> Node {
        let b = &nodes[at];
        let mut days: Vec<Day> = b
            .days
            .iter()
            .map(|&(day, a)| Day {
                day: start
                    .add_days(i64::from(day))
                    .expect("checked when the run started"),
                first_minute: a.first_minute,
                active_seconds: a.seconds,
                semi_idle_seconds: a.semi_idle,
                keys: a.keys,
                left_clicks: a.left,
                right_clicks: a.right,
                scroll_wheel: a.wheel,
            })
            .collect();
        // The C++ app keeps the newest day first.
        days.sort_by_key(|d| std::cmp::Reverse(d.day));
        Node {
            name: b.name.clone().into_bytes(),
            tag: b.tag,
            hidden: b.hidden,
            days,
            children: b
                .children
                .iter()
                .map(|&c| convert(nodes, c, start))
                .collect(),
        }
    }
    convert(&nodes, 0, start)
}

fn group(name: String) -> Group {
    Group {
        name,
        label: String::new(),
        style: 0,
        items: Vec::new(),
    }
}

/// Picks something from a pool that grows over time: with chance `p_new` (or when the
/// pool is empty) a new entry made by `make`, otherwise an existing one, usually a
/// popular (early) one, sometimes a recent one. Returns its index.
fn choose<T>(
    rng: &mut Rng,
    pool: &mut Vec<T>,
    p_new: f64,
    make: impl FnOnce(&mut Rng) -> T,
) -> usize {
    if pool.is_empty() || rng.chance(p_new.min(0.95)) {
        pool.push(make(rng));
        return pool.len() - 1;
    }
    let i = rng.popular_index(pool.len());
    if rng.chance(0.4) {
        pool.len() - 1 - i
    } else {
        i
    }
}
