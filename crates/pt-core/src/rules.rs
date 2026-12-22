//! Configured regular expressions for foreground samples.

use std::borrow::Cow;

use caseless::default_case_fold_str;
use regex::Regex;

use crate::{NodeId, Tree};

/// Maximum UTF-8 bytes kept from a foreground title.
const MAX_TITLE_BYTES: usize = 999;

/// The part of the original foreground sample an exclusion matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Program,
    Title,
}

/// How an auto-tag rule matches a node's own name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagMatch {
    Substring,
    Regex,
}

/// An exclusion, title rewrite or automatic tag as entered by the user.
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
    ActiveProgram {
        pattern: String,
    },
    Tag {
        mode: TagMatch,
        pattern: String,
        slot: usize,
    },
}

impl Rule {
    fn pattern(&self) -> &str {
        match self {
            Self::Rewrite { pattern, .. }
            | Self::Exclude { pattern, .. }
            | Self::Tag { pattern, .. }
            | Self::ActiveProgram { pattern } => pattern,
        }
    }
}

enum TagPattern {
    Substring(String),
    Regex(Regex),
}

/// Compile once when the rules change. Exclusions test the original sample first.
/// Rewrites then run in list order, so the next rule sees the previous result.
#[derive(Default)]
pub struct Rules {
    excludes: Vec<(Field, Regex)>,
    rewrites: Vec<(Regex, String)>,
    tags: Vec<(TagPattern, usize)>,
    active_programs: Vec<Regex>,
}

impl Rules {
    /// Compile all rules, identifying an invalid expression by its position.
    pub fn compile(rules: &[Rule]) -> Result<Self, String> {
        let mut compiled = Self::default();
        for (i, rule) in rules.iter().enumerate() {
            let pattern = rule.pattern();
            if pattern.is_empty() {
                return Err(format!("Rule {} needs a pattern.", i + 1));
            }
            if matches!(rule, Rule::Tag { slot: 0, .. }) {
                return Err(format!("Rule {} needs a tag.", i + 1));
            }
            if let Rule::Tag {
                mode: TagMatch::Substring,
                slot,
                ..
            } = rule
            {
                compiled
                    .tags
                    .push((TagPattern::Substring(default_case_fold_str(pattern)), *slot));
                continue;
            }
            let regex = Regex::new(pattern).map_err(|error| format!("Rule {}: {error}", i + 1))?;
            match rule {
                Rule::Rewrite { replacement, .. } => {
                    compiled.rewrites.push((regex, replacement.clone()));
                }
                Rule::Exclude { field, .. } => compiled.excludes.push((*field, regex)),
                Rule::Tag { slot, .. } => compiled.tags.push((TagPattern::Regex(regex), *slot)),
                Rule::ActiveProgram { .. } => compiled.active_programs.push(regex),
            }
        }
        Ok(compiled)
    }

    /// Whether there are configured programs that run while idle.
    pub fn has_active_programs(&self) -> bool {
        !self.active_programs.is_empty()
    }

    /// Whether this foreground program is configured to keep tracking active.
    pub fn active_program(&self, name: &str) -> bool {
        self.active_programs
            .iter()
            .any(|regex| regex.is_match(name))
    }

    /// Applies matching rules to existing untagged nodes. A node-level tag takes
    /// precedence over inherited tags. The first rule that matches wins.
    pub fn tag_existing(&self, tree: &mut Tree, tag_count: usize) {
        self.tag_new_nodes(tree, 1, tag_count);
    }

    /// Tags nodes added after a recording or merge, starting at the previous tree bound.
    /// Earlier IDs and explicit tags on new nodes are kept.
    pub fn tag_new_nodes(&self, tree: &mut Tree, first: usize, tag_count: usize) {
        if self.tags.is_empty() {
            return;
        }
        for index in first..tree.id_bound() {
            let id = NodeId(index as u32);
            let Some(node) = tree.get(id).filter(|node| node.tag() == 0) else {
                continue;
            };
            if let Some(slot) = self.tag_for_name(node.name(), tag_count) {
                tree.set_tag(id, slot);
            }
        }
    }

    /// The tag the first matching rule assigns to this node name.
    pub fn tag_for_name(&self, name: &str, tag_count: usize) -> Option<usize> {
        let mut folded = None;
        self.tags.iter().find_map(|(pattern, slot)| {
            if *slot >= tag_count {
                return None;
            }
            let matches = match pattern {
                TagPattern::Substring(needle) => folded
                    .get_or_insert_with(|| default_case_fold_str(name))
                    .contains(needle),
                TagPattern::Regex(regex) => regex.is_match(name),
            };
            matches.then_some(*slot)
        })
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
    fn auto_tags_existing_and_new_nodes_without_overwriting_tags() {
        use crate::{
            Database, Date,
            track::{Hit, LocalTime, record_foreground},
        };

        let mut db = Database::default();
        let parent = db.tree.insert_path(&["Mail"]);
        let tagged = db.tree.insert_path(&["Mail", "Notícias"]);
        let untagged = db.tree.insert_path(&["Mail", "Outbox"]);
        db.tree.set_tag(tagged, 3);
        db.settings.rules = vec![
            Rule::Tag {
                mode: TagMatch::Substring,
                pattern: "NOTÍCIAS".into(),
                slot: 1,
            },
            Rule::Tag {
                mode: TagMatch::Regex,
                pattern: "^(Mail|News .*)$".into(),
                slot: 2,
            },
            Rule::Tag {
                mode: TagMatch::Substring,
                pattern: "Mail".into(),
                slot: 4,
            },
        ];
        let rules = Rules::compile(&db.settings.rules).unwrap();
        rules.tag_existing(&mut db.tree, db.settings.tags.len());
        assert_eq!(db.tree.node(parent).tag(), 2);
        assert_eq!(db.tree.node(tagged).tag(), 3);
        assert_eq!(db.tree.effective_tag(untagged), 2);
        assert_eq!(
            rules.tag_for_name("Notícias", db.settings.tags.len()),
            Some(1)
        );

        let at = LocalTime::new(Date::from_ymd(2026, 12, 1).unwrap(), 10, 15).unwrap();
        let hit = Hit::Away {
            seconds: 10,
            ended_ago: 0,
        };
        let news = record_foreground(&mut db, &rules, "Mail", "", "News title", at, hit).unwrap();
        assert_eq!(db.tree.node(news).tag(), 2);
        db.tree.set_tag(news, 4);
        record_foreground(&mut db, &rules, "Mail", "", "News title", at, hit).unwrap();
        assert_eq!(db.tree.node(news).tag(), 4);

        let mut incoming = Database::default();
        let incoming_tagged = incoming.tree.insert_path(&["News import"]);
        incoming.tree.set_tag(incoming_tagged, 3);
        incoming.tree.insert_path(&["News other"]);
        let before = db.tree.id_bound();
        db.merge_in(&incoming);
        rules.tag_new_nodes(&mut db.tree, before, db.settings.tags.len());
        let imported = db.tree.find_path(&["News import"]).unwrap();
        let other = db.tree.find_path(&["News other"]).unwrap();
        assert_eq!(db.tree.node(imported).tag(), 3);
        assert_eq!(db.tree.node(other).tag(), 2);

        assert!(db.remove_tag(2));
        assert!(matches!(db.settings.rules[1], Rule::Tag { slot: 3, .. }));
        assert_eq!(db.settings.rules.len(), 2);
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
