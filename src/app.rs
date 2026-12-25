use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::action::Action;
use crate::bookmarks::BookmarkStore;
use crate::config::{Config, ThemeMode};
use crate::fs_util::{self, Entry};
use crate::history::{self, DirHistory};
use crate::keymap::Keymap;
use crate::preview::{
    PREVIEW_CACHE_CAPACITY, Preview, PreviewCache, PreviewKey, PreviewPipeline,
};
use crate::tab::Tab;
use crate::theme;
use crate::worker::{
    DirRequest, DirResponse, DirTarget, DirWorker, FileOpEvent, FileOpKind,
    FileOpRequest, FileOpWorker, PreviewRequest, PreviewResponse,
    PreviewWorker,
};

const PREVIEW_DEBOUNCE: Duration = Duration::from_millis(80);
/// Coalesce bursts of filesystem events before reloading the directory.
const WATCH_DEBOUNCE: Duration = Duration::from_millis(200);
const MAX_CLOSED_TABS: usize = 20;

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
    pub paths: Vec<PathBuf>,
    pub sample_names: Vec<String>,
    pub single_is_dir: bool,
}

pub struct ActiveFileOp {
    pub task_id: u64,
    pub label: String,
    pub completed: usize,
    pub total: usize,
    pub current_name: String,
    pub cancel: Arc<AtomicBool>,
    pub cancelling: bool,
}

pub struct PendingPreview {
    pub req_id: u64,
    pub entry: Entry,
    pub cache_key: PreviewKey,
    pub due: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picker {
    Bookmarks { query: String, selected: usize },
    History { query: String, selected: usize },
}

impl Picker {
    pub fn query(&self) -> &str {
        match self {
            Picker::Bookmarks { query, .. } | Picker::History { query, .. } => {
                query
            }
        }
    }

    pub fn selected(&self) -> usize {
        match self {
            Picker::Bookmarks { selected, .. }
            | Picker::History { selected, .. } => *selected,
        }
    }

    pub fn set_query(&mut self, value: String) {
        match self {
            Picker::Bookmarks { query, selected }
            | Picker::History { query, selected } => {
                *query = value;
                *selected = 0;
            }
        }
    }

    pub fn set_selected(&mut self, value: usize) {
        match self {
            Picker::Bookmarks { selected, .. }
            | Picker::History { selected, .. } => *selected = value,
        }
    }
}

pub struct App {
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
    pub closed_tabs: Vec<PathBuf>,
    pub config: Config,
    pub bookmarks: BookmarkStore,
    pub history: DirHistory,
    pub picker: Option<Picker>,
    pub picker_focus: bool,
    pub picker_scroll_to_selected: bool,
    pub show_hidden: bool,
    pub three_pane: bool,
    pub drives: Vec<PathBuf>,
    pub preview: Option<Preview>,
    pub preview_path: Option<PathBuf>,
    pub preview_key: Option<PreviewKey>,
    pub preview_req_id: u64,
    pub pending_preview: Option<PendingPreview>,
    pub preview_cache: PreviewCache,
    pub status: String,
    pub status_error: bool,
    pub yank: Option<Yank>,
    pub dialog: Option<Dialog>,
    pub dialog_error: Option<String>,
    pub dialog_focus: bool,
    pub pending_delete: Option<DeleteConfirm>,
    pub filter_focus: bool,
    pub keymap: Keymap,
    pub ime_composing: bool,
    pub page_step: isize,
    pub ctx: Option<egui::Context>,
    pub active_file_op: Option<ActiveFileOp>,
    next_dir_req_id: u64,
    next_task_id: u64,
    active_file_op_paths: Vec<PathBuf>,
    dir_worker: DirWorker,
    preview_worker: PreviewWorker,
    file_op_worker: FileOpWorker,
    _watcher: Option<RecommendedWatcher>,
    watched_dir: Option<PathBuf>,
    watch_rx: Option<Receiver<notify::Result<Event>>>,
    watch_dirty_since: Option<Instant>,
    bookmarks_path: Option<PathBuf>,
    history_path: Option<PathBuf>,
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
        let data_dir = fs_util::config_dir();
        let mut app = Self::with_storage(cwd, Some(data_dir));
        app.ctx = Some(ctx.clone());
        theme::apply_theme(ctx, app.config.theme);
        app.ensure_watcher();
        if app.three_pane {
            app.request_parent_dir();
        }
        app
    }

    #[cfg(test)]
    pub(crate) fn with_cwd(cwd: PathBuf) -> Self {
        Self::with_storage(cwd, None)
    }

    pub(crate) fn with_storage(
        cwd: PathBuf,
        data_dir: Option<PathBuf>,
    ) -> Self {
        let (config, config_warning, bookmarks, history, bookmarks_path, history_path) =
            match data_dir {
                Some(dir) => {
                    let config_path = dir.join("wyazi.toml");
                    let (config, warning) = Config::load_from(&config_path);
                    let bookmarks_path = dir.join("bookmarks.toml");
                    let history_path = dir.join("history.toml");
                    let bookmarks = BookmarkStore::load(&bookmarks_path);
                    let history = DirHistory::load(&history_path);
                    (
                        config,
                        warning,
                        bookmarks,
                        history,
                        Some(bookmarks_path),
                        Some(history_path),
                    )
                }
                None => (
                    Config::default(),
                    None,
                    BookmarkStore::default(),
                    DirHistory::default(),
                    None,
                    None,
                ),
            };
        let show_hidden = config.show_hidden;
        let three_pane = config.three_pane;
        let keymap = Keymap::with_keys(&config.keys);
        let mut app = Self {
            tabs: vec![Tab::new(cwd.clone())],
            active_tab: 0,
            closed_tabs: Vec::new(),
            config,
            bookmarks,
            history,
            picker: None,
            picker_focus: false,
            picker_scroll_to_selected: false,
            show_hidden,
            three_pane,
            drives: fs_util::drives(),
            preview: None,
            preview_path: None,
            preview_key: None,
            preview_req_id: 0,
            pending_preview: None,
            preview_cache: PreviewCache::new(PREVIEW_CACHE_CAPACITY),
            status: String::new(),
            status_error: false,
            yank: None,
            dialog: None,
            dialog_error: None,
            dialog_focus: false,
            pending_delete: None,
            filter_focus: false,
            keymap,
            ime_composing: false,
            page_step: 5,
            ctx: None,
            active_file_op: None,
            next_dir_req_id: 0,
            next_task_id: 0,
            active_file_op_paths: Vec::new(),
            dir_worker: DirWorker::spawn(),
            preview_worker: PreviewWorker::spawn(Arc::new(
                PreviewPipeline::default_pipeline(),
            )),
            file_op_worker: FileOpWorker::spawn(),
            _watcher: None,
            watched_dir: None,
            watch_rx: None,
            watch_dirty_since: None,
            bookmarks_path,
            history_path,
        };
        app.load_initial_sync();
        if let Some(warning) = config_warning {
            app.set_error(warning);
        }
        app.record_history_visit(&cwd);
        app
    }

    fn load_initial_sync(&mut self) {
        let cwd = self.active_tab().cwd.clone();
        let show_hidden = self.show_hidden;
        let result = fs_util::read_dir(&cwd, show_hidden);
        let error = match result {
            Ok(entries) => {
                let tab = self.active_tab_mut();
                tab.loaded_show_hidden = Some(show_hidden);
                tab.apply_entries(entries, None);
                None
            }
            Err(err) => {
                let tab = self.active_tab_mut();
                tab.loaded_show_hidden = Some(show_hidden);
                tab.apply_entries(Vec::new(), None);
                Some(err)
            }
        };
        if let Some(err) = error {
            self.set_error(format!("无法读取目录: {err}"));
        } else {
            self.status_error = false;
        }
    }

    pub fn active_tab(&self) -> &Tab {
        &self.tabs[self.active_tab]
    }

    pub fn active_tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active_tab]
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.active_tab().selected_entry()
    }

    fn record_history_visit(&mut self, path: &Path) {
        self.history.record(path, history::current_unix_secs());
        self.save_history();
    }

    fn save_history(&mut self) {
        let Some(path) = self.history_path.clone() else {
            return;
        };
        if let Err(err) = self.history.save(&path) {
            self.set_error(format!("无法保存目录历史: {err}"));
        }
    }

    fn save_bookmarks(&mut self) {
        let Some(path) = self.bookmarks_path.clone() else {
            return;
        };
        if let Err(err) = self.bookmarks.save(&path) {
            self.set_error(format!("无法保存书签: {err}"));
        }
    }

    pub fn new_tab(&mut self, path: PathBuf) {
        self.tabs.push(Tab::new(path.clone()));
        self.active_tab = self.tabs.len() - 1;
        self.reload_to(None);
        self.record_history_visit(&path);
    }

    fn push_closed_tab(&mut self, path: PathBuf) {
        self.closed_tabs.push(path);
        if self.closed_tabs.len() > MAX_CLOSED_TABS {
            self.closed_tabs.remove(0);
        }
    }

    pub fn close_tab(&mut self, index: usize) {
        if self.tabs.len() <= 1 {
            self.set_status("已是最后一个标签页");
            return;
        }
        if index >= self.tabs.len() {
            return;
        }
        let removed = self.tabs.remove(index);
        self.push_closed_tab(removed.cwd);
        let old_active = self.active_tab;
        if index < old_active {
            self.active_tab -= 1;
        }
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        if index == old_active {
            self.after_tab_switch();
        } else {
            self.ensure_watcher();
        }
    }

    pub fn reopen_tab(&mut self) {
        let Some(path) = self.closed_tabs.pop() else {
            self.set_status("没有可恢复的标签页");
            return;
        };
        if !path.is_dir() {
            self.set_error(format!(
                "目录不存在，无法恢复标签页: {}",
                path.display()
            ));
            return;
        }
        self.new_tab(path);
    }

    pub fn switch_tab(&mut self, index: usize) {
        if index >= self.tabs.len() || index == self.active_tab {
            return;
        }
        self.active_tab = index;
        self.after_tab_switch();
        let cwd = self.active_tab().cwd.clone();
        self.record_history_visit(&cwd);
    }

    fn after_tab_switch(&mut self) {
        self.ensure_watcher();
        self.preview = None;
        self.preview_path = None;
        self.preview_key = None;
        self.pending_preview = None;
        self.preview_req_id = self.preview_req_id.wrapping_add(1);
        if self.active_tab().loaded_show_hidden != Some(self.show_hidden) {
            self.reload();
            return;
        }
        let needs_parent = {
            let tab = self.active_tab();
            tab.parent_cwd.as_deref() != tab.cwd.parent()
        };
        if self.three_pane && needs_parent {
            self.request_parent_dir();
        }
    }

    pub fn next_tab(&mut self) {
        if self.tabs.len() <= 1 {
            return;
        }
        let next = (self.active_tab + 1) % self.tabs.len();
        self.switch_tab(next);
    }

    pub fn prev_tab(&mut self) {
        if self.tabs.len() <= 1 {
            return;
        }
        let prev = (self.active_tab + self.tabs.len() - 1) % self.tabs.len();
        self.switch_tab(prev);
    }

    pub fn toggle_theme(&mut self) {
        self.config.theme = match self.config.theme {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        };
        if let Some(ctx) = &self.ctx {
            theme::apply_theme(ctx, self.config.theme);
        }
        let label = match self.config.theme {
            ThemeMode::Dark => "暗色",
            ThemeMode::Light => "亮色",
        };
        self.set_status(format!("已切换为{label}主题"));
    }

    pub fn toggle_bookmark(&mut self) {
        let cwd = self.active_tab().cwd.clone();
        if self.bookmarks.remove(&cwd) {
            self.save_bookmarks();
            self.clamp_picker_selected();
            self.set_status(format!("已移除书签: {}", cwd.display()));
        } else if self.bookmarks.add(&cwd) {
            self.save_bookmarks();
            self.set_status(format!("已添加书签: {}", cwd.display()));
        } else {
            self.set_status("该书签已存在");
        }
    }

    pub fn open_bookmarks(&mut self) {
        self.picker = Some(Picker::Bookmarks {
            query: String::new(),
            selected: 0,
        });
        self.picker_focus = true;
        self.picker_scroll_to_selected = false;
        self.ime_composing = false;
    }

    pub fn open_history(&mut self) {
        self.picker = Some(Picker::History {
            query: String::new(),
            selected: 0,
        });
        self.picker_focus = true;
        self.picker_scroll_to_selected = false;
        self.ime_composing = false;
    }

    pub fn close_picker(&mut self) {
        self.picker = None;
        self.picker_focus = false;
        self.picker_scroll_to_selected = false;
    }

    pub fn update_picker_query(&mut self, query: String) {
        if let Some(picker) = self.picker.as_mut() {
            picker.set_query(query);
        }
    }

    pub fn picker_len(&self) -> usize {
        match &self.picker {
            Some(Picker::Bookmarks { query, .. }) => {
                self.bookmarks.filter(query).len()
            }
            Some(Picker::History { query, .. }) => self
                .history
                .search(query, history::current_unix_secs())
                .len(),
            None => 0,
        }
    }

    pub fn move_picker_selection(&mut self, delta: isize) {
        let len = self.picker_len();
        if len == 0 {
            return;
        }
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        let next = (picker.selected() as isize + delta)
            .clamp(0, len as isize - 1) as usize;
        picker.set_selected(next);
        self.picker_scroll_to_selected = true;
    }

    pub fn set_picker_selected(&mut self, index: usize) {
        let len = self.picker_len();
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        picker.set_selected(index.min(len.saturating_sub(1)));
    }

    fn clamp_picker_selected(&mut self) {
        let len = self.picker_len();
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        let selected = picker.selected();
        picker.set_selected(selected.min(len.saturating_sub(1)));
    }

    pub fn remove_bookmark(&mut self, path: &Path) {
        if self.bookmarks.remove(path) {
            self.save_bookmarks();
            self.clamp_picker_selected();
            self.picker_focus = true;
            self.set_status("已移除书签");
        }
    }

    pub fn commit_picker(&mut self) {
        let Some(picker) = self.picker.clone() else {
            return;
        };
        let path = match &picker {
            Picker::Bookmarks { query, selected } => self
                .bookmarks
                .filter(query)
                .get(*selected)
                .map(|bookmark| bookmark.path.clone()),
            Picker::History { query, selected } => self
                .history
                .search(query, history::current_unix_secs())
                .get(*selected)
                .map(|entry| entry.path.clone()),
        };
        self.picker = None;
        self.picker_focus = false;
        self.picker_scroll_to_selected = false;
        let Some(path) = path else {
            return;
        };
        if !path.is_dir() {
            self.set_error(format!("目录不存在: {}", path.display()));
            return;
        }
        self.jump_to(path);
    }

    pub fn reload(&mut self) {
        let target = self.selected_entry().map(|entry| entry.path.clone());
        self.reload_to(target);
    }

    pub fn reload_to(&mut self, target: Option<PathBuf>) {
        self.ensure_watcher();
        self.next_dir_req_id = self.next_dir_req_id.wrapping_add(1);
        let req_id = self.next_dir_req_id;
        let tab_index = self.active_tab;
        let show_hidden = self.show_hidden;
        let (tab_id, path) = match self.tabs.get_mut(tab_index) {
            Some(tab) => {
                tab.pending_select_path = target;
                tab.loading = true;
                tab.loaded_show_hidden = Some(show_hidden);
                tab.dir_req_id = req_id;
                (tab.id, tab.cwd.clone())
            }
            None => return,
        };
        self.dir_worker.submit(DirRequest {
            req_id,
            tab_id,
            path: path.clone(),
            show_hidden: self.show_hidden,
            target: DirTarget::Current,
            ctx: self.ctx.clone(),
        });
        self.request_parent_dir();
        self.invalidate_preview(&path);
    }

    fn request_parent_dir(&mut self) {
        if !self.three_pane {
            return;
        }
        let cwd = self.active_tab().cwd.clone();
        let Some(parent) = cwd.parent().map(Path::to_path_buf) else {
            let tab = self.active_tab_mut();
            tab.parent_cwd = None;
            tab.parent_entries.clear();
            tab.parent_loading = false;
            tab.parent_req_id = tab.parent_req_id.wrapping_add(1);
            return;
        };
        self.next_dir_req_id = self.next_dir_req_id.wrapping_add(1);
        let req_id = self.next_dir_req_id;
        let tab = self.active_tab_mut();
        let tab_id = tab.id;
        if tab.parent_cwd.as_deref() != Some(parent.as_path()) {
            tab.parent_entries.clear();
            tab.parent_cwd = Some(parent.clone());
        }
        tab.parent_loading = true;
        tab.parent_req_id = req_id;
        self.dir_worker.submit(DirRequest {
            req_id,
            tab_id,
            path: parent,
            show_hidden: self.show_hidden,
            target: DirTarget::Parent,
            ctx: self.ctx.clone(),
        });
    }

    pub fn toggle_three_pane(&mut self) {
        self.three_pane = !self.three_pane;
        if self.three_pane {
            self.request_parent_dir();
        }
    }

    fn invalidate_preview(&mut self, cwd: &Path) {
        self.preview_cache.invalidate_dir(cwd);
        if let Some(path) = self.preview_path.take() {
            self.preview_cache.invalidate_path(&path);
        }
        self.preview = None;
        self.preview_key = None;
        self.pending_preview = None;
        self.preview_req_id = self.preview_req_id.wrapping_add(1);
    }

    pub fn poll_events(&mut self, ctx: &egui::Context) {
        self.ctx = Some(ctx.clone());
        self.ensure_watcher();
        while let Ok(response) = self.dir_worker.try_recv() {
            self.handle_dir_response(response);
        }
        while let Ok(response) = self.preview_worker.try_recv() {
            self.handle_preview_response(ctx, response);
        }
        while let Ok(event) = self.file_op_worker.try_recv() {
            self.handle_file_op_event(event);
        }
        self.poll_watcher(Some(ctx));
    }

    fn ensure_watcher(&mut self) {
        let cwd = self.active_tab().cwd.clone();
        if self._watcher.is_some() && self.watched_dir.as_deref() == Some(cwd.as_path()) {
            return;
        }
        self._watcher = None;
        self.watch_rx = None;
        self.watch_dirty_since = None;
        let Some(ctx) = self.ctx.clone() else {
            self.watched_dir = None;
            return;
        };
        self.watched_dir = Some(cwd.clone());
        let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
        let repaint_ctx = ctx.clone();
        let Ok(mut watcher) = notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
            repaint_ctx.request_repaint();
        }) else {
            return;
        };
        if watcher.watch(&cwd, RecursiveMode::NonRecursive).is_ok() {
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

    pub(crate) fn handle_dir_response(&mut self, response: DirResponse) {
        let Some((tab_index, tab)) = self
            .tabs
            .iter_mut()
            .enumerate()
            .find(|(_, tab)| tab.id == response.tab_id)
        else {
            return;
        };
        let outcome = if response.target == DirTarget::Parent {
            if tab.parent_req_id != response.req_id
                || tab.parent_cwd.as_deref() != Some(response.path.as_path())
            {
                return;
            }
            tab.parent_loading = false;
            match response.result {
                Ok(entries) => tab.parent_entries = entries,
                Err(_) => tab.parent_entries.clear(),
            }
            return;
        } else {
            if tab.dir_req_id != response.req_id || tab.cwd != response.path {
                return;
            }
            match response.result {
                Ok(entries) => {
                    tab.apply_entries(entries, None);
                    Ok(())
                }
                Err(err) => {
                    tab.apply_entries(Vec::new(), None);
                    Err(err)
                }
            }
        };
        if tab_index != self.active_tab {
            return;
        }
        match outcome {
            Ok(()) => {
                if self.status_error
                    && self.status.starts_with("无法读取目录:")
                {
                    self.status_error = false;
                    self.status.clear();
                }
            }
            Err(err) => self.set_error(format!("无法读取目录: {err}")),
        }
    }

    pub(crate) fn handle_preview_response(
        &mut self,
        ctx: &egui::Context,
        response: PreviewResponse,
    ) {
        if response.req_id != self.preview_req_id {
            return;
        }
        let preview =
            Preview::from_data(ctx, &response.key.path, response.data);
        if !matches!(preview, Preview::Error(_)) {
            self.preview_cache.insert(response.key.clone(), preview.clone());
        }
        self.preview = Some(preview);
        self.preview_path = Some(response.key.path);
        self.pending_preview = None;
    }

    pub fn tick_preview(&mut self, ctx: &egui::Context) {
        if self.active_tab().loading {
            return;
        }
        let Some(entry) = self.selected_entry().cloned() else {
            if self.preview.is_some()
                || self.preview_path.is_some()
                || self.preview_key.is_some()
                || self.pending_preview.is_some()
            {
                self.preview = None;
                self.preview_path = None;
                self.preview_key = None;
                self.pending_preview = None;
                self.preview_req_id = self.preview_req_id.wrapping_add(1);
            }
            return;
        };
        let key = PreviewKey::from_entry(&entry, self.show_hidden);
        if self.preview_key.as_ref() != Some(&key) {
            self.preview_key = Some(key.clone());
            self.preview_req_id = self.preview_req_id.wrapping_add(1);
            self.pending_preview = None;
            if let Some(cached) = self.preview_cache.get(&key) {
                self.preview = Some(cached);
                self.preview_path = Some(entry.path.clone());
            } else {
                self.preview = None;
                self.preview_path = None;
                self.pending_preview = Some(PendingPreview {
                    req_id: self.preview_req_id,
                    entry,
                    cache_key: key,
                    due: Instant::now() + PREVIEW_DEBOUNCE,
                });
            }
        }
        if let Some(pending) = &self.pending_preview {
            let now = Instant::now();
            if now >= pending.due {
                let pending = self.pending_preview.take();
                if let Some(pending) = pending {
                    self.preview_worker.submit(PreviewRequest {
                        req_id: pending.req_id,
                        show_hidden: pending.cache_key.show_hidden,
                        entry: pending.entry,
                        key: pending.cache_key,
                        ctx: Some(ctx.clone()),
                    });
                }
            } else {
                ctx.request_repaint_after(pending.due.duration_since(now));
            }
        }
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
        self.active_tab_mut().move_sel(delta);
    }

    pub fn move_to(&mut self, index: usize) {
        self.active_tab_mut().move_to(index);
    }

    fn prepare_navigation(&mut self, cwd: PathBuf) {
        let tab = self.active_tab_mut();
        tab.cwd = cwd;
        tab.entries.clear();
        tab.visible.clear();
        tab.selected = 0;
        tab.filter = None;
        tab.scroll_to = None;
        tab.scroll_offset = Some(0.0);
        tab.clear_marks();
    }

    pub fn enter_selected(&mut self) {
        let Some(entry) = self.selected_entry().cloned() else {
            return;
        };
        if entry.is_dir() {
            let target = entry.path.clone();
            self.prepare_navigation(entry.path);
            self.reload_to(None);
            self.record_history_visit(&target);
        } else if let Err(err) = fs_util::open_with_default(&entry.path) {
            self.set_error(format!("无法打开文件: {err}"));
        }
    }

    pub fn go_parent(&mut self) {
        let Some(parent) = self.active_tab().cwd.parent() else {
            return;
        };
        let parent = parent.to_path_buf();
        let came_from = self.active_tab().cwd.clone();
        self.prepare_navigation(parent.clone());
        self.reload_to(Some(came_from));
        self.record_history_visit(&parent);
    }

    pub fn jump_to(&mut self, path: PathBuf) {
        if path.is_dir() {
            let target = path.clone();
            self.prepare_navigation(path);
            self.reload_to(None);
            self.record_history_visit(&target);
        }
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        self.reload();
    }

    /// Targets for yank/delete: marked items in list order when any exist,
    /// otherwise just the current selection.
    pub fn operation_targets(&self) -> Vec<PathBuf> {
        let tab = self.active_tab();
        if !tab.marked.is_empty() {
            return tab
                .entries
                .iter()
                .filter(|entry| tab.marked.contains(&entry.path))
                .map(|entry| entry.path.clone())
                .collect();
        }
        self.selected_entry()
            .map(|entry| vec![entry.path.clone()])
            .unwrap_or_default()
    }

    pub fn yank_selected(&mut self, cut: bool) {
        let paths = self.operation_targets();
        if paths.is_empty() {
            return;
        }
        let count = paths.len();
        self.yank = Some(Yank { paths, cut });
        let verb = if cut { "已剪切" } else { "已复制" };
        if count > 1 {
            self.set_status(format!("{verb} {count} 项"));
        } else {
            self.set_status(verb);
        }
    }

    pub fn paste(&mut self) {
        if self.active_file_op.is_some() {
            self.set_status("已有文件任务正在进行中，请等待或取消");
            return;
        }
        let Some(yank) = self.yank.clone() else {
            self.set_status("剪贴板为空");
            return;
        };
        if yank.paths.is_empty() {
            self.set_status("剪贴板为空");
            return;
        }
        let cwd = self.active_tab().cwd.clone();
        let kind = if yank.cut {
            FileOpKind::Move {
                srcs: yank.paths.clone(),
                dest_dir: cwd,
            }
        } else {
            FileOpKind::Copy {
                srcs: yank.paths.clone(),
                dest_dir: cwd,
            }
        };
        self.submit_file_op(kind, yank.paths);
    }

    fn submit_file_op(&mut self, kind: FileOpKind, paths: Vec<PathBuf>) {
        self.next_task_id = self.next_task_id.wrapping_add(1);
        let task_id = self.next_task_id;
        let cancel = Arc::new(AtomicBool::new(false));
        let total = kind.total();
        let label = kind.label().to_owned();
        self.active_file_op = Some(ActiveFileOp {
            task_id,
            label,
            completed: 0,
            total,
            current_name: String::new(),
            cancel: cancel.clone(),
            cancelling: false,
        });
        self.active_file_op_paths = paths;
        self.file_op_worker.submit(FileOpRequest {
            task_id,
            kind,
            cancel,
            ctx: self.ctx.clone(),
        });
    }

    pub fn cancel_file_op(&mut self) {
        let Some(op) = self.active_file_op.as_mut() else {
            return;
        };
        op.cancel.store(true, Ordering::Relaxed);
        op.cancelling = true;
    }

    fn handle_file_op_event(&mut self, event: FileOpEvent) {
        match event {
            FileOpEvent::Progress {
                task_id,
                completed,
                total,
                current_name,
            } => {
                if let Some(op) = self.active_file_op.as_mut()
                    && op.task_id == task_id
                {
                    op.completed = completed;
                    op.total = total;
                    op.current_name = current_name;
                }
            }
            FileOpEvent::Finished {
                task_id,
                label,
                completed,
                skipped,
                cancelled,
                errors,
                clear_yank,
            } => {
                if let Some(op) = &self.active_file_op
                    && op.task_id != task_id
                {
                    return;
                }
                self.active_file_op = None;
                let operated_paths = std::mem::take(&mut self.active_file_op_paths);
                if clear_yank && errors.is_empty() && !cancelled {
                    self.yank = None;
                }
                if !cancelled && errors.is_empty() {
                    let tab = self.active_tab_mut();
                    for path in &operated_paths {
                        tab.marked.remove(path);
                    }
                }
                if cancelled {
                    self.set_status(format!(
                        "已取消{label}（已完成 {completed} 项）"
                    ));
                } else if !errors.is_empty() {
                    let message = if errors.len() == 1 {
                        format!("{label}失败: {}", errors[0])
                    } else {
                        format!(
                            "{label} {} 项失败: {}",
                            errors.len(),
                            errors[0]
                        )
                    };
                    self.set_error(message);
                } else if completed == 0 && skipped > 0 {
                    self.set_status("源与目标目录相同，未执行粘贴");
                } else if skipped > 0 {
                    self.set_status(format!("{label}完成，跳过 {skipped} 项"));
                } else {
                    self.set_status(format!("{label}完成"));
                }
                self.reload();
            }
        }
    }

    pub fn request_delete(&mut self) {
        let targets = self.operation_targets();
        if targets.is_empty() {
            return;
        }
        let sample_names: Vec<String> = targets
            .iter()
            .take(3)
            .map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string())
            })
            .collect();
        let single_is_dir = if targets.len() == 1 {
            match self.selected_entry() {
                Some(entry) if entry.path == targets[0] => entry.is_dir(),
                _ => std::fs::symlink_metadata(&targets[0])
                    .map(|meta| meta.is_dir())
                    .unwrap_or(false),
            }
        } else {
            false
        };
        self.pending_delete = Some(DeleteConfirm {
            paths: targets,
            sample_names,
            single_is_dir,
        });
    }

    pub fn confirm_delete(&mut self) {
        let Some(pending) = self.pending_delete.take() else {
            return;
        };
        if self.active_file_op.is_some() {
            self.set_status("已有文件任务正在进行中，请等待或取消");
            return;
        }
        let paths = pending.paths.clone();
        self.submit_file_op(FileOpKind::Trash { paths: pending.paths }, paths);
    }

    pub fn copy_path(&mut self, name_only: bool) {
        let paths = self.operation_targets();
        if paths.is_empty() {
            return;
        }
        let text = fs_util::format_copy_paths(&paths, name_only);
        if let Some(ctx) = &self.ctx {
            ctx.copy_text(text);
        }
        let kind = if name_only { "文件名" } else { "路径" };
        if paths.len() > 1 {
            self.set_status(format!("已复制 {} 项{kind}", paths.len()));
        } else {
            self.set_status(format!("已复制{kind}"));
        }
    }

    pub fn open_terminal(&mut self, dir: Option<PathBuf>) {
        let dir = dir.unwrap_or_else(|| self.active_tab().cwd.clone());
        match fs_util::open_terminal(&dir) {
            Ok(()) => self.set_status(format!("已在终端打开: {}", dir.display())),
            Err(err) => self.set_error(format!("无法打开终端: {err}")),
        }
    }

    pub fn reveal_in_system(&mut self, path: Option<PathBuf>) {
        let path = path
            .or_else(|| self.selected_entry().map(|entry| entry.path.clone()))
            .unwrap_or_else(|| self.active_tab().cwd.clone());
        match fs_util::reveal_in_system(&path) {
            Ok(()) => self.set_status("已在系统文件管理器中显示"),
            Err(err) => self.set_error(format!("无法在系统文件管理器中显示: {err}")),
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
        let result: Result<Option<PathBuf>, String> = match self.dialog.as_ref() {
            None => return,
            Some(Dialog::Rename { target, value }) => {
                if let Err(message) = fs_util::validate_name(value) {
                    Err(message)
                } else {
                    let dest = target
                        .parent()
                        .unwrap_or(Path::new("."))
                        .join(value.as_str());
                    fs_util::rename_path(target, &dest)
                        .map(|()| Some(dest))
                        .map_err(|err| format!("重命名失败: {err}"))
                }
            }
            Some(Dialog::NewDir { value }) => {
                if let Err(message) = fs_util::validate_name(value) {
                    Err(message)
                } else {
                    let path = self.active_tab().cwd.join(value.as_str());
                    std::fs::create_dir(&path)
                        .map(|()| Some(path))
                        .map_err(|err| format!("新建文件夹失败: {err}"))
                }
            }
            Some(Dialog::NewFile { value }) => {
                if let Err(message) = fs_util::validate_name(value) {
                    Err(message)
                } else {
                    let path = self.active_tab().cwd.join(value.as_str());
                    std::fs::File::create_new(&path)
                        .map(|_| Some(path))
                        .map_err(|err| format!("新建文件失败: {err}"))
                }
            }
        };
        match result {
            Ok(new_path) => {
                self.dialog = None;
                self.dialog_error = None;
                self.dialog_focus = false;
                self.set_status("完成");
                self.reload_to(new_path);
            }
            Err(message) => {
                self.dialog_error = Some(message.clone());
                self.dialog_focus = true;
                self.set_error(message);
            }
        }
    }

    #[cfg(test)]
    pub fn handle_key(
        &mut self,
        key: egui::Key,
        modifiers: egui::Modifiers,
    ) {
        let page_step = self.page_step;
        let Some(action) = self.keymap.resolve(key, modifiers, page_step) else {
            return;
        };
        let is_escape = matches!(action, Action::CloseFilterClear);
        let had_marks = self.active_tab().visual_anchor.is_some()
            || !self.active_tab().marked.is_empty();
        if is_escape && had_marks {
            self.dispatch(Action::ClearMarks);
        } else {
            self.dispatch(action);
            if is_escape {
                self.dispatch(Action::ClearStatus);
            }
        }
    }

    pub fn dispatch(&mut self, action: Action) {
        match action {
            Action::MoveSel(delta) => self.move_sel(delta),
            Action::MoveTo(index) => self.move_to(index),
            Action::SelectRow(row) => self.move_to(row),
            Action::OpenRow(row) => {
                self.move_to(row);
                self.enter_selected();
            }
            Action::EnterSelected => self.enter_selected(),
            Action::GoParent => self.go_parent(),
            Action::JumpTo(path) => self.jump_to(path),
            Action::Reload => self.reload(),
            Action::ToggleHidden => self.toggle_hidden(),
            Action::ToggleThreePane => self.toggle_three_pane(),
            Action::ToggleMark => self.active_tab_mut().toggle_mark(),
            Action::ToggleVisualSelect => {
                self.active_tab_mut().toggle_visual_select();
            }
            Action::SelectAll => self.active_tab_mut().select_all(),
            Action::ClearMarks => self.active_tab_mut().clear_marks(),
            Action::Yank { cut } => self.yank_selected(cut),
            Action::Paste => self.paste(),
            Action::CancelFileOp => self.cancel_file_op(),
            Action::RequestDelete => self.request_delete(),
            Action::ConfirmDelete => self.confirm_delete(),
            Action::CancelDelete => self.cancel_delete(),
            Action::CopyPath { name_only } => self.copy_path(name_only),
            Action::OpenTerminal(path) => self.open_terminal(path),
            Action::RevealInSystem(path) => self.reveal_in_system(path),
            Action::StartRename => self.start_rename(),
            Action::StartNew { dir } => self.start_new(dir),
            Action::UpdateDialogValue(value) => {
                if let Some(dialog) = self.dialog.as_mut() {
                    let slot = match dialog {
                        Dialog::Rename { value, .. }
                        | Dialog::NewDir { value }
                        | Dialog::NewFile { value } => value,
                    };
                    *slot = value;
                }
                self.dialog_error = None;
            }
            Action::CommitDialog => self.commit_dialog(),
            Action::CancelDialog => {
                self.dialog = None;
                self.dialog_error = None;
                self.dialog_focus = false;
                self.ime_composing = false;
            }
            Action::OpenFilter => {
                self.active_tab_mut().filter = Some(String::new());
                self.filter_focus = true;
            }
            Action::UpdateFilter(text) => {
                let tab = self.active_tab_mut();
                tab.filter = Some(text);
                tab.selected = 0;
                tab.visual_anchor = None;
                tab.visual_base.clear();
                tab.recompute_visible();
            }
            Action::CloseFilterKeep => {
                self.filter_focus = false;
            }
            Action::CloseFilterClear => {
                let has_marks = {
                    let tab = self.active_tab();
                    tab.visual_anchor.is_some() || !tab.marked.is_empty()
                };
                if has_marks {
                    self.active_tab_mut().clear_marks();
                } else {
                    self.filter_focus = false;
                    let tab = self.active_tab_mut();
                    tab.filter = None;
                    tab.recompute_visible();
                }
            }
            Action::ClearFilter => {
                self.filter_focus = false;
                let tab = self.active_tab_mut();
                tab.filter = None;
                tab.visual_anchor = None;
                tab.visual_base.clear();
                tab.recompute_visible();
            }
            Action::ClearStatus => {
                self.status.clear();
                self.status_error = false;
                self.yank = None;
            }
            Action::SetPageStep(step) => {
                self.page_step = step.max(5);
            }
            Action::SetDialogFocus(focus) => {
                self.dialog_focus = focus;
            }
            Action::SetFilterFocus(focus) => {
                self.filter_focus = focus;
            }
            Action::SetImeComposing(composing) => {
                self.ime_composing = composing;
            }
            Action::SetScrollOffset(offset) => {
                self.active_tab_mut().scroll_offset = offset;
            }
            Action::ClearScrollTo => {
                self.active_tab_mut().scroll_to = None;
            }
            Action::NewTab => {
                let cwd = self.active_tab().cwd.clone();
                self.new_tab(cwd);
            }
            Action::CloseTab => {
                let index = self.active_tab;
                self.close_tab(index);
            }
            Action::CloseTabAt(index) => self.close_tab(index),
            Action::ReopenTab => self.reopen_tab(),
            Action::NextTab => self.next_tab(),
            Action::PrevTab => self.prev_tab(),
            Action::SwitchTab(index) => self.switch_tab(index),
            Action::ToggleTheme => self.toggle_theme(),
            Action::OpenBookmarks => self.open_bookmarks(),
            Action::ToggleBookmark => self.toggle_bookmark(),
            Action::OpenHistory => self.open_history(),
            Action::ClosePicker => self.close_picker(),
            Action::UpdatePickerQuery(query) => {
                self.update_picker_query(query);
            }
            Action::MovePickerSelection(delta) => {
                self.move_picker_selection(delta);
            }
            Action::SetPickerSelected(index) => {
                self.set_picker_selected(index);
            }
            Action::CommitPicker => self.commit_picker(),
            Action::RemoveBookmark(path) => {
                self.remove_bookmark(&path);
            }
            Action::SetPickerFocus(focus) => {
                self.picker_focus = focus;
            }
            Action::ClearPickerScroll => {
                self.picker_scroll_to_selected = false;
            }
        }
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

fn is_relevant_watch_event(event: &Event) -> bool {
    !matches!(event.kind, EventKind::Access(_))
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        crate::ui::draw(self, ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::PreviewData;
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

    fn drain_file_events(app: &mut App) {
        while let Ok(event) = app.file_op_worker.try_recv() {
            app.handle_file_op_event(event);
        }
    }

    fn wait_for_file_op(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            drain_file_events(app);
            if app.active_file_op.is_none() {
                break;
            }
            assert!(Instant::now() < deadline, "file operation timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn pending_g_resets_on_mapped_and_modifier_keys() {
        let (_tmp, mut app) = app_with_files(24);
        app.handle_key(egui::Key::G, egui::Modifiers::NONE);
        assert!(app.keymap.pending_g());
        app.handle_key(egui::Key::J, egui::Modifiers::NONE);
        assert!(!app.keymap.pending_g());
        assert_eq!(app.active_tab().selected, 1);

        app.active_tab_mut().selected = 5;
        app.handle_key(egui::Key::G, egui::Modifiers::NONE);
        assert!(app.keymap.pending_g());
        app.handle_key(egui::Key::G, egui::Modifiers::NONE);
        assert!(!app.keymap.pending_g());
        assert_eq!(app.active_tab().selected, 0);

        app.active_tab_mut().selected = 3;
        app.handle_key(egui::Key::J, egui::Modifiers::ALT);
        app.handle_key(egui::Key::J, egui::Modifiers::CTRL);
        assert_eq!(app.active_tab().selected, 3);

        app.handle_key(egui::Key::G, egui::Modifiers::NONE);
        app.handle_key(egui::Key::J, egui::Modifiers::ALT);
        assert!(!app.keymap.pending_g());
    }

    #[test]
    fn ctrl_d_and_ctrl_u_use_page_step_without_deleting() {
        let (_tmp, mut app) = app_with_files(24);
        app.page_step = 7;
        app.handle_key(egui::Key::D, egui::Modifiers::CTRL);
        assert_eq!(app.active_tab().selected, 7);
        assert!(app.pending_delete.is_none());
        app.handle_key(egui::Key::D, egui::Modifiers::ALT);
        assert_eq!(app.active_tab().selected, 7);
        assert!(app.pending_delete.is_none());
        app.handle_key(egui::Key::D, egui::Modifiers::NONE);
        assert!(app.pending_delete.is_some());
        app.cancel_delete();
        app.handle_key(egui::Key::U, egui::Modifiers::CTRL);
        assert_eq!(app.active_tab().selected, 0);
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
        wait_for_file_op(&mut app);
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
        wait_for_file_op(&mut app);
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
            resolve_initial_cwd(
                Some(exe_dir.clone()),
                Some(&exe_dir),
                home.clone()
            ),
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
        assert_eq!(
            app.active_tab().pending_select_path.as_deref(),
            Some(c.as_path())
        );
    }

    #[test]
    fn dispatch_dialog_and_filter_actions_update_state() {
        let (_tmp, mut app) = app_with_files(3);
        app.dispatch(Action::OpenFilter);
        assert!(app.filter_focus);
        app.dispatch(Action::UpdateFilter("f01".to_owned()));
        assert_eq!(app.active_tab().visible.len(), 1);
        app.dispatch(Action::CloseFilterKeep);
        assert!(!app.filter_focus);
        assert!(app.active_tab().filter.is_some());
        app.dispatch(Action::CloseFilterClear);
        assert!(app.active_tab().filter.is_none());
        app.dispatch(Action::StartNew { dir: false });
        assert!(app.dialog.is_some());
        app.dispatch(Action::UpdateDialogValue("note.txt".to_owned()));
        app.dispatch(Action::CancelDialog);
        assert!(app.dialog.is_none());
    }

    #[test]
    fn preview_change_during_cwd_reload_is_not_displayed() {
        let tmp = TempDir::new();
        let a = tmp.path().join("a.txt");
        fs::write(&a, b"old").unwrap();
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        let ctx = egui::Context::default();
        app.tick_preview(&ctx);
        let stale_key =
            PreviewKey::from_entry(app.selected_entry().unwrap(), false);
        let stale_req = app.preview_req_id;
        fs::write(&a, b"new content").unwrap();
        app.reload();
        assert!(app.preview_key.is_none());
        app.handle_preview_response(
            &ctx,
            PreviewResponse {
                req_id: stale_req,
                key: stale_key,
                data: PreviewData::Text {
                    content: "old".to_owned(),
                    language: "txt",
                    encoding: "UTF-8",
                },
            },
        );
        assert!(app.preview.is_none());
    }

    #[test]
    fn tick_preview_waits_while_directory_is_loading() {
        let (_tmp, mut app) = app_with_files(1);
        let ctx = egui::Context::default();
        app.reload();
        assert!(app.active_tab().loading);
        app.tick_preview(&ctx);
        assert!(app.pending_preview.is_none());
        assert!(app.preview_key.is_none());
    }

    #[test]
    fn preview_error_is_displayed_but_not_cached() {
        let (_tmp, mut app) = app_with_files(1);
        let ctx = egui::Context::default();
        app.tick_preview(&ctx);
        let key = app.preview_key.clone().expect("preview key set");
        app.handle_preview_response(
            &ctx,
            PreviewResponse {
                req_id: app.preview_req_id,
                key,
                data: PreviewData::Error("transient io error".to_owned()),
            },
        );
        assert!(matches!(app.preview, Some(Preview::Error(_))));
        assert_eq!(app.preview_cache.len(), 0);
    }

    #[test]
    fn successful_dir_response_keeps_paste_error_status() {
        let tmp = TempDir::new();
        let src = tmp.path().join("src");
        let inner = src.join("inner");
        fs::create_dir_all(&inner).unwrap();
        let mut app = App::with_cwd(inner.clone());
        app.yank = Some(Yank {
            paths: vec![src],
            cut: false,
        });
        app.paste();
        wait_for_file_op(&mut app);
        assert!(app.status_error);
        assert!(app.status.starts_with("粘贴失败:"));
        let tab_id = app.active_tab().id;
        let req_id = app.active_tab().dir_req_id;
        let path = app.active_tab().cwd.clone();
        app.handle_dir_response(DirResponse {
            req_id,
            tab_id,
            path,
            target: DirTarget::Current,
            result: Ok(Vec::new()),
        });
        assert!(app.status_error);
        assert!(app.status.starts_with("粘贴失败:"));
    }

    #[test]
    fn operation_targets_prefers_marks_in_entry_order() {
        let tmp = TempDir::new();
        for name in ["a.txt", "b.txt", "c.txt"] {
            fs::write(tmp.path().join(name), b"x").unwrap();
        }
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        app.active_tab_mut().marked.insert(tmp.path().join("c.txt"));
        app.active_tab_mut().marked.insert(tmp.path().join("a.txt"));
        assert_eq!(
            app.operation_targets(),
            vec![tmp.path().join("a.txt"), tmp.path().join("c.txt")]
        );
        app.active_tab_mut().clear_marks();
        app.move_to(1);
        assert_eq!(app.operation_targets(), vec![tmp.path().join("b.txt")]);
    }

    #[test]
    fn batch_copy_of_marked_files_completes_asynchronously() {
        let tmp = TempDir::new();
        let a = tmp.path().join("a.txt");
        let b = tmp.path().join("b.txt");
        fs::write(&a, b"A").unwrap();
        fs::write(&b, b"B").unwrap();
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        app.yank = Some(Yank {
            paths: vec![a.clone(), b.clone()],
            cut: false,
        });
        app.active_tab_mut().marked.insert(a.clone());
        app.active_tab_mut().marked.insert(b.clone());
        app.paste();
        let op = app.active_file_op.as_ref().expect("task should start");
        assert_eq!(op.total, 2);
        wait_for_file_op(&mut app);
        assert!(app.active_file_op.is_none());
        assert_eq!(
            fs::read_to_string(tmp.path().join("a (1).txt")).unwrap(),
            "A"
        );
        assert_eq!(
            fs::read_to_string(tmp.path().join("b (1).txt")).unwrap(),
            "B"
        );
        assert!(app.active_tab().marked.is_empty());
        assert_eq!(app.status, "粘贴完成");
        assert!(!app.status_error);
    }

    #[test]
    fn cancel_file_op_cancels_running_batch_copy() {
        let tmp = TempDir::new();
        let mut paths = Vec::new();
        for i in 0..300 {
            let path = tmp.path().join(format!("f{i:03}.txt"));
            fs::write(&path, vec![b'x'; 4096]).unwrap();
            paths.push(path);
        }
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        app.yank = Some(Yank {
            paths: paths.clone(),
            cut: false,
        });
        app.paste();
        app.dispatch(Action::CancelFileOp);
        if let Some(op) = &app.active_file_op {
            assert!(op.cancelling);
            assert!(op.cancel.load(Ordering::Relaxed));
        }
        wait_for_file_op(&mut app);
        assert!(app.status.contains("取消"));
        assert!(paths.iter().all(|path| path.exists()));
    }

    #[test]
    fn copy_path_action_reports_counts() {
        let (_tmp, mut app) = app_with_files(2);
        let paths = app
            .active_tab()
            .entries
            .iter()
            .map(|entry| entry.path.clone())
            .collect::<Vec<_>>();
        let tab = app.active_tab_mut();
        for path in &paths {
            tab.marked.insert(path.clone());
        }
        app.dispatch(Action::CopyPath { name_only: false });
        assert!(app.status.contains("已复制"));
        assert!(app.status.contains('2'));
        app.dispatch(Action::CopyPath { name_only: true });
        assert!(app.status.contains("文件名"));
    }

    #[test]
    fn navigation_clears_marks_and_visual_state() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("dir");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("inside.txt"), b"x").unwrap();
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        app.active_tab_mut().marked.insert(dir.clone());
        app.active_tab_mut().visual_anchor = Some(0);
        app.active_tab_mut().visual_base.insert(dir.clone());
        app.enter_selected();
        assert!(app.active_tab().marked.is_empty());
        assert!(app.active_tab().visual_anchor.is_none());
        assert!(app.active_tab().visual_base.is_empty());
    }

    #[test]
    fn request_delete_collects_batch_targets() {
        let tmp = TempDir::new();
        let a = tmp.path().join("a.txt");
        let b = tmp.path().join("b.txt");
        fs::write(&a, b"A").unwrap();
        fs::write(&b, b"B").unwrap();
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        app.active_tab_mut().marked.insert(a.clone());
        app.active_tab_mut().marked.insert(b.clone());
        app.dispatch(Action::RequestDelete);
        let pending = app.pending_delete.as_ref().expect("confirm dialog");
        assert_eq!(pending.paths, vec![a, b]);
        assert_eq!(pending.sample_names, vec!["a.txt", "b.txt"]);
        assert!(!pending.single_is_dir);
        app.cancel_delete();
        assert!(app.pending_delete.is_none());
    }

    #[test]
    fn escape_clears_marks_before_filter() {
        let (_tmp, mut app) = app_with_files(3);
        app.active_tab_mut().filter = Some(String::new());
        app.active_tab_mut().recompute_visible();
        let first = app.active_tab().entries[0].path.clone();
        app.active_tab_mut().marked.insert(first);
        app.active_tab_mut().visual_anchor = Some(0);
        app.handle_key(egui::Key::Escape, egui::Modifiers::NONE);
        assert!(app.active_tab().marked.is_empty());
        assert!(app.active_tab().visual_anchor.is_none());
        assert!(app.active_tab().filter.is_some());

        app.handle_key(egui::Key::Escape, egui::Modifiers::NONE);
        assert!(app.active_tab().filter.is_none());
        app.yank_selected(false);
        assert!(app.yank.is_some());
        app.handle_key(egui::Key::Escape, egui::Modifiers::NONE);
        assert!(app.yank.is_none());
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
        app.poll_watcher(None);
        assert!(app.active_tab().loading);
    }

    fn collect_dir_responses(app: &mut App, wait: Duration) -> Vec<DirResponse> {
        let deadline = Instant::now() + wait;
        let mut responses = Vec::new();
        loop {
            while let Ok(response) = app.dir_worker.try_recv() {
                responses.push(response);
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        responses
    }

    #[test]
    fn two_pane_mode_never_requests_parent_directory() {
        let tmp = TempDir::new();
        let child = tmp.path().join("child");
        fs::create_dir_all(&child).unwrap();
        let mut app = App::with_cwd(child);
        assert!(!app.three_pane);
        app.reload();
        let responses = collect_dir_responses(&mut app, Duration::from_millis(150));
        assert!(!responses.is_empty());
        assert!(
            responses
                .iter()
                .all(|response| response.target == DirTarget::Current),
            "two-pane mode must not submit Parent requests"
        );
        assert!(app.active_tab().parent_cwd.is_none());
        assert!(app.active_tab().parent_entries.is_empty());
    }

    #[test]
    fn enabling_three_pane_loads_parent_directory_asynchronously() {
        let tmp = TempDir::new();
        let child = tmp.path().join("child");
        fs::create_dir_all(&child).unwrap();
        let sibling = tmp.path().join("sibling");
        fs::create_dir_all(&sibling).unwrap();
        let mut app = App::with_cwd(child.clone());
        app.dispatch(Action::ToggleThreePane);
        assert!(app.three_pane);
        assert_eq!(
            app.active_tab().parent_cwd.as_deref(),
            Some(tmp.path())
        );
        // Wait for the parent request submitted on toggle.
        let responses =
            collect_dir_responses(&mut app, Duration::from_millis(300));
        let parent = responses
            .iter()
            .find(|response| response.target == DirTarget::Parent)
            .expect("parent request should be submitted");
        assert_eq!(parent.path, tmp.path());
        for response in responses {
            app.handle_dir_response(response);
        }
        let tab = app.active_tab();
        assert!(!tab.parent_loading);
        assert_eq!(tab.parent_cwd.as_deref(), Some(tmp.path()));
        assert!(
            tab.parent_entries.iter().any(|entry| entry.path == sibling),
            "parent entries should include sibling directories"
        );
    }

    #[test]
    fn stale_parent_response_is_discarded() {
        let tmp = TempDir::new();
        let child = tmp.path().join("child");
        fs::create_dir_all(&child).unwrap();
        let mut app = App::with_cwd(child);
        app.dispatch(Action::ToggleThreePane);
        let tab_id = app.active_tab().id;
        let current_id = app.active_tab().parent_req_id;
        let stale_id = current_id - 1;
        let parent_path = app.active_tab().parent_cwd.clone().unwrap();
        let junk = Entry {
            name: "stale".to_owned(),
            path: parent_path.join("stale"),
            kind: fs_util::Kind::Dir,
            size: 0,
            modified: None,
            hidden: false,
        };
        app.handle_dir_response(DirResponse {
            req_id: stale_id,
            tab_id,
            path: parent_path.clone(),
            target: DirTarget::Parent,
            result: Ok(vec![junk]),
        });
        assert!(app.active_tab().parent_entries.is_empty());
        assert!(app.active_tab().parent_loading);

        let fresh_path = parent_path.join("fresh");
        app.handle_dir_response(DirResponse {
            req_id: current_id,
            tab_id,
            path: parent_path,
            target: DirTarget::Parent,
            result: Ok(vec![Entry {
                name: "fresh".to_owned(),
                path: fresh_path,
                kind: fs_util::Kind::Dir,
                size: 0,
                modified: None,
                hidden: false,
            }]),
        });
        let tab = app.active_tab();
        assert!(!tab.parent_loading);
        assert_eq!(tab.parent_entries.len(), 1);
        assert_eq!(tab.parent_entries[0].name, "fresh");
    }

    #[test]
    fn new_switch_close_and_reopen_tabs_preserve_independent_state() {
        let (_tmp, mut app) = app_with_files(4);
        let first_cwd = app.active_tab().cwd.clone();
        let marked_path = app.active_tab().entries[0].path.clone();
        {
            let tab = app.active_tab_mut();
            tab.selected = 2;
            tab.filter = Some("f".to_owned());
            tab.scroll_offset = Some(12.0);
            tab.marked.insert(marked_path.clone());
        }
        app.dispatch(Action::NewTab);
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active_tab, 1);
        app.active_tab_mut().selected = 1;

        app.dispatch(Action::SwitchTab(0));
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.active_tab().selected, 2);
        assert_eq!(app.active_tab().filter.as_deref(), Some("f"));
        assert_eq!(app.active_tab().scroll_offset, Some(12.0));
        assert!(app.active_tab().marked.contains(&marked_path));

        app.dispatch(Action::SwitchTab(1));
        assert_eq!(app.active_tab().selected, 1);
        app.dispatch(Action::SwitchTab(99));
        assert_eq!(app.active_tab, 1);
        app.dispatch(Action::NextTab);
        assert_eq!(app.active_tab, 0);
        app.dispatch(Action::PrevTab);
        assert_eq!(app.active_tab, 1);

        app.dispatch(Action::CloseTab);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.closed_tabs.len(), 1);
        assert_eq!(app.closed_tabs[0], first_cwd);

        app.dispatch(Action::CloseTab);
        assert_eq!(app.tabs.len(), 1);
        assert!(app.status.contains("已是最后一个标签页"));

        app.dispatch(Action::ReopenTab);
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.active_tab().cwd, first_cwd);
        assert!(app.closed_tabs.is_empty());
    }

    #[test]
    fn close_tab_at_and_reopen_missing_directory_reports_error() {
        let tmp = TempDir::new();
        let gone = tmp.path().join("gone");
        fs::create_dir_all(&gone).unwrap();
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        app.new_tab(gone.clone());
        assert_eq!(app.active_tab, 1);
        app.dispatch(Action::CloseTabAt(1));
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.closed_tabs, vec![gone.clone()]);
        fs::remove_dir_all(&gone).unwrap();
        app.dispatch(Action::ReopenTab);
        assert!(app.status_error);
        assert!(app.status.contains("不存在"));
        assert_eq!(app.tabs.len(), 1);
        assert!(app.closed_tabs.is_empty());
    }

    #[test]
    fn closed_tabs_are_capped_at_twenty() {
        let tmp = TempDir::new();
        for i in 0..25 {
            fs::create_dir_all(tmp.path().join(format!("d{i:02}"))).unwrap();
        }
        let mut app = App::with_cwd(tmp.path().to_path_buf());
        for i in 0..25 {
            app.new_tab(tmp.path().join(format!("d{i:02}")));
            let index = app.active_tab;
            app.close_tab(index);
        }
        assert_eq!(app.closed_tabs.len(), MAX_CLOSED_TABS);
        assert_eq!(app.closed_tabs.last().unwrap(), &tmp.path().join("d24"));
    }

    #[test]
    fn toggle_theme_switches_between_dark_and_light() {
        let (_tmp, mut app) = app_with_files(1);
        assert_eq!(app.config.theme, ThemeMode::Dark);
        app.dispatch(Action::ToggleTheme);
        assert_eq!(app.config.theme, ThemeMode::Light);
        assert!(app.status.contains("亮色"));
        app.dispatch(Action::ToggleTheme);
        assert_eq!(app.config.theme, ThemeMode::Dark);
        assert!(app.status.contains("暗色"));
    }

    #[test]
    fn toggle_bookmark_adds_removes_and_persists_to_temp_dir() {
        let tmp = TempDir::new();
        let data_dir = tmp.path().join("data");
        let work = tmp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        let mut app = App::with_storage(work.clone(), Some(data_dir.clone()));
        app.dispatch(Action::ToggleBookmark);
        assert_eq!(app.bookmarks.bookmarks.len(), 1);
        assert_eq!(app.bookmarks.bookmarks[0].path, work);
        assert!(data_dir.join("bookmarks.toml").exists());
        assert!(app.status.contains("已添加书签"));
        let saved = BookmarkStore::load(&data_dir.join("bookmarks.toml"));
        assert_eq!(saved.bookmarks.len(), 1);

        app.dispatch(Action::ToggleBookmark);
        assert!(app.bookmarks.bookmarks.is_empty());
        assert!(app.status.contains("已移除书签"));
        let saved = BookmarkStore::load(&data_dir.join("bookmarks.toml"));
        assert!(saved.bookmarks.is_empty());
    }

    #[test]
    fn bookmark_picker_filters_jumps_and_removes() {
        let tmp = TempDir::new();
        let data_dir = tmp.path().join("data");
        let root = tmp.path().join("root");
        let target = tmp.path().join("target-dir");
        let other = tmp.path().join("other-dir");
        for dir in [&root, &target, &other] {
            fs::create_dir_all(dir).unwrap();
        }
        let mut app = App::with_storage(root.clone(), Some(data_dir));
        app.bookmarks.add(&target);
        app.bookmarks.add(&other);
        app.dispatch(Action::OpenBookmarks);
        assert!(matches!(app.picker, Some(Picker::Bookmarks { .. })));
        app.dispatch(Action::UpdatePickerQuery("target".to_owned()));
        assert_eq!(app.picker_len(), 1);
        app.dispatch(Action::CommitPicker);
        assert!(app.picker.is_none());
        assert_eq!(app.active_tab().cwd, target);

        app.dispatch(Action::OpenBookmarks);
        app.dispatch(Action::UpdatePickerQuery("other".to_owned()));
        app.dispatch(Action::RemoveBookmark(other.clone()));
        assert!(
            app.bookmarks
                .bookmarks
                .iter()
                .all(|bookmark| bookmark.path != other)
        );
        assert_eq!(app.picker_len(), 0);
        app.dispatch(Action::ClosePicker);
        assert!(app.picker.is_none());
    }

    #[test]
    fn history_picker_jumps_to_recorded_directory_and_errors_if_missing() {
        let tmp = TempDir::new();
        let data_dir = tmp.path().join("data");
        let root = tmp.path().join("root");
        let target = tmp.path().join("history-target");
        for dir in [&root, &target] {
            fs::create_dir_all(dir).unwrap();
        }
        let mut app = App::with_storage(root.clone(), Some(data_dir.clone()));
        app.jump_to(target.clone());
        assert_eq!(app.active_tab().cwd, target);
        assert!(
            app.history
                .entries
                .iter()
                .any(|entry| entry.path == target)
        );
        assert!(data_dir.join("history.toml").exists());
        app.jump_to(root.clone());
        assert_eq!(app.active_tab().cwd, root);

        app.dispatch(Action::OpenHistory);
        app.dispatch(Action::UpdatePickerQuery("history-target".to_owned()));
        assert_eq!(app.picker_len(), 1);
        app.dispatch(Action::CommitPicker);
        assert_eq!(app.active_tab().cwd, target);

        fs::remove_dir_all(&target).unwrap();
        app.dispatch(Action::OpenBookmarks);
        app.bookmarks.add(&target);
        app.dispatch(Action::UpdatePickerQuery("history-target".to_owned()));
        app.dispatch(Action::CommitPicker);
        assert!(app.status_error);
        assert!(app.status.contains("目录不存在"));
        assert_eq!(app.active_tab().cwd, target);
    }

    #[test]
    fn picker_selection_moves_and_clamps() {
        let tmp = TempDir::new();
        let root = tmp.path().join("root");
        fs::create_dir_all(&root).unwrap();
        let mut app = App::with_cwd(root.clone());
        for name in ["alpha", "alphabet", "alpine"] {
            fs::create_dir_all(tmp.path().join(name)).unwrap();
            app.bookmarks.add(&tmp.path().join(name));
        }
        app.dispatch(Action::OpenBookmarks);
        app.dispatch(Action::UpdatePickerQuery("alp".to_owned()));
        assert_eq!(app.picker_len(), 3);
        app.dispatch(Action::MovePickerSelection(1));
        app.dispatch(Action::MovePickerSelection(1));
        assert_eq!(app.picker.as_ref().unwrap().selected(), 2);
        app.dispatch(Action::MovePickerSelection(5));
        assert_eq!(app.picker.as_ref().unwrap().selected(), 2);
        app.dispatch(Action::MovePickerSelection(-5));
        assert_eq!(app.picker.as_ref().unwrap().selected(), 0);
        app.dispatch(Action::UpdatePickerQuery("alpine".to_owned()));
        assert_eq!(app.picker.as_ref().unwrap().selected(), 0);
        app.dispatch(Action::SetPickerSelected(99));
        assert_eq!(app.picker.as_ref().unwrap().selected(), 0);
    }

    #[test]
    fn closing_earlier_tab_does_not_drop_inflight_dir_response() {
        let tmp = TempDir::new();
        let dir_a = tmp.path().join("a");
        let dir_b = tmp.path().join("b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        let file_b = dir_b.join("hello.txt");
        fs::write(&file_b, b"hi").unwrap();

        let mut app = App::with_cwd(dir_a);
        app.new_tab(dir_b.clone());
        assert_eq!(app.active_tab, 1);
        let tab_b_id = app.tabs[1].id;
        let req_id = app.tabs[1].dir_req_id;
        assert!(app.tabs[1].loading);

        // Close tab 0 before tab 1's directory response arrives.
        app.dispatch(Action::CloseTabAt(0));
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.active_tab().cwd, dir_b);

        // Response carries tab_b's stable tab_id and lands cleanly even after index shifted.
        app.handle_dir_response(DirResponse {
            req_id,
            tab_id: tab_b_id,
            path: dir_b,
            target: DirTarget::Current,
            result: Ok(vec![Entry {
                name: "hello.txt".to_owned(),
                path: file_b,
                kind: fs_util::Kind::File,
                size: 2,
                modified: None,
                hidden: false,
            }]),
        });
        assert!(!app.active_tab().loading);
        assert_eq!(app.active_tab().entries.len(), 1);
        assert_eq!(app.active_tab().entries[0].name, "hello.txt");
    }

    #[test]
    fn switching_tab_after_toggle_hidden_reloads_stale_tab() {
        let (_tmp, mut app) = app_with_files(2);
        app.dispatch(Action::NewTab);
        assert_eq!(app.active_tab, 1);
        app.tabs[0].loading = false;

        app.dispatch(Action::ToggleHidden);
        assert!(app.show_hidden);
        assert_eq!(app.tabs[1].loaded_show_hidden, Some(true));
        assert_eq!(app.tabs[0].loaded_show_hidden, Some(false));

        app.dispatch(Action::SwitchTab(0));
        assert!(app.tabs[0].loading);
        assert_eq!(app.tabs[0].loaded_show_hidden, Some(true));
    }
}
