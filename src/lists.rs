//! The person's own lists on this PC: Favorites, Watch again and Gave up
//! (same lists and rules as the web and TV apps). "Gave up" titles stay out
//! of the recommendations.

use serde::{Deserialize, Serialize};

pub const LISTS: [&str; 3] = ["favorites", "rewatch", "abandoned"];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub poster: Option<String>,
    #[serde(rename = "addedAt")]
    pub added_at: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Lists {
    pub favorites: Vec<Entry>,
    pub rewatch: Vec<Entry>,
    pub abandoned: Vec<Entry>,
}

impl Lists {
    pub fn get(&self, list: &str) -> &Vec<Entry> {
        match list {
            "favorites" => &self.favorites,
            "rewatch" => &self.rewatch,
            _ => &self.abandoned,
        }
    }

    fn get_mut(&mut self, list: &str) -> &mut Vec<Entry> {
        match list {
            "favorites" => &mut self.favorites,
            "rewatch" => &mut self.rewatch,
            _ => &mut self.abandoned,
        }
    }

    pub fn contains(&self, list: &str, id: &str) -> bool {
        self.get(list).iter().any(|e| e.id == id)
    }

    /// Adds or removes; "watch again" and "gave up" exclude each other.
    pub fn toggle(&mut self, list: &str, entry: Entry) {
        if !LISTS.contains(&list) {
            return;
        }
        if self.contains(list, &entry.id) {
            self.get_mut(list).retain(|e| e.id != entry.id);
            return;
        }
        let opposite = match list {
            "abandoned" => Some("rewatch"),
            "rewatch" => Some("abandoned"),
            _ => None,
        };
        if let Some(other) = opposite {
            self.get_mut(other).retain(|e| e.id != entry.id);
        }
        self.get_mut(list).insert(0, entry);
    }
}

pub fn load() -> Lists {
    crate::store::load("lists")
}

pub fn toggle(list: &str, entry: Entry) -> Lists {
    let mut lists = load();
    lists.toggle(list, entry);
    crate::store::save("lists", &lists);
    lists
}

pub fn abandoned_ids() -> Vec<String> {
    load().abandoned.into_iter().map(|e| e.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> Entry {
        Entry { id: id.into(), kind: "movie".into(), name: id.into(), poster: None, added_at: 0 }
    }

    #[test]
    fn rewatch_and_abandoned_exclude_each_other() {
        let mut lists = Lists::default();
        lists.toggle("rewatch", entry("tt1"));
        lists.toggle("abandoned", entry("tt1"));
        assert!(!lists.contains("rewatch", "tt1"));
        assert!(lists.contains("abandoned", "tt1"));
        lists.toggle("abandoned", entry("tt1"));
        assert!(!lists.contains("abandoned", "tt1"));
    }
}
