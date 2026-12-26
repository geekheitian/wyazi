use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::fs_util::Entry;
use crate::vfs::VfsLocation;

static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);

pub struct Tab {
    pub sort: crate::sort::Sort,
    pub id: u64,
    pub location: VfsLocation,
    /// Local fallback directory, kept in sync with `location`.
    pub cwd: PathBuf,
    pub entries: Vec<Entry>,
    /// Indices into `entries`, after filtering.
    pub visible: Vec<usize>,
    pub selected: usize,
    pub filter: Option<String>,
    pub scroll_to: Option<usize>,
    pub scroll_offset: Option<f32>,
    pub loading: bool,
    pub loaded_show_hidden: Option<bool>,
    pub dir_req_id: u64,
    pub pending_select_path: Option<PathBuf>,
    pub parent_location: Option<VfsLocation>,
    pub parent_entries: Vec<Entry>,
    pub parent_loading: bool,
    pub parent_req_id: u64,
    pub marked: HashSet<PathBuf>,
    pub visual_anchor: Option<usize>,
    /// Marks captured when range selection started, so moving the cursor back
    /// shrinks the range instead of accumulating stale entries.
    pub visual_base: HashSet<PathBuf>,
}

impl Tab {
    pub fn new(cwd: PathBuf) -> Self {
        Self {
            sort: Default::default(),
            id: NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed),
            location: VfsLocation::Local(cwd.clone()),
            cwd,
            entries: Vec::new(),
            visible: Vec::new(),
            selected: 0,
            filter: None,
            scroll_to: None,
            scroll_offset: None,
            loading: false,
            loaded_show_hidden: None,
            dir_req_id: 0,
            pending_select_path: None,
            parent_location: None,
            parent_entries: Vec::new(),
            parent_loading: false,
            parent_req_id: 0,
            marked: HashSet::new(),
            visual_anchor: None,
            visual_base: HashSet::new(),
        }
    }

    pub fn title(&self) -> String {
        self.location.title()
    }

    pub fn local_dir(&self) -> Option<&std::path::Path> {
        self.location.local_dir()
    }

    pub fn recompute_visible(&mut self) {
        self.visible = match &self.filter {
            Some(filter) if !filter.is_empty() => {
                let filter = filter.to_lowercase();
                (0..self.entries.len())
                    .filter(|&i| self.entries[i].name.to_lowercase().contains(&filter))
                    .collect()
            }
            _ => (0..self.entries.len()).collect(),
        };
        self.selected = self.selected.min(self.visible.len().saturating_sub(1));
        if let Some(anchor) = self.visual_anchor
            && anchor >= self.visible.len()
        {
            self.visual_anchor = None;
            self.visual_base.clear();
        }
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.visible.get(self.selected).map(|&i| &self.entries[i])
    }

    pub fn move_sel(&mut self, delta: isize) {
        if self.visible.is_empty() {
            return;
        }
        let max = self.visible.len() as isize - 1;
        self.selected = (self.selected as isize + delta).clamp(0, max) as usize;
        self.scroll_to = Some(self.selected);
        self.apply_visual_range();
    }

    pub fn move_to(&mut self, index: usize) {
        if self.visible.is_empty() {
            return;
        }
        self.selected = index.min(self.visible.len() - 1);
        self.scroll_to = Some(self.selected);
        self.apply_visual_range();
    }

    fn apply_visual_range(&mut self) {
        let Some(anchor) = self.visual_anchor else {
            return;
        };
        let low = anchor.min(self.selected);
        let high = anchor.max(self.selected);
        self.marked = self.visual_base.clone();
        for row in low..=high {
            if let Some(&entry_index) = self.visible.get(row) {
                self.marked.insert(self.entries[entry_index].path.clone());
            }
        }
    }

    pub fn toggle_mark(&mut self) {
        if self.visual_anchor.is_some() {
            self.visual_anchor = None;
            self.visual_base.clear();
        }
        let Some(path) = self.selected_entry().map(|entry| entry.path.clone()) else {
            return;
        };
        if !self.marked.remove(&path) {
            self.marked.insert(path);
        }
        self.move_sel(1);
    }

    pub fn toggle_visual_select(&mut self) {
        if self.visual_anchor.is_some() {
            self.visual_anchor = None;
            self.visual_base.clear();
            return;
        }
        let Some(path) = self.selected_entry().map(|entry| entry.path.clone()) else {
            return;
        };
        self.visual_anchor = Some(self.selected);
        self.visual_base = self.marked.clone();
        self.marked.insert(path);
    }

    pub fn select_all(&mut self) {
        let visible_paths: Vec<PathBuf> = self
            .visible
            .iter()
            .map(|&index| self.entries[index].path.clone())
            .collect();
        let all_marked = !visible_paths.is_empty()
            && visible_paths.iter().all(|path| self.marked.contains(path));
        if all_marked {
            for path in &visible_paths {
                self.marked.remove(path);
            }
        } else {
            self.marked.extend(visible_paths);
        }
        self.visual_anchor = None;
        self.visual_base.clear();
    }

    pub fn clear_marks(&mut self) {
        self.marked.clear();
        self.visual_anchor = None;
        self.visual_base.clear();
    }

    pub fn apply_entries(&mut self, entries: Vec<Entry>, restore_path: Option<PathBuf>) {
        self.entries = entries;
        if self.sort != crate::sort::Sort::default() || self.local_dir().is_none() {
            self.sort.apply(&mut self.entries);
        }
        self.loading = false;
        let existing: HashSet<PathBuf> =
            self.entries.iter().map(|entry| entry.path.clone()).collect();
        self.marked.retain(|path| existing.contains(path));
        self.visual_base.retain(|path| existing.contains(path));
        if restore_path.is_some() {
            self.pending_select_path = restore_path;
        }
        let target = self.pending_select_path.take();
        self.recompute_visible();
        if let Some(path) = target {
            if let Some(index) = self
                .visible
                .iter()
                .position(|&i| self.entries[i].path == path)
            {
                self.selected = index;
                self.scroll_to = Some(index);
            } else {
                self.scroll_to = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_util::Kind;
    use std::path::Path;

    fn entry(path: &Path) -> Entry {
        Entry {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path: path.to_path_buf(),
            kind: Kind::File,
            size: 1,
            modified: None,
            hidden: false,
        }
    }

    fn tab_with_files(names: &[&str]) -> (Tab, Vec<PathBuf>) {
        let cwd = PathBuf::from("/tmp/wyazi-tab-multi");
        let mut tab = Tab::new(cwd.clone());
        let paths: Vec<PathBuf> = names.iter().map(|name| cwd.join(name)).collect();
        let entries: Vec<Entry> = paths.iter().map(|path| entry(path)).collect();
        tab.apply_entries(entries, None);
        (tab, paths)
    }

    #[test]
    fn toggle_mark_marks_current_and_moves_down() {
        let (mut tab, paths) = tab_with_files(&["a.txt", "b.txt", "c.txt"]);
        tab.toggle_mark();
        assert!(tab.marked.contains(&paths[0]));
        assert_eq!(tab.selected, 1);
        tab.toggle_mark();
        assert!(tab.marked.contains(&paths[0]));
        assert!(tab.marked.contains(&paths[1]));
        assert_eq!(tab.selected, 2);
    }

    #[test]
    fn visual_select_expands_and_shrinks_with_cursor() {
        let (mut tab, paths) = tab_with_files(&["a.txt", "b.txt", "c.txt", "d.txt"]);
        tab.toggle_mark();
        assert!(tab.marked.contains(&paths[0]));
        assert_eq!(tab.selected, 1);

        tab.toggle_visual_select();
        assert_eq!(tab.visual_anchor, Some(1));
        assert!(tab.marked.contains(&paths[0]));
        assert!(tab.marked.contains(&paths[1]));

        tab.move_sel(2);
        assert_eq!(tab.selected, 3);
        for path in &paths {
            assert!(tab.marked.contains(path));
        }

        tab.move_sel(-1);
        assert_eq!(tab.selected, 2);
        assert!(tab.marked.contains(&paths[0]));
        assert!(tab.marked.contains(&paths[1]));
        assert!(tab.marked.contains(&paths[2]));
        assert!(!tab.marked.contains(&paths[3]));

        tab.toggle_visual_select();
        assert!(tab.visual_anchor.is_none());
        assert!(tab.marked.contains(&paths[2]));
        assert!(!tab.marked.contains(&paths[3]));
    }

    #[test]
    fn select_all_toggles_visible_marks() {
        let (mut tab, paths) = tab_with_files(&["a.txt", "b.txt", "c.txt"]);
        tab.select_all();
        assert_eq!(tab.marked.len(), 3);
        assert!(paths.iter().all(|path| tab.marked.contains(path)));

        tab.select_all();
        assert!(tab.marked.is_empty());

        tab.marked.insert(paths[0].clone());
        tab.select_all();
        assert_eq!(tab.marked.len(), 3);
    }

    #[test]
    fn navigating_clears_marks() {
        let (mut tab, paths) = tab_with_files(&["a.txt", "b.txt"]);
        tab.marked.insert(paths[0].clone());
        tab.visual_anchor = Some(0);
        tab.visual_base.insert(paths[0].clone());

        tab.cwd = PathBuf::from("/tmp/wyazi-tab-other");
        tab.entries.clear();
        tab.visible.clear();
        tab.selected = 0;
        tab.filter = None;
        tab.scroll_to = None;
        tab.scroll_offset = None;
        tab.clear_marks();

        assert!(tab.marked.is_empty());
        assert!(tab.visual_anchor.is_none());
        assert!(tab.visual_base.is_empty());
    }

    #[test]
    fn apply_entries_keeps_existing_marks_and_drops_deleted() {
        let (mut tab, paths) = tab_with_files(&["a.txt", "b.txt"]);
        tab.marked.insert(paths[0].clone());
        tab.marked.insert(paths[1].clone());
        tab.visual_base = tab.marked.clone();
        tab.visual_anchor = Some(0);

        tab.apply_entries(vec![entry(&paths[0])], None);
        assert!(tab.marked.contains(&paths[0]));
        assert!(!tab.marked.contains(&paths[1]));
        assert!(tab.visual_base.contains(&paths[0]));
        assert!(!tab.visual_base.contains(&paths[1]));
    }

    #[test]
    fn apply_entries_restores_pending_selection_when_present() {
        let cwd = PathBuf::from("/tmp/wyazi-tab-a");
        let mut tab = Tab::new(cwd.clone());
        let a = cwd.join("a.txt");
        let b = cwd.join("b.txt");
        tab.pending_select_path = Some(b.clone());
        tab.apply_entries(vec![entry(&a), entry(&b)], None);
        assert_eq!(tab.selected, 1);
        assert_eq!(tab.scroll_to, Some(1));
        assert_eq!(tab.selected_entry().unwrap().path, b);
        assert!(tab.pending_select_path.is_none());
        assert!(!tab.loading);
    }

    #[test]
    fn apply_entries_does_not_select_filtered_out_target() {
        let cwd = PathBuf::from("/tmp/wyazi-tab-b");
        let mut tab = Tab::new(cwd.clone());
        let a = cwd.join("alpha.txt");
        let b = cwd.join("beta.txt");
        tab.filter = Some("alpha".to_owned());
        tab.pending_select_path = Some(b.clone());
        tab.apply_entries(vec![entry(&a), entry(&b)], None);
        assert_eq!(tab.visible.len(), 1);
        assert_eq!(tab.selected, 0);
        assert_eq!(tab.selected_entry().unwrap().path, a);
        assert!(tab.scroll_to.is_none());
        assert!(tab.pending_select_path.is_none());
    }

    #[test]
    fn apply_entries_clamps_when_pending_target_was_deleted() {
        let cwd = PathBuf::from("/tmp/wyazi-tab-c");
        let mut tab = Tab::new(cwd.clone());
        tab.selected = 5;
        tab.pending_select_path = Some(cwd.join("deleted.txt"));
        tab.apply_entries(vec![entry(&cwd.join("only.txt"))], None);
        assert_eq!(tab.selected, 0);
        assert_eq!(tab.selected_entry().unwrap().name, "only.txt");
        assert!(tab.scroll_to.is_none());
        assert!(tab.pending_select_path.is_none());
    }

    #[test]
    fn explicit_restore_path_overrides_pending_path() {
        let cwd = PathBuf::from("/tmp/wyazi-tab-d");
        let mut tab = Tab::new(cwd.clone());
        let a = cwd.join("a.txt");
        let b = cwd.join("b.txt");
        tab.pending_select_path = Some(a.clone());
        tab.apply_entries(vec![entry(&a), entry(&b)], Some(b.clone()));
        assert_eq!(tab.selected_entry().unwrap().path, b);
    }
}
