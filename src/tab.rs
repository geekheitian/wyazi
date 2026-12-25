use std::path::PathBuf;

use crate::fs_util::Entry;

pub struct Tab {
    pub cwd: PathBuf,
    pub entries: Vec<Entry>,
    /// Indices into `entries`, after filtering.
    pub visible: Vec<usize>,
    pub selected: usize,
    pub filter: Option<String>,
    pub scroll_to: Option<usize>,
    pub scroll_offset: Option<f32>,
    pub loading: bool,
    pub dir_req_id: u64,
    pub pending_select_path: Option<PathBuf>,
    pub parent_cwd: Option<PathBuf>,
    pub parent_entries: Vec<Entry>,
    pub parent_loading: bool,
    pub parent_req_id: u64,
}

impl Tab {
    pub fn new(cwd: PathBuf) -> Self {
        Self {
            cwd,
            entries: Vec::new(),
            visible: Vec::new(),
            selected: 0,
            filter: None,
            scroll_to: None,
            scroll_offset: None,
            loading: false,
            dir_req_id: 0,
            pending_select_path: None,
            parent_cwd: None,
            parent_entries: Vec::new(),
            parent_loading: false,
            parent_req_id: 0,
        }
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
    }

    pub fn move_to(&mut self, index: usize) {
        if self.visible.is_empty() {
            return;
        }
        self.selected = index.min(self.visible.len() - 1);
        self.scroll_to = Some(self.selected);
    }

    pub fn apply_entries(&mut self, entries: Vec<Entry>, restore_path: Option<PathBuf>) {
        self.entries = entries;
        self.loading = false;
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
