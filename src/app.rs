use std::path::{Path, PathBuf};

use crate::fs_util::{self, Entry};
use crate::preview::{self, Preview};

pub enum Dialog {
    Rename { target: PathBuf, value: String },
    NewDir { value: String },
    NewFile { value: String },
}

#[derive(Clone)]
pub struct Yank {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

pub struct App {
    pub cwd: PathBuf,
    pub entries: Vec<Entry>,
    /// Indices into `entries`, after filtering.
    pub visible: Vec<usize>,
    pub selected: usize,
    pub show_hidden: bool,
    pub drives: Vec<PathBuf>,
    pub preview: Option<Preview>,
    pub preview_path: Option<PathBuf>,
    pub status: String,
    pub status_error: bool,
    pub yank: Option<Yank>,
    pub dialog: Option<Dialog>,
    pub dialog_focus: bool,
    pub filter: Option<String>,
    pub filter_focus: bool,
    pub pending_g: bool,
    pub scroll_to: Option<usize>,
    pub scroll_offset: Option<f32>,
}

impl App {
    pub fn new() -> Self {
        // Double-clicked from Explorer the cwd is the exe's folder; start at home instead.
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|p| p.to_path_buf()));
        let cwd = std::env::current_dir()
            .ok()
            .filter(|p| p.is_dir())
            .filter(|p| Some(p) != exe_dir.as_ref())
            .unwrap_or_else(fs_util::home);
        let mut app = Self {
            cwd,
            entries: Vec::new(),
            visible: Vec::new(),
            selected: 0,
            show_hidden: false,
            drives: fs_util::drives(),
            preview: None,
            preview_path: None,
            status: String::new(),
            status_error: false,
            yank: None,
            dialog: None,
            dialog_focus: false,
            filter: None,
            filter_focus: false,
            pending_g: false,
            scroll_to: None,
            scroll_offset: None,
        };
        app.reload();
        app
    }

    pub fn reload(&mut self) {
        match fs_util::read_dir(&self.cwd, self.show_hidden) {
            Ok(entries) => {
                self.entries = entries;
                self.status_error = false;
            }
            Err(err) => {
                self.entries.clear();
                self.set_error(format!("无法读取目录: {err}"));
            }
        }
        self.recompute_visible();
        self.preview = None;
        self.preview_path = None;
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

    pub fn set_status(&mut self, message: impl Into<String>) {
        self.status = message.into();
        self.status_error = false;
    }

    pub fn set_error(&mut self, message: impl Into<String>) {
        self.status = message.into();
        self.status_error = true;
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

    pub fn enter_selected(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            return;
        };
        if entry.is_dir() {
            self.cwd = entry.path;
            self.selected = 0;
            self.filter = None;
            self.reload();
        } else {
            fs_util::open_with_default(&entry.path);
        }
    }

    pub fn go_parent(&mut self) {
        let Some(parent) = self.cwd.parent() else {
            return;
        };
        let came_from = self.cwd.clone();
        self.cwd = parent.to_path_buf();
        self.filter = None;
        self.reload();
        let index = self
            .visible
            .iter()
            .position(|&i| self.entries[i].path == came_from);
        if let Some(index) = index {
            self.selected = index;
            self.scroll_to = Some(index);
        }
    }

    pub fn jump_to(&mut self, path: PathBuf) {
        if path.is_dir() {
            self.cwd = path;
            self.selected = 0;
            self.filter = None;
            self.reload();
        }
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        self.reload();
    }

    pub fn yank_selected(&mut self, cut: bool) {
        let paths: Vec<PathBuf> = self
            .selected_entry()
            .map(|e| vec![e.path.clone()])
            .unwrap_or_default();
        if paths.is_empty() {
            return;
        }
        self.yank = Some(Yank { paths, cut });
        self.set_status(if cut { "已剪切" } else { "已复制" });
    }

    pub fn paste(&mut self) {
        let Some(yank) = self.yank.clone() else {
            self.set_status("剪贴板为空");
            return;
        };
        let mut errors = 0;
        for src in &yank.paths {
            let Some(name) = src.file_name() else {
                continue;
            };
            let dest = fs_util::unique_dest(&self.cwd, name);
            let result = if yank.cut {
                std::fs::rename(src, &dest)
            } else {
                fs_util::copy_recursive(src, &dest)
            };
            if result.is_err() {
                errors += 1;
            }
        }
        if yank.cut && errors == 0 {
            self.yank = None;
        }
        if errors > 0 {
            self.set_error(format!("粘贴 {errors} 项失败"));
        } else {
            self.set_status("粘贴完成");
        }
        self.reload();
    }

    pub fn delete_selected(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            return;
        };
        match trash::delete(&entry.path) {
            Ok(()) => {
                self.set_status(format!("已移入回收站: {}", entry.name));
                self.reload();
            }
            Err(err) => self.set_error(format!("删除失败: {err}")),
        }
    }

    pub fn start_rename(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            return;
        };
        self.dialog = Some(Dialog::Rename {
            target: entry.path,
            value: entry.name,
        });
        self.dialog_focus = true;
    }

    pub fn start_new(&mut self, dir: bool) {
        self.dialog = Some(if dir {
            Dialog::NewDir {
                value: String::new(),
            }
        } else {
            Dialog::NewFile {
                value: String::new(),
            }
        });
        self.dialog_focus = true;
    }

    pub fn commit_dialog(&mut self) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let result = match dialog {
            Dialog::Rename { target, value } => {
                let name = value.trim();
                if name.is_empty() {
                    return;
                }
                let dest = target.parent().unwrap_or(Path::new(".")).join(name);
                std::fs::rename(&target, &dest)
            }
            Dialog::NewDir { value } => {
                let name = value.trim();
                if name.is_empty() {
                    return;
                }
                std::fs::create_dir(self.cwd.join(name))
            }
            Dialog::NewFile { value } => {
                let name = value.trim();
                if name.is_empty() {
                    return;
                }
                std::fs::File::create_new(self.cwd.join(name)).map(|_| ())
            }
        };
        match result {
            Ok(()) => {
                self.set_status("完成");
                self.reload();
            }
            Err(err) => self.set_error(format!("操作失败: {err}")),
        }
    }

    pub fn update_preview(&mut self, ctx: &egui::Context) {
        let Some(entry) = self.selected_entry().cloned() else {
            self.preview = None;
            self.preview_path = None;
            return;
        };
        if self.preview_path.as_deref() == Some(entry.path.as_path()) {
            return;
        }
        self.preview = Some(preview::load(ctx, &entry));
        self.preview_path = Some(entry.path);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        crate::ui::draw(self, ui);
    }
}
