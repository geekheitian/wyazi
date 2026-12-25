use std::path::PathBuf;

pub const MAX_UNDO_STEPS: usize = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UndoEntry {
    Rename { from: PathBuf, to: PathBuf },
    /// `(original_src, moved_dst)` pairs recorded for actually moved items.
    Move { pairs: Vec<(PathBuf, PathBuf)> },
}

pub struct UndoStack {
    entries: Vec<UndoEntry>,
}

impl Default for UndoStack {
    fn default() -> Self {
        Self::new()
    }
}

impl UndoStack {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn push(&mut self, entry: UndoEntry) {
        self.entries.push(entry);
        if self.entries.len() > MAX_UNDO_STEPS {
            let overflow = self.entries.len() - MAX_UNDO_STEPS;
            self.entries.drain(..overflow);
        }
    }

    pub fn pop(&mut self) -> Option<UndoEntry> {
        self.entries.pop()
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rename(from: &str, to: &str) -> UndoEntry {
        UndoEntry::Rename {
            from: PathBuf::from(from),
            to: PathBuf::from(to),
        }
    }

    #[test]
    fn stack_caps_at_twenty_entries_and_drops_oldest() {
        let mut stack = UndoStack::new();
        assert!(stack.is_empty());
        for index in 0..25 {
            stack.push(rename(
                &format!("/tmp/a{index}"),
                &format!("/tmp/b{index}"),
            ));
        }
        assert_eq!(stack.len(), MAX_UNDO_STEPS);
        for expected in (5..25).rev() {
            assert_eq!(
                stack.pop(),
                Some(rename(
                    &format!("/tmp/a{expected}"),
                    &format!("/tmp/b{expected}")
                ))
            );
        }
        assert!(stack.pop().is_none());
        assert!(stack.is_empty());
    }
}
