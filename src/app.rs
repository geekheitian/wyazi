use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::fs_util::{self, Entry};
use crate::preview::{self, Preview};

/// Coalesce bursts of filesystem events before reloading the directory.
const WATCH_DEBOUNCE: Duration = Duration::from_millis(200);

/// How to pick the selection once an async directory load completes.
#[derive(Clone)]
enum SelectAfterLoad {
    /// First visible entry (navigation into a new directory).
    First,
    /// A specific path, e.g. the directory we navigated up from.
    Path(PathBuf),
    /// Keep the previously selected path if it still exists.
    Keep,
}

struct PendingLoad {
    seq: u64,
    receiver: Receiver<io::Result<Vec<Entry>>>,
    select: SelectAfterLoad,
    previous_selected: Option<PathBuf>,
}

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
    context: Option<egui::Context>,
    load_seq: u64,
    pending_load: Option<PendingLoad>,
    _watcher: Option<RecommendedWatcher>,
    watched_dir: Option<PathBuf>,
    watch_rx: Option<Receiver<notify::Result<Event>>>,
    watch_dirty_since: Option<Instant>,
}

impl App {
    pub fn new(ctx: &egui::Context) -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|p| p.to_path_buf()));
        let cwd = resolve_initial_cwd(
            std::env::current_dir().ok(),
            exe_dir.as_deref(),
            fs_util::home(),
        );
        let mut app = Self::with_cwd(cwd);
        app.context = Some(ctx.clone());
        app.ensure_watcher();
        app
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
            context: None,
            load_seq: 0,
            pending_load: None,
            _watcher: None,
            watched_dir: None,
            watch_rx: None,
            watch_dirty_since: None,
        };
        // Startup load is synchronous so the first frame has content; all
        // subsequent loads run on a worker thread.
        app.apply_listing_direct();
        app
    }

    fn apply_listing_direct(&mut self) {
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

    pub fn is_loading(&self) -> bool {
        self.pending_load.is_some()
    }

    pub fn reload(&mut self) {
        self.reload_selecting(SelectAfterLoad::Keep);
    }

    fn reload_selecting(&mut self, select: SelectAfterLoad) {
        self.ensure_watcher();
        self.load_seq += 1;
        let seq = self.load_seq;
        let cwd = self.cwd.clone();
        let show_hidden = self.show_hidden;
        let previous_selected = self.selected_entry().map(|entry| entry.path.clone());
        let (tx, rx) = mpsc::channel();
        let repaint = self.context.clone();
        let spawned = std::thread::Builder::new()
            .name("wyazi-dir-loader".to_owned())
            .spawn(move || {
                let result = fs_util::read_dir(&cwd, show_hidden);
                let _ = tx.send(result);
                if let Some(ctx) = repaint {
                    ctx.request_repaint();
                }
            });
        match spawned {
            Ok(_) => {
                self.pending_load = Some(PendingLoad {
                    seq,
                    receiver: rx,
                    select,
                    previous_selected,
                });
            }
            Err(err) => self.set_error(format!("无法启动目录加载: {err}")),
        }
    }

    fn clear_listing(&mut self) {
        self.entries.clear();
        self.visible.clear();
        self.selected = 0;
        self.scroll_to = None;
        self.scroll_offset = None;
        self.preview = None;
        self.preview_path = None;
    }

    /// Polls background workers: async directory loads and file-watch events.
    /// Called once per frame before input handling.
    pub fn poll_background(&mut self, ctx: Option<&egui::Context>) {
        self.poll_load();
        self.poll_watcher(ctx);
    }

    fn poll_load(&mut self) {
        let Some(pending) = self.pending_load.as_ref() else {
            return;
        };
        match pending.receiver.try_recv() {
            Ok(result) => {
                let pending = self.pending_load.take().expect("checked above");
                if pending.seq != self.load_seq {
                    return;
                }
                self.apply_listing(result, pending.select, pending.previous_selected);
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.pending_load = None;
                self.set_error("目录加载中断");
            }
        }
    }

    fn apply_listing(
        &mut self,
        result: io::Result<Vec<Entry>>,
        select: SelectAfterLoad,
        previous_selected: Option<PathBuf>,
    ) {
        match result {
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
        match select {
            SelectAfterLoad::First => {
                self.selected = 0;
                self.scroll_to = Some(0);
            }
            SelectAfterLoad::Path(path) => {
                if let Some(index) = self.select_path(&path) {
                    self.selected = index;
                    self.scroll_to = Some(index);
                }
            }
            SelectAfterLoad::Keep => {
                if let Some(path) = previous_selected
                    && let Some(index) = self.select_path(&path)
                {
                    self.selected = index;
                    self.scroll_to = Some(index);
                }
            }
        }
        self.selected = self.selected.min(self.visible.len().saturating_sub(1));
        self.preview = None;
        self.preview_path = None;
    }

    fn select_path(&self, path: &Path) -> Option<usize> {
        self.visible
            .iter()
            .position(|&i| self.entries[i].path == path)
    }

    fn ensure_watcher(&mut self) {
        if self.watched_dir.as_deref() == Some(self.cwd.as_path()) {
            return;
        }
        self._watcher = None;
        self.watch_rx = None;
        self.watch_dirty_since = None;
        self.watched_dir = Some(self.cwd.clone());
        let Some(ctx) = self.context.clone() else {
            return;
        };
        let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
        let repaint_ctx = ctx.clone();
        let Ok(mut watcher) = notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
            repaint_ctx.request_repaint();
        }) else {
            return;
        };
        if watcher
            .watch(&self.cwd, RecursiveMode::NonRecursive)
            .is_ok()
        {
            self._watcher = Some(watcher);
            self.watch_rx = Some(rx);
        }
    }

    fn poll_watcher(&mut self, ctx: Option<&egui::Context>) {
        let mut disconnected = false;
        if let Some(rx) = &self.watch_rx {
            loop {
                match rx.try_recv() {
                    Ok(Ok(event)) => {
                        if is_relevant_watch_event(&event) && self.watch_dirty_since.is_none() {
                            self.watch_dirty_since = Some(Instant::now());
                        }
                    }
                    Ok(Err(_)) => {}
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.watch_rx = None;
        }
        let Some(since) = self.watch_dirty_since else {
            return;
        };
        let elapsed = since.elapsed();
        if elapsed >= WATCH_DEBOUNCE {
            self.watch_dirty_since = None;
            self.reload();
        } else if let Some(ctx) = ctx {
            ctx.request_repaint_after(WATCH_DEBOUNCE - elapsed);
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
            self.clear_listing();
            self.cwd = entry.path;
            self.filter = None;
            self.reload_selecting(SelectAfterLoad::First);
        } else if let Err(err) = fs_util::open_with_default(&entry.path) {
            self.set_error(format!("无法打开文件: {err}"));
        }
    }

    pub fn go_parent(&mut self) {
        let Some(parent) = self.cwd.parent().map(Path::to_path_buf) else {
            return;
        };
        let came_from = self.cwd.clone();
        self.clear_listing();
        self.cwd = parent;
        self.filter = None;
        self.reload_selecting(SelectAfterLoad::Path(came_from));
    }

    pub fn jump_to(&mut self, path: PathBuf) {
        if path.is_dir() {
            self.clear_listing();
            self.cwd = path;
            self.filter = None;
            self.reload_selecting(SelectAfterLoad::First);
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

/// Non-mutating access events (opens/reads/closes) are noise: previewing a
/// file must not trigger a directory reload.
fn is_relevant_watch_event(event: &Event) -> bool {
    !matches!(event.kind, EventKind::Access(_))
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

    fn wait_for_load(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.is_loading() {
            app.poll_background(None);
            assert!(
                Instant::now() < deadline,
                "timed out waiting for directory load"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn async_reload_loads_entries_and_preserves_selection() {
        let (tmp, mut app) = app_with_files(2);
        app.handle_key(egui::Key::J, egui::Modifiers::NONE);
        let selected_before = app.selected_entry().unwrap().path.clone();
        fs::write(tmp.path().join("f99.txt"), b"new").unwrap();
        app.reload();
        assert!(app.is_loading());
        wait_for_load(&mut app);
        assert!(!app.status_error);
        assert_eq!(app.entries.len(), 3);
        assert_eq!(app.selected_entry().unwrap().path, selected_before);
    }

    #[test]
    fn navigation_keeps_only_latest_async_load() {
        let tmp = TempDir::new();
        let first = tmp.path().join("first");
        let second = tmp.path().join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(first.join("only-in-first.txt"), b"1").unwrap();
        fs::write(second.join("only-in-second.txt"), b"2").unwrap();
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        app.jump_to(first);
        app.jump_to(second.clone());
        wait_for_load(&mut app);
        assert_eq!(app.cwd, second);
        assert_eq!(app.entries.len(), 1);
        assert_eq!(app.entries[0].name, "only-in-second.txt");
    }

    #[test]
    fn go_parent_selects_directory_after_async_load() {
        let tmp = TempDir::new();
        let sub = tmp.path().join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(tmp.path().join("a.txt"), b"a").unwrap();
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        app.jump_to(sub.clone());
        wait_for_load(&mut app);
        app.go_parent();
        wait_for_load(&mut app);
        assert_eq!(app.cwd, tmp.path());
        assert_eq!(app.selected_entry().unwrap().path, sub);
    }

    #[test]
    fn access_watch_events_are_ignored() {
        use notify::event::{AccessKind, CreateKind};
        let access = Event::new(EventKind::Access(AccessKind::Any));
        let create = Event::new(EventKind::Create(CreateKind::Any));
        assert!(!is_relevant_watch_event(&access));
        assert!(is_relevant_watch_event(&create));
    }

    #[test]
    fn due_watch_event_triggers_async_reload() {
        let (_tmp, mut app) = app_with_files(1);
        app.watch_dirty_since = Some(Instant::now() - WATCH_DEBOUNCE);
        app.poll_background(None);
        assert!(app.is_loading());
        wait_for_load(&mut app);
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
