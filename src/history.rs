use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const MAX_HISTORY_ENTRIES: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub path: PathBuf,
    pub visits: u64,
    pub last_visited: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirHistory {
    #[serde(default)]
    pub entries: Vec<HistoryEntry>,
}

#[derive(Default, Serialize, Deserialize)]
struct HistoryFile {
    #[serde(default)]
    entries: Vec<HistoryEntry>,
}

pub fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn frecency(entry: &HistoryEntry, now_secs: u64) -> f64 {
    let age_days =
        now_secs.saturating_sub(entry.last_visited) as f64 / 86_400.0;
    let decay = 0.5_f64.powf(age_days / 30.0);
    entry.visits as f64 * decay
}

impl DirHistory {
    pub fn load(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        toml::from_str::<HistoryFile>(&text)
            .map(|file| Self {
                entries: file.entries,
            })
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let file = HistoryFile {
            entries: self.entries.clone(),
        };
        let text = toml::to_string(&file)
            .map_err(|err| io::Error::other(err.to_string()))?;
        fs::write(path, text)
    }

    pub fn record(&mut self, path: &Path, now_secs: u64) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.path == path)
        {
            entry.visits = entry.visits.saturating_add(1);
            entry.last_visited = now_secs;
        } else {
            self.entries.push(HistoryEntry {
                path: path.to_path_buf(),
                visits: 1,
                last_visited: now_secs,
            });
        }
        while self.entries.len() > MAX_HISTORY_ENTRIES {
            let victim = self
                .entries
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    frecency(a, now_secs)
                        .partial_cmp(&frecency(b, now_secs))
                        .unwrap_or(Ordering::Equal)
                        .then_with(|| a.last_visited.cmp(&b.last_visited))
                        .then_with(|| a.visits.cmp(&b.visits))
                })
                .map(|(index, _)| index);
            if let Some(index) = victim {
                self.entries.remove(index);
            } else {
                break;
            }
        }
    }

    pub fn search(&self, query: &str, now_secs: u64) -> Vec<&HistoryEntry> {
        let terms: Vec<String> = query
            .split_whitespace()
            .map(|term| term.to_lowercase())
            .collect();
        let mut matches: Vec<&HistoryEntry> = self
            .entries
            .iter()
            .filter(|entry| {
                let path = entry.path.to_string_lossy().to_lowercase();
                terms.iter().all(|term| path.contains(term))
            })
            .collect();
        matches.sort_by(|a, b| {
            frecency(b, now_secs)
                .partial_cmp(&frecency(a, now_secs))
                .unwrap_or(Ordering::Equal)
                .then_with(|| b.last_visited.cmp(&a.last_visited))
                .then_with(|| a.path.cmp(&b.path))
        });
        matches
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, AtomicOrdering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "wyazi-history-test-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn record_increments_visits_and_updates_timestamp() {
        let mut history = DirHistory::default();
        let path = PathBuf::from("/tmp/wyazi/history-a");
        history.record(&path, 100);
        history.record(&path, 200);
        assert_eq!(history.entries.len(), 1);
        let entry = &history.entries[0];
        assert_eq!(entry.visits, 2);
        assert_eq!(entry.last_visited, 200);
        assert_eq!(entry.path, path);
    }

    #[test]
    fn record_evicts_lowest_scored_entry_at_capacity() {
        let mut history = DirHistory::default();
        let now = 1_000_000;
        history.record(Path::new("/tmp/old"), 0);
        for i in 0..MAX_HISTORY_ENTRIES {
            history.record(
                Path::new(&format!("/tmp/recent-{i}")),
                now - i as u64,
            );
        }
        assert_eq!(history.entries.len(), MAX_HISTORY_ENTRIES);
        assert!(
            !history
                .entries
                .iter()
                .any(|entry| entry.path == Path::new("/tmp/old"))
        );
        history.record(Path::new("/tmp/new"), now + 1);
        assert_eq!(history.entries.len(), MAX_HISTORY_ENTRIES);
    }

    #[test]
    fn search_requires_all_terms_and_is_case_insensitive() {
        let mut history = DirHistory::default();
        history.record(Path::new("/Users/me/Projects/Wyazi"), 100);
        history.record(Path::new("/Users/me/Documents/notes"), 100);
        history.record(Path::new("/Users/me/Projects/other"), 100);
        let results = history.search("projects wyazi", 100);
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].path,
            PathBuf::from("/Users/me/Projects/Wyazi")
        );
        let users = history.search("ME", 100);
        assert_eq!(users.len(), 3);
        assert_eq!(history.search("projects", 100).len(), 2);
    }

    #[test]
    fn search_sorts_by_frecency_with_recency_decay() {
        let mut history = DirHistory::default();
        let now = 100 * 86_400;
        history.record(Path::new("/work/old-frequent"), now - 90 * 86_400);
        for _ in 0..5 {
            history.record(
                Path::new("/work/old-frequent"),
                now - 90 * 86_400,
            );
        }
        history.record(Path::new("/work/recent"), now);
        history.record(Path::new("/work/recent"), now);
        let results = history.search("work", now);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].path, PathBuf::from("/work/recent"));
    }

    #[test]
    fn save_and_load_round_trip() {
        let tmp = TempDir::new();
        let file = tmp.0.join("nested").join("history.toml");
        let mut history = DirHistory::default();
        history.record(Path::new("/tmp/a"), 10);
        history.record(Path::new("/tmp/b"), 20);
        history.save(&file).unwrap();
        let loaded = DirHistory::load(&file);
        assert_eq!(loaded, history);
        assert!(
            DirHistory::load(&tmp.0.join("missing.toml"))
                .entries
                .is_empty()
        );
    }
}
