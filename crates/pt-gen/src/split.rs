//! How the C++ app turns a sample string into a path of node names.
//!
//! This mirrors `addtodatabase()` in `src/nodedb.h`. It moves to the core crate when
//! the tracker itself is ported; the generator needs it now so its trees take the same
//! shape real ones do.

/// The C++ `seperators[]`, in its order: when two start at the same place, the one
/// listed first wins (so `\\` beats `\` and `//` beats `/`).
pub const SEPARATORS: [&str; 8] = [" - ", " | ", " : ", " > ", "\\\\", "\\", "//", "/"];

/// Splits `"exe - url - title"` into node names: cut at the earliest separator,
/// drop empty pieces, strip one leading `[` and any trailing `*` and `]`.
pub fn split_sample(sample: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = sample;
    while !rest.is_empty() {
        let earliest = SEPARATORS
            .iter()
            .filter_map(|sep| rest.find(sep).map(|at| (at, sep.len())))
            .min_by_key(|&(at, _)| at);
        let head;
        (head, rest) = match earliest {
            Some((at, len)) => (&rest[..at], &rest[at + len..]),
            None => (rest, ""),
        };
        let head = head.strip_prefix('[').unwrap_or(head);
        let head = head.trim_end_matches(['*', ']']);
        if !head.is_empty() {
            parts.push(head);
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_addtodatabase() {
        assert_eq!(
            split_sample("chrome - github.com - Issue #12 · owner/repo - Google Chrome"),
            [
                "chrome",
                "github.com",
                "Issue #12 · owner",
                "repo",
                "Google Chrome"
            ]
        );
        assert_eq!(
            split_sample(r"notepad++ - C:\Users\dev\notes.txt - Notepad++"),
            ["notepad++", "C:", "Users", "dev", "notes.txt", "Notepad++"]
        );
        assert_eq!(
            split_sample(r"x - \\server\share"),
            ["x", "server", "share"]
        );
        assert_eq!(split_sample("a - b | c : d > e"), ["a", "b", "c", "d", "e"]);
        assert_eq!(split_sample("x - http://site"), ["x", "http:", "site"]);
    }

    #[test]
    fn trims_brackets_and_markers_and_skips_empties() {
        assert_eq!(split_sample("[Running] task]*"), ["Running] task"]);
        assert_eq!(
            split_sample("code - main.rs* - proj"),
            ["code", "main.rs", "proj"]
        );
        assert_eq!(split_sample(" - lead -  - trail - "), ["lead", "trail"]);
        assert_eq!(split_sample("[*]"), Vec::<&str>::new());
        assert_eq!(split_sample("explorer"), ["explorer"]);
        assert_eq!(split_sample(""), Vec::<&str>::new());
    }
}
