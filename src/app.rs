use std::path::{Path, PathBuf};

use crate::fs_util::{self, Entry};
use crate::preview::{self, Preview};

#[derive(Clone)]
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

#[derive(Clone)]
pub struct DeleteConfirm {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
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
    pub dialog_error: Option<String>,
    pub dialog_focus: bool,
    pub pending_delete: Option<DeleteConfirm>,
    pub filter: Option<String>,
    pub filter_focus: bool,
    pub pending_g: bool,
    pub ime_composing: bool,
    pub page_step: isize,
    pub scroll_to: Option<usize>,
    pub scroll_offset: Option<f32>,
}

impl App {
    pub fn new() -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|p| p.to_path_buf()));
        let cwd = resolve_initial_cwd(
            std::env::current_dir().ok(),
            exe_dir.as_deref(),
            fs_util::home(),
        );
        Self::with_cwd(cwd)
    }

    fn with_cwd(cwd: PathBuf) -> Self {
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
            dialog_error: None,
            dialog_focus: false,
            pending_delete: None,
            filter: None,
            filter_focus: false,
            pending_g: false,
            ime_composing: false,
            page_step: 5,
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
        } else if let Err(err) = fs_util::open_with_default(&entry.path) {
            self.set_error(format!("无法打开文件: {err}"));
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
        let mut errors: Vec<String> = Vec::new();
        let mut completed = 0usize;
        let mut skipped = 0usize;
        for src in &yank.paths {
            let Some(name) = src.file_name() else {
                continue;
            };
            if yank.cut && same_directory(src.parent(), &self.cwd) {
                skipped += 1;
                continue;
            }
            let meta = match std::fs::symlink_metadata(src) {
                Ok(meta) => meta,
                Err(err) => {
                    errors.push(format!("{}: {err}", src.display()));
                    continue;
                }
            };
            let dest = match fs_util::unique_dest(&self.cwd, name, meta.is_dir()) {
                Ok(dest) => dest,
                Err(err) => {
                    errors.push(format!("{}: {err}", src.display()));
                    continue;
                }
            };
            if let Err(err) = fs_util::ensure_valid_copy_dest(src, &dest) {
                errors.push(format!("{}: {err}", src.display()));
                continue;
            }
            let result = if yank.cut {
                fs_util::move_path(src, &dest)
            } else {
                fs_util::copy_recursive(src, &dest)
            };
            match result {
                Ok(()) => completed += 1,
                Err(err) => errors.push(format!("{}: {err}", src.display())),
            }
        }
        if yank.cut && errors.is_empty() {
            self.yank = None;
        }
        self.reload();
        if !errors.is_empty() {
            let message = if errors.len() == 1 {
                format!("粘贴失败: {}", errors[0])
            } else {
                format!("粘贴 {} 项失败: {}", errors.len(), errors[0])
            };
            self.set_error(message);
        } else if completed == 0 && skipped > 0 {
            self.set_status("源与目标目录相同，未执行粘贴");
        } else if skipped > 0 {
            self.set_status(format!("粘贴完成，跳过 {skipped} 项"));
        } else {
            self.set_status("粘贴完成");
        }
    }

    pub fn request_delete(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            return;
        };
        let is_dir = entry.is_dir();
        self.pending_delete = Some(DeleteConfirm {
            path: entry.path,
            name: entry.name,
            is_dir,
        });
    }

    pub fn confirm_delete(&mut self) {
        let Some(pending) = self.pending_delete.take() else {
            return;
        };
        match trash::delete(&pending.path) {
            Ok(()) => {
                self.set_status(format!("已移入回收站: {}", pending.name));
                self.reload();
            }
            Err(err) => self.set_error(format!("删除失败: {err}")),
        }
    }

    pub fn cancel_delete(&mut self) {
        self.pending_delete = None;
    }

    pub fn start_rename(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            return;
        };
        self.dialog = Some(Dialog::Rename {
            target: entry.path,
            value: entry.name,
        });
        self.dialog_error = None;
        self.dialog_focus = true;
        self.ime_composing = false;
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
        self.dialog_error = None;
        self.dialog_focus = true;
        self.ime_composing = false;
    }

    pub fn commit_dialog(&mut self) {
        let result: Result<(), String> = match self.dialog.as_ref() {
            None => return,
            Some(Dialog::Rename { target, value }) => {
                let check_name = fs_util::validate_name(value);
                if let Err(message) = check_name {
                    Err(message)
                } else {
                    let dest = target
                        .parent()
                        .unwrap_or(Path::new("."))
                        .join(value.as_str());
                    fs_util::rename_path(target, &dest)
                        .map_err(|err| format!("重命名失败: {err}"))
                }
            }
            Some(Dialog::NewDir { value }) => {
                let check_name = fs_util::validate_name(value);
                if let Err(message) = check_name {
                    Err(message)
                } else {
                    std::fs::create_dir(self.cwd.join(value.as_str()))
                        .map_err(|err| format!("新建文件夹失败: {err}"))
                }
            }
            Some(Dialog::NewFile { value }) => {
                let check_name = fs_util::validate_name(value);
                if let Err(message) = check_name {
                    Err(message)
                } else {
                    std::fs::File::create_new(self.cwd.join(value.as_str()))
                        .map(|_| ())
                        .map_err(|err| format!("新建文件失败: {err}"))
                }
            }
        };
        match result {
            Ok(()) => {
                self.dialog = None;
                self.dialog_error = None;
                self.dialog_focus = false;
                self.set_status("完成");
                self.reload();
            }
            Err(message) => {
                self.dialog_error = Some(message.clone());
                self.dialog_focus = true;
                self.set_error(message);
            }
        }
    }

    pub fn handle_key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        let ctrl = modifiers.ctrl || modifiers.command;
        let plain = !modifiers.ctrl && !modifiers.command && !modifiers.alt;
        let unmodified = plain && !modifiers.shift;
        if key != egui::Key::G || !plain {
            self.pending_g = false;
        }
        match key {
            egui::Key::J if unmodified => self.move_sel(1),
            egui::Key::ArrowDown if plain => self.move_sel(1),
            egui::Key::K if unmodified => self.move_sel(-1),
            egui::Key::ArrowUp if plain => self.move_sel(-1),
            egui::Key::H if unmodified => self.go_parent(),
            egui::Key::ArrowLeft | egui::Key::Backspace if plain => self.go_parent(),
            egui::Key::L | egui::Key::O if unmodified => self.enter_selected(),
            egui::Key::ArrowRight if plain => self.enter_selected(),
            egui::Key::Enter if plain => self.enter_selected(),
            egui::Key::PageDown if plain => self.move_sel(20),
            egui::Key::PageUp if plain => self.move_sel(-20),
            egui::Key::Home if plain => self.move_to(0),
            egui::Key::End if plain => self.move_to(usize::MAX),
            egui::Key::G if plain && modifiers.shift => {
                self.pending_g = false;
                self.move_to(usize::MAX);
            }
            egui::Key::G if plain && self.pending_g => {
                self.pending_g = false;
                self.move_to(0);
            }
            egui::Key::G if plain => self.pending_g = true,
            egui::Key::D if ctrl && !modifiers.alt => self.move_sel(self.page_step.max(5)),
            egui::Key::U if ctrl && !modifiers.alt => self.move_sel(-self.page_step.max(5)),
            egui::Key::F if ctrl && !modifiers.alt => self.move_sel(20),
            egui::Key::B if ctrl && !modifiers.alt => self.move_sel(-20),
            egui::Key::R if ctrl && !modifiers.alt => self.reload(),
            egui::Key::Y if unmodified => self.yank_selected(false),
            egui::Key::X if unmodified => self.yank_selected(true),
            egui::Key::P if unmodified => self.paste(),
            egui::Key::D if unmodified => self.request_delete(),
            egui::Key::R if unmodified => self.start_rename(),
            egui::Key::A if plain && modifiers.shift => self.start_new(true),
            egui::Key::A if unmodified => self.start_new(false),
            egui::Key::Period if plain => self.toggle_hidden(),
            egui::Key::Slash if plain => {
                self.filter = Some(String::new());
                self.filter_focus = true;
            }
            egui::Key::Escape if plain => {
                self.filter = None;
                self.recompute_visible();
                self.status.clear();
            }
            _ => {}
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

/// Picks the directory the app starts in. Finder launches a `.app` with cwd `/`
/// or inside the bundle, and double-clicking on Windows starts in the exe's
/// folder; both cases fall back to home.
fn resolve_initial_cwd(
    current_dir: Option<PathBuf>,
    exe_dir: Option<&Path>,
    home: PathBuf,
) -> PathBuf {
    let Some(dir) = current_dir else {
        return home;
    };
    if dir == Path::new("/") {
        return home;
    }
    if is_inside_app_bundle(&dir) {
        return home;
    }
    if !dir.is_dir() {
        return home;
    }
    if exe_dir.is_some_and(|exe| dir == exe) {
        return home;
    }
    dir
}

fn is_inside_app_bundle(path: &Path) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(".app")
    })
}

fn same_directory(src_parent: Option<&Path>, cwd: &Path) -> bool {
    let Some(src_parent) = src_parent else {
        return false;
    };
    match (std::fs::canonicalize(src_parent), std::fs::canonicalize(cwd)) {
        (Ok(a), Ok(b)) => a == b,
        _ => src_parent == cwd,
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        crate::ui::draw(self, ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "wyazi-app-test-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn app_with_files(files: usize) -> (TempDir, App) {
        let tmp = TempDir::new();
        for i in 0..files {
            fs::write(tmp.path().join(format!("f{i:02}.txt")), b"x").unwrap();
        }
        let app = App::with_cwd(tmp.path().to_path_buf());
        (tmp, app)
    }

    #[test]
    fn pending_g_resets_on_mapped_and_modifier_keys() {
        let (_tmp, mut app) = app_with_files(24);
        app.handle_key(egui::Key::G, egui::Modifiers::NONE);
        assert!(app.pending_g);
        app.handle_key(egui::Key::J, egui::Modifiers::NONE);
        assert!(!app.pending_g);
        assert_eq!(app.selected, 1);

        app.selected = 5;
        app.handle_key(egui::Key::G, egui::Modifiers::NONE);
        assert!(app.pending_g);
        app.handle_key(egui::Key::G, egui::Modifiers::NONE);
        assert!(!app.pending_g);
        assert_eq!(app.selected, 0);

        app.selected = 3;
        app.handle_key(egui::Key::J, egui::Modifiers::ALT);
        app.handle_key(egui::Key::J, egui::Modifiers::CTRL);
        assert_eq!(app.selected, 3);

        app.handle_key(egui::Key::G, egui::Modifiers::NONE);
        app.handle_key(egui::Key::J, egui::Modifiers::ALT);
        assert!(!app.pending_g);
    }

    #[test]
    fn ctrl_d_and_ctrl_u_use_page_step_without_deleting() {
        let (_tmp, mut app) = app_with_files(24);
        app.page_step = 7;
        app.handle_key(egui::Key::D, egui::Modifiers::CTRL);
        assert_eq!(app.selected, 7);
        assert!(app.pending_delete.is_none());
        app.handle_key(egui::Key::D, egui::Modifiers::ALT);
        assert_eq!(app.selected, 7);
        assert!(app.pending_delete.is_none());
        app.handle_key(egui::Key::D, egui::Modifiers::NONE);
        assert!(app.pending_delete.is_some());
        app.cancel_delete();
        app.handle_key(egui::Key::U, egui::Modifiers::CTRL);
        assert_eq!(app.selected, 0);
    }

    #[test]
    fn shift_d_and_shift_r_do_not_trigger_lowercase_shortcuts() {
        let (_tmp, mut app) = app_with_files(3);
        app.handle_key(egui::Key::D, egui::Modifiers::SHIFT);
        assert!(app.pending_delete.is_none());
        app.handle_key(egui::Key::R, egui::Modifiers::SHIFT);
        assert!(app.dialog.is_none());
    }

    #[test]
    fn rename_refuses_to_overwrite_existing_file() {
        let tmp = TempDir::new();
        let a = tmp.path().join("a.txt");
        let b = tmp.path().join("b.txt");
        fs::write(&a, b"A").unwrap();
        fs::write(&b, b"B").unwrap();
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        app.dialog = Some(Dialog::Rename {
            target: a.clone(),
            value: "b.txt".to_owned(),
        });
        app.dialog_focus = false;
        app.commit_dialog();
        assert!(matches!(app.dialog, Some(Dialog::Rename { .. })));
        assert!(app.dialog_error.is_some());
        assert!(app.dialog_focus);
        assert!(app.status_error);
        assert_eq!(fs::read_to_string(&a).unwrap(), "A");
        assert_eq!(fs::read_to_string(&b).unwrap(), "B");
        match &app.dialog {
            Some(Dialog::Rename { value, .. }) => assert_eq!(value, "b.txt"),
            _ => panic!("dialog should stay open with input preserved"),
        }
    }

    #[test]
    fn invalid_rename_keeps_dialog_and_input() {
        let tmp = TempDir::new();
        let a = tmp.path().join("a.txt");
        fs::write(&a, b"A").unwrap();
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        app.dialog = Some(Dialog::Rename {
            target: a.clone(),
            value: "bad/name".to_owned(),
        });
        app.commit_dialog();
        assert!(app.dialog_error.is_some());
        assert!(a.exists());
        match &app.dialog {
            Some(Dialog::Rename { value, .. }) => assert_eq!(value, "bad/name"),
            _ => panic!("dialog should stay open with input preserved"),
        }
    }

    #[test]
    fn cut_paste_into_same_directory_is_noop() {
        let tmp = TempDir::new();
        let a = tmp.path().join("a.txt");
        fs::write(&a, b"A").unwrap();
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        app.yank_selected(true);
        app.paste();
        assert!(a.exists());
        assert!(!tmp.path().join("a (1).txt").exists());
        assert!(app.yank.is_none());
        assert!(!app.status_error);
    }

    #[test]
    fn paste_reports_error_for_copy_into_source_subdirectory() {
        let tmp = TempDir::new();
        let src = tmp.path().join("src");
        let inner = src.join("inner");
        fs::create_dir_all(&inner).unwrap();
        let mut app = App::with_cwd(inner.clone());
        app.yank = Some(Yank {
            paths: vec![src.clone()],
            cut: false,
        });
        app.paste();
        assert!(app.status_error);
        assert!(app.status.contains("子目录"));
        assert!(!inner.join("src").exists());
    }

    #[test]
    fn resolve_initial_cwd_falls_back_for_root_bundle_and_exe_dir() {
        let tmp = TempDir::new();
        let home = tmp.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let work = tmp.path().join("work");
        fs::create_dir_all(&work).unwrap();

        assert_eq!(
            resolve_initial_cwd(Some(work.clone()), None, home.clone()),
            work
        );
        assert_eq!(
            resolve_initial_cwd(Some(PathBuf::from("/")), None, home.clone()),
            home
        );
        let bundle = tmp
            .path()
            .join("wyazi.app")
            .join("Contents")
            .join("MacOS");
        fs::create_dir_all(&bundle).unwrap();
        assert_eq!(
            resolve_initial_cwd(Some(bundle), None, home.clone()),
            home
        );
        let exe_dir = tmp.path().join("exe");
        fs::create_dir_all(&exe_dir).unwrap();
        assert_eq!(
            resolve_initial_cwd(Some(exe_dir.clone()), Some(&exe_dir), home.clone()),
            home
        );
        let missing = tmp.path().join("missing");
        assert_eq!(
            resolve_initial_cwd(Some(missing), None, home.clone()),
            home
        );
        assert_eq!(resolve_initial_cwd(None, None, home.clone()), home);
    }

    #[test]
    fn valid_rename_moves_file_and_closes_dialog() {
        let tmp = TempDir::new();
        let a = tmp.path().join("a.txt");
        let c = tmp.path().join("c.txt");
        fs::write(&a, b"A").unwrap();
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        app.dialog = Some(Dialog::Rename {
            target: a.clone(),
            value: "c.txt".to_owned(),
        });
        app.commit_dialog();
        assert!(app.dialog.is_none());
        assert!(app.dialog_error.is_none());
        assert!(!a.exists());
        assert_eq!(fs::read_to_string(&c).unwrap(), "A");
    }
}
