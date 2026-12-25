use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookmarkStore {
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
}

#[derive(Default, Serialize, Deserialize)]
struct BookmarksFile {
    #[serde(default)]
    bookmarks: Vec<Bookmark>,
}

impl BookmarkStore {
    pub fn load(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        toml::from_str::<BookmarksFile>(&text)
            .map(|file| Self {
                bookmarks: file.bookmarks,
            })
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let file = BookmarksFile {
            bookmarks: self.bookmarks.clone(),
        };
        let text = toml::to_string(&file)
            .map_err(|err| io::Error::other(err.to_string()))?;
        fs::write(path, text)
    }

    pub fn add(&mut self, cwd: &Path) -> bool {
        let canonical = fs::canonicalize(cwd).ok();
        let exists = self.bookmarks.iter().any(|bookmark| {
            bookmark.path == cwd
                || (canonical.is_some()
                    && fs::canonicalize(&bookmark.path).ok() == canonical)
        });
        if exists {
            return false;
        }
        let name = cwd
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| cwd.display().to_string());
        self.bookmarks.push(Bookmark {
            name,
            path: cwd.to_path_buf(),
        });
        true
    }

    pub fn remove(&mut self, path: &Path) -> bool {
        let canonical = fs::canonicalize(path).ok();
        let before = self.bookmarks.len();
        self.bookmarks.retain(|bookmark| {
            !(bookmark.path == path
                || (canonical.is_some()
                    && fs::canonicalize(&bookmark.path).ok() == canonical))
        });
        self.bookmarks.len() != before
    }

    pub fn filter(&self, query: &str) -> Vec<&Bookmark> {
        let query = query.to_lowercase();
        self.bookmarks
            .iter()
            .filter(|bookmark| {
                if query.is_empty() {
                    return true;
                }
                bookmark.name.to_lowercase().contains(&query)
                    || bookmark
                        .path
                        .to_string_lossy()
                        .to_lowercase()
                        .contains(&query)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "wyazi-bookmarks-test-{}-{id}",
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
    fn add_deduplicates_and_uses_directory_name() {
        let tmp = TempDir::new();
        let dir = tmp.0.join("projects");
        fs::create_dir_all(&dir).unwrap();
        let mut store = BookmarkStore::default();
        assert!(store.add(&dir));
        assert!(!store.add(&dir));
        assert_eq!(store.bookmarks.len(), 1);
        assert_eq!(store.bookmarks[0].name, "projects");
        assert_eq!(store.bookmarks[0].path, dir);
    }

    #[test]
    fn remove_returns_whether_entry_existed() {
        let tmp = TempDir::new();
        let dir = tmp.0.join("notes");
        fs::create_dir_all(&dir).unwrap();
        let mut store = BookmarkStore::default();
        store.add(&dir);
        assert!(store.remove(&dir));
        assert!(!store.remove(&dir));
        assert!(store.bookmarks.is_empty());
    }

    #[test]
    fn save_and_load_round_trip() {
        let tmp = TempDir::new();
        let file = tmp.0.join("nested").join("bookmarks.toml");
        let mut store = BookmarkStore::default();
        store.add(&tmp.0.join("alpha"));
        store.add(&tmp.0.join("beta"));
        store.save(&file).unwrap();
        assert!(file.exists());
        let loaded = BookmarkStore::load(&file);
        assert_eq!(loaded, store);
    }

    #[test]
    fn missing_or_corrupt_file_loads_empty() {
        let tmp = TempDir::new();
        assert!(BookmarkStore::load(&tmp.0.join("missing.toml")).bookmarks.is_empty());
        let bad = tmp.0.join("bad.toml");
        fs::write(&bad, "bookmarks = [not valid").unwrap();
        assert!(BookmarkStore::load(&bad).bookmarks.is_empty());
    }

    #[test]
    fn filter_matches_name_or_path_case_insensitively() {
        let tmp = TempDir::new();
        let alpha = tmp.0.join("AlphaProject");
        let beta = tmp.0.join("BetaDocs");
        fs::create_dir_all(&alpha).unwrap();
        fs::create_dir_all(&beta).unwrap();
        let mut store = BookmarkStore::default();
        store.add(&alpha);
        store.add(&beta);
        let matched: Vec<&str> = store
            .filter("alpha")
            .iter()
            .map(|bookmark| bookmark.name.as_str())
            .collect();
        assert_eq!(matched, vec!["AlphaProject"]);
        let by_path: Vec<&str> = store
            .filter("betadocs")
            .iter()
            .map(|bookmark| bookmark.name.as_str())
            .collect();
        assert_eq!(by_path, vec!["BetaDocs"]);
        assert_eq!(store.filter("").len(), 2);
        assert!(store.filter("zzz").is_empty());
    }
}
