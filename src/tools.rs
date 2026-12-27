use crate::{
    action::Action,
    app::App,
    fs_util,
    keymap::{KeySpec, action_from_name},
    search::{self, Scan},
    sort::{Field, Sort},
};
use egui::{Key, Ui};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Search,
    Sort,
    Commands,
    Help,
}
struct Command {
    action: Action,
    label: String,
    keys: String,
}
fn commands(app: &App) -> Vec<Command> {
    let mut commands = vec![];
    let local = app.active_tab().local_dir().is_some();
    for (name, cn) in [
        ("search", "递归搜索"),
        ("sort", "排序"),
        ("help", "快捷键帮助"),
        ("commands", "命令面板"),
        ("open_filter", "过滤"),
        ("reload", "刷新"),
        ("toggle_hidden", "显示隐藏文件"),
        ("toggle_three_pane", "三栏布局"),
        ("toggle_theme", "切换主题"),
        ("new_tab", "新建标签"),
        ("close_tab", "关闭标签"),
        ("reopen_tab", "恢复标签"),
        ("next_tab", "下一标签"),
        ("prev_tab", "上一标签"),
        ("open_history", "历史"),
        ("open_bookmarks", "书签"),
        ("toggle_bookmark", "收藏"),
        ("go_parent", "上级目录"),
        ("enter_selected", "打开"),
        ("move_up", "上移"),
        ("move_down", "下移"),
        ("top", "首项"),
        ("bottom", "末项"),
        ("yank", "复制"),
        ("cut", "剪切"),
        ("paste", "粘贴"),
        ("undo", "撤销"),
        ("request_delete", "删除"),
        ("start_rename", "重命名"),
        ("start_new_file", "新建文件"),
        ("start_new_dir", "新建目录"),
        ("toggle_mark", "标记"),
        ("toggle_visual_select", "范围选择"),
        ("select_all", "全选"),
        ("copy_path", "复制路径"),
        ("copy_name", "复制名称"),
        ("open_terminal", "终端"),
        ("reveal_in_system", "系统定位"),
        ("calc_size", "统计大小"),
        ("extract_archive", "解压"),
        ("toggle_markdown_source", "切换源码"),
        ("prev_preview_page", "上一页"),
        ("next_preview_page", "下一页"),
        ("escape", "清除过滤"),
    ] {
        if !local
            && matches!(
                name,
                "search"
                    | "start_new_dir"
                    | "start_new_file"
                    | "start_rename"
                    | "request_delete"
                    | "cut"
                    | "paste"
                    | "yank"
                    | "open_terminal"
                    | "calc_size"
            )
        {
            continue;
        }
        let action = action_from_name(name).unwrap();
        commands.push(Command {
            action,
            label: format!("{cn}   {name}"),
            keys: String::new(),
        });
    }
    // Resolve real bindings so remaps and collisions match keyboard dispatch.
    let mut map = app.keymap.clone();
    for mask in 0..8 {
        for &key in Key::ALL {
            let spec = KeySpec {
                key,
                ctrl: mask & 1 != 0,
                shift: mask & 2 != 0,
                alt: mask & 4 != 0,
            };
            map.reset_sequence();
            let Some(action) = map.resolve(key, spec.modifiers(), app.page_step) else {
                continue;
            };
            if spec.shift
                && map.resolve(
                    key,
                    KeySpec {
                        shift: false,
                        ..spec
                    }
                    .modifiers(),
                    app.page_step,
                ) == Some(action.clone())
            {
                continue;
            }
            let Some(cmd) = commands.iter_mut().find(|c| c.action == action) else {
                continue;
            };
            if !cmd.keys.is_empty() {
                cmd.keys.push_str(" / ");
            }
            if spec.ctrl {
                cmd.keys.push_str("Ctrl/Cmd+");
            }
            if spec.alt {
                cmd.keys.push_str("Alt+");
            }
            if spec.shift {
                cmd.keys.push_str("Shift+");
            }
            cmd.keys.push_str(key.symbol_or_name());
        }
    }
    for (name, seq) in [("top", "gg"), ("next_tab", "gt"), ("prev_tab", "gT")] {
        map.reset_sequence();
        map.resolve(Key::G, egui::Modifiers::NONE, app.page_step);
        let key = if seq == "gg" { Key::G } else { Key::T };
        let mods = if seq == "gT" {
            egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::NONE
        };
        let action = action_from_name(name).unwrap();
        if map.resolve(key, mods, app.page_step) == Some(action.clone())
            && let Some(c) = commands.iter_mut().find(|c| c.action == action)
        {
            c.keys.push_str(" / ");
            c.keys.push_str(seq);
        }
    }
    commands
}
pub struct Panel {
    mode: Mode,
    composing: bool,
    query: String,
    commands: Vec<Command>,
    row: usize,
    sort: Sort,
    hidden: bool,
    scan: Option<Scan>,
    paths: Vec<PathBuf>,
    message: String,
    deadline: Option<Instant>,
    preview: Option<(PathBuf, Receiver<String>, String)>,
}
impl App {
    pub(crate) fn open_result(
        &mut self,
        path: &std::path::Path,
        locate: bool,
        include_hidden: bool,
    ) -> Result<(), String> {
        let meta = path
            .symlink_metadata()
            .map_err(|err| format!("结果已失效，请重新搜索 · {err}"))?;
        if locate {
            let parent = path
                .parent()
                .filter(|p| p.is_dir())
                .ok_or("上级目录已失效")?;
            let hidden = fs_util::is_hidden(
                &path.file_name().unwrap_or_default().to_string_lossy(),
                Some(&meta),
            );
            if hidden && !include_hidden {
                return Err("该文件已隐藏，请重新搜索".into());
            }
            self.show_hidden |= hidden;
            self.navigate_local(parent.to_owned(), Some(path.to_owned()));
        } else if path.is_dir() {
            self.jump_to(path.to_owned());
        } else if path.is_file() {
            fs_util::open_with_default(path).map_err(|err| err.to_string())?;
        } else {
            return Err("无法打开特殊文件或失效的链接".into());
        }
        Ok(())
    }

    pub fn open_tools(&mut self, mode: Mode) {
        if mode == Mode::Search && self.active_tab().local_dir().is_none() {
            self.set_status("请在本地目录搜索");
            return;
        }
        self.tools = Some(Panel {
            mode,
            composing: false,
            query: String::new(),
            commands: if matches!(mode, Mode::Commands | Mode::Help) {
                commands(self)
            } else {
                vec![]
            },
            row: 0,
            sort: self.active_tab().sort,
            hidden: self.show_hidden,
            scan: None,
            paths: vec![],
            message: String::new(),
            deadline: None,
            preview: None,
        });
    }
}
impl Panel {
    fn poll(&mut self, ui: &Ui, app: &App) {
        if let Some(deadline) = self.deadline {
            if Instant::now() >= deadline {
                self.deadline = None;
                match Scan::start(
                    &app.search_lane,
                    app.active_tab().cwd.clone(),
                    &self.query,
                    self.hidden,
                ) {
                    Ok(scan) => self.scan = Some(scan),
                    Err(err) => self.message = err.to_string(),
                }
            } else {
                ui.ctx()
                    .request_repaint_after(deadline.saturating_duration_since(Instant::now()));
            }
        }
        if let Some(scan) = &self.scan {
            ui.ctx().request_repaint_after(Duration::from_millis(30));
            for _ in 0..256 {
                match scan.rx.try_recv() {
                    Ok(path) => self.paths.push(path),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        let errors = scan.errors.load(std::sync::atomic::Ordering::Relaxed);
                        self.message = format!(
                            "{} · 跳过 {errors} 项",
                            if self.paths.len() == search::LIMIT {
                                "已达上限"
                            } else {
                                "完成"
                            }
                        );
                        self.scan = None;
                        break;
                    }
                }
            }
        }
    }
    fn preview(&mut self, ui: &mut Ui, app: &App) {
        let Some(path) = self.paths.get(self.row) else {
            return;
        };
        if self.preview.as_ref().is_some_and(|p| p.0 != *path) {
            self.preview = None;
        }
        if let Some((_, rx, text)) = &mut self.preview
            && text.is_empty()
        {
            match rx.try_recv() {
                Ok(value) => *text = value,
                Err(mpsc::TryRecvError::Disconnected) => *text = "无法读取摘要".into(),
                Err(mpsc::TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(40));
                    return;
                }
            }
        }
        if self.preview.is_none() {
            let (tx, rx) = mpsc::channel();
            let target = path.clone();
            app.summary_lane.submit(move || {
                let _ = tx.send(search::summary(&target).unwrap_or_else(|e| e.to_string()));
            });
            self.preview = Some((path.clone(), rx, String::new()));
            ui.ctx().request_repaint_after(Duration::from_millis(40));
        }
        let Some((_, _, text)) = &self.preview else {
            return;
        };
        ui.separator();
        ui.strong(path.display().to_string());
        egui::ScrollArea::vertical()
            .id_salt("summary")
            .max_height(140.)
            .show(ui, |ui| {
                ui.label(text.as_str());
            });
    }
    pub fn draw(mut self, app: &mut App, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let mut composing = self.composing;
        ctx.input(|input| {
            for event in &input.events {
                if let egui::Event::Ime(ime) = event {
                    match ime {
                        egui::ImeEvent::Preedit { text, .. } => self.composing = !text.is_empty(),
                        egui::ImeEvent::Commit(_) => {
                            self.composing = false;
                            composing = true;
                        }
                        #[allow(deprecated)]
                        egui::ImeEvent::Disabled => self.composing = false,
                        _ => {}
                    }
                }
            }
        });
        let key = |k| !composing && !self.composing && ctx.input(|i| i.key_pressed(k));
        let (escape, enter, up, down) = (
            key(Key::Escape),
            key(Key::Enter),
            key(Key::ArrowUp),
            key(Key::ArrowDown),
        );
        if escape {
            return;
        }
        let search = self.mode == Mode::Search;
        let mut locate = enter && ui.input(|i| i.modifiers.shift);
        let mut close = false;
        let mut execute = enter && self.mode != Mode::Help;
        ui.horizontal(|ui| {
            ui.heading(match self.mode {
                Mode::Search => "递归搜索",
                Mode::Sort => "排序",
                Mode::Commands => "命令面板",
                Mode::Help => "快捷键帮助",
            });
            close = ui.button("返回  Esc").clicked();
            if search {
                if ui.button("定位  Shift+Enter").clicked() {
                    locate = true;
                    execute = true;
                }
                ui.weak(app.active_tab().cwd.display().to_string());
            }
        });
        if close {
            return;
        }
        if self.mode == Mode::Sort {
            let fields = [Field::Name, Field::Size, Field::Modified, Field::Extension];
            let index = fields
                .iter()
                .position(|&f| f == self.sort.field)
                .unwrap_or(0);
            self.sort.field = fields[index
                .saturating_add_signed(down as isize - up as isize)
                .min(fields.len() - 1)];
            if key(Key::D) {
                self.sort.descending ^= true;
            }
            if key(Key::F) {
                self.sort.mix_dirs ^= true;
            }
            ui.weak("↑ ↓ 选择排序字段");
            for (f, label) in [
                (Field::Name, "名称 · 自然排序"),
                (Field::Size, "大小"),
                (Field::Modified, "修改时间"),
                (Field::Extension, "扩展名"),
            ] {
                ui.radio_value(&mut self.sort.field, f, label);
            }
            ui.checkbox(&mut self.sort.descending, "降序  D");
            ui.checkbox(&mut self.sort.mix_dirs, "文件夹与文件混排  F");
            if ui.button("应用  Enter").clicked() || enter {
                app.resort(self.sort);
                return;
            }
            app.tools = Some(self);
            return;
        }
        let mut changed = false;
        if search {
            changed = ui.checkbox(&mut self.hidden, "包括隐藏文件").changed();
        }
        let id = ui.make_persistent_id("tools-query");
        ui.memory_mut(|memory| memory.request_focus(id));
        let response = ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .id(id)
                .hint_text(if search {
                    "文件名模糊匹配或 *.rs  ·  ↑ ↓ 选择  ·  Enter 打开"
                } else if self.mode == Mode::Help {
                    "按命令名或快捷键过滤"
                } else {
                    "输入中文或英文命令  ·  ↑ ↓ 选择  ·  Enter 执行"
                })
                .desired_width(f32::INFINITY),
        );
        changed |= response.changed();
        if changed {
            self.row = 0;
            if search {
                self.scan = None;
                self.paths.clear();
                self.preview = None;

                self.message.clear();
                self.deadline = (!self.query.trim().is_empty())
                    .then(|| Instant::now() + Duration::from_millis(160));
            }
        }
        if search {
            self.poll(ui, app);
            ui.horizontal(|ui| {
                ui.label(format!("{} 项  {}", self.paths.len(), self.message));
                if self.scan.is_some() && ui.button("停止搜索").clicked() {
                    self.scan = None;
                    self.message = "已停止".into();
                }
            });
        }
        let query = self.query.to_lowercase();
        let hits: Vec<_> = self
            .commands
            .iter()
            .filter(|c| {
                search::fuzzy(&c.label, &query) || search::fuzzy(&c.keys.to_lowercase(), &query)
            })
            .collect();
        let len = if search { self.paths.len() } else { hits.len() };
        self.row = self
            .row
            .saturating_add_signed(down as isize - up as isize)
            .min(len.saturating_sub(1));
        let height = 26.;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("results")
            .max_height((ui.available_height() - if search { 200. } else { 0. }).max(90.));
        if changed || up || down {
            area = area.vertical_scroll_offset(
                self.row.saturating_sub(3) as f32 * (height + ui.spacing().item_spacing.y),
            );
        }
        area.show_rows(ui, height, len, |ui, rows| {
            for i in rows {
                let label = if search {
                    let p = &self.paths[i];
                    p.strip_prefix(&app.active_tab().cwd)
                        .unwrap_or(p)
                        .display()
                        .to_string()
                } else {
                    format!("{}    {}", hits[i].label, hits[i].keys)
                };
                let response = ui.add_sized(
                    [ui.available_width(), height],
                    egui::Button::selectable(self.row == i, label).truncate(),
                );
                if response.clicked() {
                    self.row = i;
                    execute |= (search && response.double_clicked()) || self.mode == Mode::Commands;
                }
            }
        });
        if execute {
            if !changed
                && !search
                && let Some(c) = hits.get(self.row)
            {
                app.dispatch(c.action.clone());
                ctx.request_repaint();
                return;
            }
            if let Some(path) = self.paths.get(self.row) {
                match app.open_result(path, locate, self.hidden) {
                    Ok(()) => return,
                    Err(err) => {
                        self.message = err;
                        self.preview = None;
                    }
                }
            }
        }
        if search {
            self.preview(ui, app);
        }
        app.tools = Some(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::Keymap;
    #[test]
    fn remaps_are_shown_and_shadowed_keys_are_removed() {
        let mut app = App::with_cwd(std::env::temp_dir());
        app.keymap =
            Keymap::with_keys(&[("search".into(), "q".into()), ("sort".into(), "s".into())].into());
        let list = commands(&app);
        let binding = |mode| {
            list.iter()
                .find(|c| c.action == Action::Tools(mode))
                .unwrap()
                .keys
                .to_lowercase()
        };
        assert_eq!(binding(Mode::Search), "q");
        assert_eq!(binding(Mode::Sort), "s");
        assert!(binding(Mode::Commands).contains("shift+p"));
    }
    #[test]
    fn search_captures_fast_typing_before_file_shortcuts() {
        let mut app = App::with_cwd(std::env::temp_dir());
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        for (key, text) in [(Key::S, "s"), (Key::R, "r"), (Key::T, "t")] {
            input.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            });
            input.events.push(egui::Event::Text(text.into()));
        }
        ctx.run_ui(input, |ui| crate::ui::draw(&mut app, ui, None))
            .textures_delta
            .clear();
        assert_eq!(app.tools.unwrap().query, "rt");
        assert!(app.dialog.is_none());
        assert_eq!(app.tabs.len(), 1);
    }
    #[test]
    fn tools_render_and_cancel_without_changing_directory() {
        let mut app = App::with_cwd(std::env::temp_dir());
        let ctx = egui::Context::default();
        for mode in [Mode::Commands, Mode::Help, Mode::Search, Mode::Sort] {
            app.dispatch(Action::Tools(mode));
            ctx.run_ui(Default::default(), |ui| crate::ui::draw(&mut app, ui, None))
                .textures_delta
                .clear();
            assert_eq!(app.tools.as_ref().unwrap().mode, mode);
            let mut input = egui::RawInput::default();
            input.events.push(egui::Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            });
            ctx.run_ui(input, |ui| crate::ui::draw(&mut app, ui, None))
                .textures_delta
                .clear();
            assert!(app.tools.is_none());
            assert_eq!(app.active_tab().cwd, std::env::temp_dir());
        }
    }
}
