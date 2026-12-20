//! Made-up words, titles, domains and file names for synthetic window titles.

use crate::rng::Rng;

const SYLLABLES: &[&str] = &[
    "ka", "lo", "mi", "ra", "ten", "dor", "vi", "sa", "pel", "qui", "bar", "zen", "ul", "tri",
    "mon", "fa", "ger", "ne", "shi", "wa", "lin", "tor", "ex", "ba", "cor", "da", "el", "fin",
    "go", "har", "is", "jun", "kel", "lum", "mar", "nor", "ob", "pra", "ros", "sel", "tu", "ven",
    "wy", "xa", "yor", "zu", "an", "bri", "cal", "dun",
];
const TLDS: &[&str] = &[
    "com", "com", "com", "org", "net", "io", "dev", "de", "co.uk", "app", "tv",
];
const CODE_EXTS: &[&str] = &[
    "rs", "cpp", "h", "py", "ts", "tsx", "json", "md", "toml", "js", "cs",
];
const TEXT_EXTS: &[&str] = &["txt", "log", "ini", "md", "csv", "xml"];

pub fn word(rng: &mut Rng) -> String {
    let n = rng.range(1, 3);
    (0..n).map(|_| *rng.pick(SYLLABLES)).collect()
}

pub fn capitalized(rng: &mut Rng) -> String {
    let w = word(rng);
    let mut chars = w.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => w,
    }
}

/// A few words, the first capitalized, the rest sometimes.
pub fn title(rng: &mut Rng, min_words: usize, max_words: usize) -> String {
    let n = rng.range(min_words, max_words);
    let mut words = vec![capitalized(rng)];
    for _ in 1..n {
        words.push(if rng.chance(0.4) {
            capitalized(rng)
        } else {
            word(rng)
        });
    }
    words.join(" ")
}

pub fn domain(rng: &mut Rng) -> String {
    let name = if rng.chance(0.3) {
        format!("{}{}", word(rng), word(rng))
    } else {
        word(rng)
    };
    format!("{name}.{}", rng.pick(TLDS))
}

pub fn person(rng: &mut Rng) -> String {
    format!("{} {}", capitalized(rng), capitalized(rng))
}

pub fn code_file(rng: &mut Rng) -> String {
    format!("{}.{}", word(rng), rng.pick(CODE_EXTS))
}

pub fn text_file(rng: &mut Rng) -> String {
    format!("{}_{}.{}", word(rng), word(rng), rng.pick(TEXT_EXTS))
}

pub fn exe(rng: &mut Rng) -> String {
    format!("{}{}", word(rng), word(rng))
}
