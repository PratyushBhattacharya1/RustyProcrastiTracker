use std::collections::HashMap;

use crate::{Database, Rgb, Tag};

impl Database {
    /// Adds a distinct, nonempty tag and returns its slot.
    pub fn add_tag(&mut self, name: &str, color: Rgb) -> Option<usize> {
        let name = name.trim();
        if name.is_empty() || self.settings.tags.iter().any(|tag| tag.name == name) {
            return None;
        }
        let index = self.settings.tags.len();
        self.settings.tags.push(Tag {
            name: name.into(),
            color,
            daily_limit: 0,
        });
        Some(index)
    }

    /// Changes a tag's name. Empty names and duplicate names are refused.
    pub fn rename_tag(&mut self, index: usize, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty()
            || self
                .settings
                .tags
                .iter()
                .enumerate()
                .any(|(i, tag)| i != index && tag.name == name)
        {
            return false;
        }
        let Some(tag) = self.settings.tags.get_mut(index) else {
            return false;
        };
        tag.name = name.into();
        true
    }

    /// Removes a tag and shifts the references to later tags with their entries.
    /// Nodes that had the deleted tag inherit from their parent again.
    pub fn remove_tag(&mut self, index: usize) -> bool {
        if index == 0 || index >= self.settings.tags.len() {
            return false;
        }
        self.settings.tags.remove(index);
        self.settings.rules.retain_mut(|rule| {
            if let crate::rules::Rule::Tag { slot, .. } = rule {
                match (*slot).cmp(&index) {
                    std::cmp::Ordering::Less => {}
                    std::cmp::Ordering::Equal => return false,
                    std::cmp::Ordering::Greater => *slot -= 1,
                }
            }
            true
        });
        self.tree.remap_tags(|tag| match tag.cmp(&index) {
            std::cmp::Ordering::Less => tag,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => tag - 1,
        });
        true
    }

    /// Adds another database's time using exact tag names to find matching tags.
    /// Existing names keep their local colors, and no limits come along. Incoming slot zero always maps to zero.
    pub fn merge_in(&mut self, other: &Database) {
        let local = &mut self.settings.tags;
        let mut names = HashMap::new();
        for (index, tag) in local.iter().enumerate().skip(1) {
            names.entry(tag.name.clone()).or_insert(index);
        }
        let mut slots = vec![0];
        for tag in other.settings.tags.iter().skip(1) {
            let index = *names.entry(tag.name.clone()).or_insert_with(|| {
                let index = local.len();
                local.push(Tag {
                    daily_limit: 0,
                    ..tag.clone()
                });
                index
            });
            slots.push(index);
        }
        self.tree.merge_tagged_tree(&other.tree, &slots);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Date, Day,
        stats::{Filter, accumulate, graph},
    };

    #[test]
    fn removing_a_tag_remaps_later_slots_and_restores_inheritance() {
        let mut db = Database::default();
        let color = Rgb::new(1, 2, 3);
        let removed = db.add_tag("Delete me", color).unwrap();
        for i in 0..300 {
            db.add_tag(&format!("Project {i}"), color).unwrap();
        }
        let kept = db.add_tag("Keep me", color).unwrap();
        assert!(kept > 255);
        assert_eq!(db.add_tag("Keep me", color), None);
        assert!(!db.rename_tag(kept, "work"));
        assert!(db.rename_tag(kept, "A retained project"));

        let parent = db.tree.insert_path(&["app"]);
        let child = db.tree.insert_path(&["app", "document"]);
        db.tree.set_tag(parent, kept);
        db.tree.set_tag(child, removed);
        db.tree.clear_changes();
        assert!(!db.remove_tag(0));
        assert!(db.remove_tag(removed));
        assert_eq!(db.tree.node(child).tag(), 0);
        assert_eq!(db.tree.effective_tag(child), kept - 1);
        assert_eq!(db.tree.changes().nodes().count(), 2);

        let date = Date::from_ymd(2021, 1, 2).unwrap();
        let mut day = Day::new(date);
        day.active_seconds = 500;
        db.tree.add_day(child, day);
        let acc = accumulate(
            &db.tree,
            &Filter {
                first: date,
                last: date,
                tags: crate::stats::TagFilter {
                    include: [kept - 1].into(),
                    ..Default::default()
                },
                ..Filter::default()
            },
        );
        assert_eq!(acc.tags(parent).collect::<Vec<_>>(), [(kept - 1, 500)]);
        assert_eq!(
            graph::bars(acc.days(), graph::Period::Day)[0].tags_by_time(),
            [(kept - 1, 500)]
        );
    }

    #[test]
    fn merging_uses_names_and_keeps_existing_assignments_and_colors() {
        let local_color = Rgb::new(0, 0, 200);
        let source_color = Rgb::new(200, 0, 0);
        let mut local = Database::default();
        let local_project = local.add_tag("Project", local_color).unwrap();
        let shared = local.tree.insert_path(&["shared"]);
        local.tree.set_tag(shared, 1);

        let mut source = Database::default();
        let new = source.add_tag("New project", source_color).unwrap();
        let source_project = source.add_tag("Project", source_color).unwrap();
        assert_ne!(local_project, source_project);
        let source_shared = source.tree.insert_path(&["shared"]);
        source.tree.set_tag(source_shared, source_project);
        source.tree.insert_path(&["shared", "new child"]);
        let incoming = source.tree.insert_path(&["incoming"]);
        source.tree.set_tag(incoming, new);

        local.merge_in(&source);
        assert_eq!(local.tree.node(shared).tag(), 1);
        let child = local.tree.find_path(&["shared", "new child"]).unwrap();
        assert_eq!(local.tree.effective_tag(child), local_project);
        assert_eq!(local.settings.tags[local_project].color, local_color);
        let incoming = local.tree.find_path(&["incoming"]).unwrap();
        let incoming_tag = &local.settings.tags[local.tree.node(incoming).tag()];
        assert_eq!(incoming_tag.name, "New project");
        assert_eq!(incoming_tag.color, source_color);
    }
}
