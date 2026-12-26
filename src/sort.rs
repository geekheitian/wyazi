use crate::{fs_util::Entry, tab::Tab};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Field {
    #[default]
    Name,
    Modified,
    Size,
    Extension,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Sort {
    pub field: Field,
    pub descending: bool,
    pub mix_dirs: bool,
}

impl Sort {
    pub fn apply(self, entries: &mut [Entry]) {
        // Cache folded strings once per entry, even for long runs of equal sizes.
        let key = |e: &Entry| {
            (
                e.name.to_lowercase(),
                if self.field == Field::Extension {
                    e.path
                        .extension()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_lowercase()
                } else {
                    String::new()
                },
            )
        };
        let mut order: Vec<_> = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (i, key(e)))
            .collect();
        order.sort_unstable_by(|(i, (an, ae)), (j, (bn, be))| {
            let (a, b) = (&entries[*i], &entries[*j]);
            let group = if self.mix_dirs {
                std::cmp::Ordering::Equal
            } else {
                b.is_dir().cmp(&a.is_dir())
            };
            group.then_with(|| {
                let cmp = match self.field {
                    Field::Name => std::cmp::Ordering::Equal,
                    Field::Size => a.size.cmp(&b.size),
                    Field::Modified => a.modified.cmp(&b.modified),
                    Field::Extension => ae.cmp(be),
                }
                .then_with(|| natord::compare(an, bn))
                .then_with(|| a.name.cmp(&b.name));
                if self.descending { cmp.reverse() } else { cmp }
            })
        });
        // Map each original slot to its destination and permute in place.
        let mut dest = vec![0; entries.len()];
        for (to, (from, _)) in order.into_iter().enumerate() {
            dest[from] = to;
        }
        for i in 0..dest.len() {
            while dest[i] != i {
                let j = dest[i];
                entries.swap(i, j);
                dest.swap(i, j);
            }
        }
    }
}
impl Tab {
    pub fn resort(&mut self, sort: Sort) {
        let selected = self.selected_entry().map(|e| e.path.clone());
        self.sort = sort;
        self.visual_anchor = None;
        self.visual_base.clear();
        sort.apply(&mut self.entries);
        self.recompute_visible();
        if let Some(path) = selected
            && let Some(row) = self
                .visible
                .iter()
                .position(|&i| self.entries[i].path == path)
        {
            self.move_to(row);
        }
    }
}
