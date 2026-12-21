//! Configured regular expressions for foreground samples.

use std::borrow::Cow;

use regex::Regex;

/// Maximum UTF-8 bytes kept from a foreground title.
const MAX_TITLE_BYTES: usize = 999;

/// The part of the original foreground sample an exclusion matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Program,
    Title,
}

/// An exclusion or title rewrite as entered by the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rule {
    Rewrite {
        pattern: String,
        replacement: String,
    },
    Exclude {
        field: Field,
        pattern: String,
    },
}

impl Rule {
    fn pattern(&self) -> &str {
        match self {
            Self::Rewrite { pattern, .. } | Self::Exclude { pattern, .. } => pattern,
        }
    }
}

/// Compile once when the rules change. Exclusions test the original sample first.
/// Rewrites then run in list order, so the next rule sees the previous result.
#[derive(Default)]
pub struct Rules {
    excludes: Vec<(Field, Regex)>,
    rewrites: Vec<(Regex, String)>,
}

impl Rules {
    /// Compile all rules, identifying an invalid expression by its position.
    pub fn compile(rules: &[Rule]) -> Result<Self, String> {
        let mut compiled = Self::default();
        for (i, rule) in rules.iter().enumerate() {
            let pattern = rule.pattern();
            if pattern.is_empty() {
                return Err(format!("Rule {} needs a regular expression.", i + 1));
            }
            let regex = Regex::new(pattern).map_err(|error| format!("Rule {}: {error}", i + 1))?;
            match rule {
                Rule::Rewrite { replacement, .. } => {
                    compiled.rewrites.push((regex, replacement.clone()));
                }
                Rule::Exclude { field, .. } => compiled.excludes.push((*field, regex)),
            }
        }
        Ok(compiled)
    }

    /// Returns the title bounded for storage, or `None` if the sample should be discarded.
    pub fn title<'a>(&self, program: &str, original: &'a str) -> Option<Cow<'a, str>> {
        if self.excludes.iter().any(|(field, regex)| {
            regex.is_match(match field {
                Field::Program => program,
                Field::Title => original,
            })
        }) {
            return None;
        }
        let mut title = Cow::Borrowed(original);
        for (regex, replacement) in &self.rewrites {
            // Replace the first match per rule. This keeps repeated zero-width matches
            // from expanding the entire title at once.
            if let Cow::Owned(mut rewritten) = regex.replace(&title, replacement.as_str()) {
                // Bound growth across rules and leave UTF-8 characters whole.
                rewritten.truncate(title_end(&rewritten));
                title = Cow::Owned(rewritten);
            }
        }
        if let Cow::Borrowed(title) = title {
            return Some(Cow::Borrowed(&title[..title_end(title)]));
        }
        Some(title)
    }
}

fn title_end(title: &str) -> usize {
    let mut end = title.len().min(MAX_TITLE_BYTES);
    while !title.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{split::split_sample, track::sample_text};

    #[test]
    fn excludes_the_original_sample_and_rewrites_before_splitting() {
        let rules = Rules::compile(&[
            Rule::Rewrite {
                pattern: ".* - YouTube$".into(),
                replacement: "YouTube".into(),
            },
            Rule::Rewrite {
                pattern: "^GitHub: (.+)$".into(),
                replacement: "GitHub - $1".into(),
            },
            Rule::Exclude {
                field: Field::Program,
                pattern: "^secret$".into(),
            },
            Rule::Exclude {
                field: Field::Title,
                pattern: "Private".into(),
            },
        ])
        .unwrap();
        assert!(rules.title("secret", "Other").is_none());
        assert!(rules.title("chrome", "Private - YouTube").is_none());
        let title = rules.title("chrome", "My film - YouTube").unwrap();
        let text = sample_text("chrome", "youtube.com", &title);
        assert_eq!(split_sample(&text), ["chrome", "youtube.com", "YouTube"]);
        assert_eq!(
            rules.title("app", "GitHub: project").unwrap(),
            "GitHub - project"
        );
        assert_eq!(rules.title("app", "Untitled").unwrap(), "Untitled");
    }

    #[test]
    fn checks_exclusions_before_shortening_titles_for_storage() {
        let rules = Rules::compile(&[Rule::Exclude {
            field: Field::Title,
            pattern: " - Private$".into(),
        }])
        .unwrap();
        let long_title = "é".repeat(MAX_TITLE_BYTES);
        let private_title = format!("{long_title} - Private");
        assert!(rules.title("app", &private_title).is_none());
        let public = rules.title("app", &long_title).unwrap();
        assert_eq!(public.len(), MAX_TITLE_BYTES - 1);
    }

    #[test]
    fn invalid_regex_reports_the_rule() {
        let invalid = Rule::Exclude {
            field: Field::Title,
            pattern: "(".into(),
        };
        assert!(Rules::compile(&[invalid]).err().unwrap().contains("Rule 1"));
    }
}
