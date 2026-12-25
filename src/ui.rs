use std::path::{Path, PathBuf};

use egui::{Align2, Color32, FontId, Key, Sense};

use crate::action::Action;
use crate::app::{App, Dialog};
use crate::fs_util::{self, Kind};
use crate::preview::{
    DirPreviewItem, MAX_DIR_PREVIEW_ITEMS, MAX_DIR_SCAN, Preview,
};

const ROW_HEIGHT: f32 = 22.0;
const META_WIDTH: f32 = 140.0;
const THREE_PANE_MIN_WIDTH: f32 = 960.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BreadcrumbSegment {
    Path(PathBuf),
    Ellipsis,
}

pub fn collapse_breadcrumbs(
    parts: &[PathBuf],
    max_segments: usize,
) -> Vec<BreadcrumbSegment> {
    if parts.is_empty() {
        return Vec::new();
    }
    if max_segments < 2 || parts.len() <= max_segments {
        return parts
            .iter()
            .cloned()
            .map(BreadcrumbSegment::Path)
            .collect();
    }
    let mut segments = Vec::with_capacity(max_segments + 1);
    segments.push(BreadcrumbSegment::Path(parts[0].clone()));
    segments.push(BreadcrumbSegment::Ellipsis);
    let tail_start = parts.len() - (max_segments - 1);
    segments.extend(
        parts[tail_start..]
            .iter()
            .cloned()
            .map(BreadcrumbSegment::Path),
    );
    segments
}

pub fn compute_edge_scroll_offset(
    current_offset: f32,
    view_height: f32,
    row_height: f32,
    target_row: usize,
) -> Option<f32> {
    let target_top = target_row as f32 * row_height;
    let target_bottom = target_top + row_height;
    if target_top < current_offset {
        Some(target_top.max(0.0))
    } else if target_bottom > current_offset + view_height {
        Some((target_bottom - view_height).max(0.0))
    } else {
        None
    }
}

fn search_id() -> egui::Id {
    #[allow(deprecated)]
    egui::Id::new("wyazi-search")
}

pub fn draw(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    app.poll_events(&ctx);

    let mut actions = Vec::new();
    handle_input(app, &ctx, &mut actions);
    dispatch_actions(app, &mut actions, &ctx);

    top_bar(app, ui, &mut actions);
    dispatch_actions(app, &mut actions, &ctx);

    app.tick_preview(&ctx);

    status_bar(app, ui, &mut actions);
    dispatch_actions(app, &mut actions, &ctx);
    let content_width = ui.available_width();
    if app.three_pane && content_width >= THREE_PANE_MIN_WIDTH {
        parent_panel(app, ui, &mut actions);
        dispatch_actions(app, &mut actions, &ctx);
    }
    preview_panel(app, ui, content_width);
    file_list(app, ui, &mut actions);
    dispatch_actions(app, &mut actions, &ctx);

    dialog_window(app, &ctx, &mut actions);
    dispatch_actions(app, &mut actions, &ctx);
    delete_confirm_window(app, &ctx, &mut actions);
    dispatch_actions(app, &mut actions, &ctx);
}

fn dispatch_actions(
    app: &mut App,
    actions: &mut Vec<Action>,
    ctx: &egui::Context,
) {
    if actions.is_empty() {
        return;
    }
    for action in actions.drain(..) {
        app.dispatch(action);
    }
    ctx.request_repaint();
}

fn handle_input(
    app: &mut App,
    ctx: &egui::Context,
    actions: &mut Vec<Action>,
) {
    let events = ctx.input(|i| i.events.clone());
    let mut ime_composing = app.ime_composing;

    for event in &events {
        if let egui::Event::Ime(ime) = event {
            match ime {
                egui::ImeEvent::Preedit { text, .. } => {
                    ime_composing = !text.is_empty();
                }
                egui::ImeEvent::Commit(_) => {
                    ime_composing = false;
                }
                #[allow(deprecated)]
                egui::ImeEvent::Disabled => {
                    ime_composing = false;
                }
                _ => {}
            }
        }
    }
    if ime_composing != app.ime_composing {
        actions.push(Action::SetImeComposing(ime_composing));
    }

    if app.dialog.is_some() {
        for event in &events {
            if let egui::Event::Key {
                key: Key::Escape,
                pressed: true,
                ..
            } = event
            {
                actions.push(Action::CancelDialog);
                break;
            }
        }
        return;
    }

    if app.pending_delete.is_some() {
        for event in &events {
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            match key {
                Key::Y | Key::Enter
                    if !modifiers.ctrl && !modifiers.alt && !modifiers.command =>
                {
                    actions.push(Action::ConfirmDelete);
                    break;
                }
                Key::N | Key::Escape => {
                    actions.push(Action::CancelDelete);
                    break;
                }
                _ => {}
            }
        }
        return;
    }

    let search_focused = ctx.memory(|m| m.has_focus(search_id()));
    if search_focused {
        let has_ime_event = events
            .iter()
            .any(|event| matches!(event, egui::Event::Ime(_)));
        for event in &events {
            let egui::Event::Key {
                key, pressed: true, ..
            } = event
            else {
                continue;
            };
            match key {
                Key::Escape => {
                    actions.push(Action::ClearFilter);
                    ctx.memory_mut(|m| m.surrender_focus(search_id()));
                }
                Key::Enter => {
                    if ime_composing || has_ime_event {
                        continue;
                    }
                    actions.push(Action::CloseFilterKeep);
                    ctx.memory_mut(|m| m.surrender_focus(search_id()));
                }
                Key::ArrowDown => {
                    if ime_composing || has_ime_event {
                        continue;
                    }
                    actions.push(Action::CloseFilterKeep);
                    ctx.memory_mut(|m| m.surrender_focus(search_id()));
                    actions.push(Action::MoveSel(1));
                }
                Key::ArrowUp => {
                    if ime_composing || has_ime_event {
                        continue;
                    }
                    actions.push(Action::CloseFilterKeep);
                    ctx.memory_mut(|m| m.surrender_focus(search_id()));
                    actions.push(Action::MoveSel(-1));
                }
                _ => {}
            }
        }
        return;
    }

    let page_step = app.page_step;
    for event in &events {
        if let egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
            && let Some(action) =
                app.keymap.resolve(*key, *modifiers, page_step)
        {
            let is_escape = matches!(action, Action::CloseFilterClear);
            let had_marks = app.active_tab().visual_anchor.is_some()
                || !app.active_tab().marked.is_empty();
            if is_escape && had_marks {
                actions.push(Action::ClearMarks);
                continue;
            }
            actions.push(action);
            if is_escape {
                actions.push(Action::ClearStatus);
            }
        }
    }
}

fn top_bar(app: &App, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let cwd = app.active_tab().cwd.clone();
    let drives = app.drives.clone();
    let show_hidden = app.show_hidden;
    let three_pane = app.three_pane;
    let filter = app.active_tab().filter.clone();
    let filter_focus = app.filter_focus;
    let visible_len = app.active_tab().visible.len();
    let is_loading = app.active_tab().loading;
    let mut panel_actions = Vec::new();

    egui::Panel::top("top_bar").show(ui, |ui| {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            if ui.button("↑").on_hover_text("上级 (h)").clicked() {
                panel_actions.push(Action::GoParent);
            }
            if ui.button("⟳").on_hover_text("刷新").clicked() {
                panel_actions.push(Action::Reload);
            }
            if ui
                .selectable_label(three_pane, "◫")
                .on_hover_text("切换三栏 (\\)")
                .clicked()
            {
                panel_actions.push(Action::ToggleThreePane);
            }

            let available = ui.available_width();
            let controls_budget =
                (available * 0.4).clamp(180.0, 300.0);
            let crumbs_budget = (available - controls_budget).max(60.0);
            let max_segments =
                ((crumbs_budget / 90.0).floor() as usize).max(2);
            let mut parts: Vec<PathBuf> =
                cwd.ancestors().map(Path::to_path_buf).collect();
            parts.retain(|p| !p.as_os_str().is_empty());
            parts.reverse();
            let segments = collapse_breadcrumbs(&parts, max_segments);
            ui.allocate_ui_with_layout(
                egui::vec2(crumbs_budget, ui.available_height()),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_clip_rect(ui.max_rect());
                    for (index, segment) in segments.iter().enumerate() {
                        if index > 0 {
                            ui.label(egui::RichText::new("›").weak());
                        }
                        match segment {
                            BreadcrumbSegment::Path(path) => {
                                let label = path
                                    .file_name()
                                    .map(|n| {
                                        n.to_string_lossy().into_owned()
                                    })
                                    .unwrap_or_else(|| {
                                        path.display().to_string()
                                    });
                                if ui
                                    .link(
                                        egui::RichText::new(label)
                                            .monospace(),
                                    )
                                    .clicked()
                                {
                                    panel_actions
                                        .push(Action::JumpTo(path.clone()));
                                }
                            }
                            BreadcrumbSegment::Ellipsis => {
                                ui.label(egui::RichText::new("…").weak());
                            }
                        }
                    }
                },
            );

            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let mut hidden = show_hidden;
                    if ui.checkbox(&mut hidden, "隐藏文件").changed() {
                        panel_actions.push(Action::ToggleHidden);
                    }
                    if ui.button("🔍").on_hover_text("过滤 (/)").clicked() {
                        panel_actions.push(Action::OpenFilter);
                    }
                    let current =
                        current_volume(&drives, &cwd).map(Path::to_path_buf);
                    egui::ComboBox::from_id_salt("drive_combo")
                        .selected_text(
                            current
                                .map(|d| d.display().to_string())
                                .unwrap_or_else(|| {
                                    volume_placeholder().to_owned()
                                }),
                        )
                        .width(80.0)
                        .show_ui(ui, |ui| {
                            for drive in &drives {
                                if ui
                                    .selectable_label(
                                        false,
                                        drive.display().to_string(),
                                    )
                                    .clicked()
                                {
                                    panel_actions
                                        .push(Action::JumpTo(drive.clone()));
                                }
                            }
                        });
                    if is_loading {
                        ui.spinner();
                    }
                    ui.weak(format!("{visible_len} 项"));
                },
            );
        });

        if let Some(filter_text) = filter {
            ui.horizontal(|ui| {
                ui.label("过滤:");
                let mut text = filter_text;
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut text)
                        .id(search_id())
                        .hint_text("输入以过滤…")
                        .desired_width(320.0),
                );
                if filter_focus {
                    resp.request_focus();
                }
                if resp.changed() {
                    panel_actions.push(Action::UpdateFilter(text.clone()));
                }
                if ui.button("✕").clicked() {
                    panel_actions.push(Action::ClearFilter);
                    panel_actions.push(Action::MoveTo(0));
                    ui.ctx()
                        .memory_mut(|m| m.surrender_focus(search_id()));
                }
            });
        }
        ui.add_space(2.0);
    });

    if app.filter_focus {
        actions.push(Action::SetFilterFocus(false));
    }
    actions.extend(panel_actions);
}

fn volume_placeholder() -> &'static str {
    #[cfg(windows)]
    {
        "盘符"
    }
    #[cfg(not(windows))]
    {
        "卷"
    }
}

/// Longest matching volume prefix, so `/Volumes/USB/work` picks `/Volumes/USB`
/// instead of `/`.
fn current_volume<'a>(volumes: &'a [PathBuf], cwd: &Path) -> Option<&'a Path> {
    volumes
        .iter()
        .filter(|volume| cwd.starts_with(volume.as_path()))
        .max_by_key(|volume| volume.components().count())
        .map(PathBuf::as_path)
}

fn status_bar(app: &App, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    egui::Panel::bottom("status_bar").show(ui, |ui| {
        ui.horizontal(|ui| {
            if app.status.is_empty() {
                ui.weak(
                    "j/k 移动 · l 打开 · h 上级 · y/x/p 复制/剪切/粘贴 · d 删除 · r 重命名 · a 新建 · Space 标记 · . 隐藏 · / 过滤",
                );
            } else {
                let color = if app.status_error {
                    Color32::from_rgb(235, 110, 110)
                } else {
                    Color32::from_rgb(140, 140, 150)
                };
                ui.colored_label(color, &app.status);
            }
            if let Some(yank) = &app.yank {
                ui.label(
                    egui::RichText::new(format!(
                        "[{} {} 项]",
                        if yank.cut { "剪切" } else { "复制" },
                        yank.paths.len()
                    ))
                    .color(Color32::from_rgb(200, 180, 90)),
                );
            }
            let tab = app.active_tab();
            if tab.visual_anchor.is_some() {
                ui.label(
                    egui::RichText::new(format!(
                        "[范围选 {} 项]",
                        tab.marked.len()
                    ))
                    .color(Color32::from_rgb(230, 185, 75)),
                );
            } else if !tab.marked.is_empty() {
                ui.label(
                    egui::RichText::new(format!(
                        "[已选 {} 项]",
                        tab.marked.len()
                    ))
                    .color(Color32::from_rgb(230, 185, 75)),
                );
            }
            if let Some(op) = &app.active_file_op {
                ui.spinner();
                let detail = if op.cancelling {
                    format!(
                        "{} {}/{}: {} 正在取消…",
                        op.label, op.completed, op.total, op.current_name
                    )
                } else {
                    format!(
                        "{} {}/{}: {}",
                        op.label, op.completed, op.total, op.current_name
                    )
                };
                ui.label(detail);
                if ui.small_button("取消").clicked() {
                    actions.push(Action::CancelFileOp);
                }
            }
        });
    });
}

fn parent_panel(app: &App, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let tab = app.active_tab();
    egui::Panel::left("parent_panel")
        .resizable(true)
        .default_size(200.0)
        .min_size(140.0)
        .max_size(320.0)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.weak("父目录");
                if tab.parent_loading {
                    ui.spinner();
                }
            });
            ui.separator();
            if tab.parent_loading && tab.parent_entries.is_empty() {
                return;
            }
            if tab.parent_cwd.is_none() {
                ui.weak("无上级目录");
                return;
            }
            if tab.parent_entries.is_empty() {
                ui.weak("空目录");
                return;
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show_rows(
                    ui,
                    ROW_HEIGHT,
                    tab.parent_entries.len(),
                    |ui, range| {
                        for row in range {
                            let entry = &tab.parent_entries[row];
                            let is_current = entry.path == tab.cwd;
                            let width = ui.available_width();
                            let (rect, resp) = ui.allocate_exact_size(
                                egui::vec2(width, ROW_HEIGHT),
                                Sense::click(),
                            );
                            if is_current {
                                ui.painter().rect_filled(
                                    rect,
                                    egui::CornerRadius::same(3),
                                    Color32::from_rgb(42, 48, 58),
                                );
                            }
                            paint_compact_entry(
                                ui, rect, &entry.name, entry.kind, is_current,
                            );
                            if entry.is_dir() && resp.clicked() {
                                actions.push(Action::JumpTo(
                                    entry.path.clone(),
                                ));
                            }
                        }
                    },
                );
        });
}

fn preview_panel(app: &App, ui: &mut egui::Ui, content_width: f32) {
    let default_width = (content_width * 0.48).clamp(360.0, 760.0);
    let max_width = (content_width * 0.70).max(360.0);
    egui::Panel::right("preview_panel")
        .resizable(true)
        .default_size(default_width)
        .min_size(240.0)
        .max_size(max_width)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.add_space(4.0);
            let Some(entry) = app.selected_entry() else {
                ui.weak("没有选中项");
                return;
            };
            ui.horizontal(|ui| {
                ui.strong(&entry.name);
                match &app.preview {
                    Some(Preview::Text { encoding, .. })
                        if *encoding != "UTF-8" =>
                    {
                        ui.weak(format!("[{encoding}]"));
                    }
                    Some(Preview::Image {
                        orig_width,
                        orig_height,
                        ..
                    }) => {
                        ui.weak(format!("{orig_width} × {orig_height}"));
                    }
                    _ => {}
                }
            });
            ui.separator();

            match &app.preview {
                None => {
                    ui.spinner();
                }
                Some(Preview::Dir {
                    total,
                    entries,
                    truncated,
                }) => {
                    if *truncated && *total >= MAX_DIR_SCAN {
                        ui.label(format!("目录 · {total}+ 项"));
                    } else {
                        ui.label(format!("目录 · {total} 项"));
                    }
                    if entries.is_empty() {
                        ui.weak("空目录");
                    } else {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for item in entries {
                                    paint_dir_preview_row(ui, item);
                                }
                                if *truncated {
                                    ui.weak(format!(
                                        "… 仅展示前 {MAX_DIR_PREVIEW_ITEMS} 项"
                                    ));
                                }
                            });
                    }
                }
                Some(Preview::Text {
                    content, language, ..
                }) => {
                    egui::ScrollArea::both()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let theme =
                                egui_extras::syntax_highlighting::CodeTheme::dark(13.0);
                            egui_extras::syntax_highlighting::code_view_ui(
                                ui, &theme, content, language,
                            );
                        });
                }
                Some(Preview::Image { texture, .. }) => {
                    let avail = ui.available_size();
                    let tex_size = texture.resolution_vec2();
                    let scale = (avail.x / tex_size.x)
                        .min(avail.y / tex_size.y)
                        .clamp(0.05, 1.0);
                    let shown = tex_size * scale;
                    ui.add(egui::Image::new(egui::load::SizedTexture::new(
                        texture.id(),
                        shown,
                    )));
                }
                Some(Preview::Binary { size }) => {
                    ui.label(format!(
                        "二进制文件 · {}",
                        fs_util::human_size(*size)
                    ));
                }
                Some(Preview::TooLarge { size, reason }) => {
                    ui.label(format!(
                        "{reason}，跳过预览 · {}",
                        fs_util::human_size(*size)
                    ));
                }
                Some(Preview::Error(message)) => {
                    ui.colored_label(Color32::from_rgb(235, 110, 110), message);
                }
            }
        });
}

fn paint_dir_preview_row(ui: &mut egui::Ui, item: &DirPreviewItem) {
    let width = ui.available_width();
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(width, ROW_HEIGHT), Sense::hover());
    paint_compact_entry(ui, rect, &item.name, item.kind, false);
}

fn reveal_menu_label() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "在 Finder 中显示 (E)"
    }
    #[cfg(windows)]
    {
        "在资源管理器中显示 (E)"
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        "在系统文件管理器中显示 (E)"
    }
    #[cfg(not(any(unix, windows)))]
    {
        "在系统文件管理器中显示 (E)"
    }
}

fn file_list(app: &App, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let tab = app.active_tab();
    let current_page_step = app.page_step;
    let has_yank = app.yank.is_some();
    egui::CentralPanel::default().show(ui, |ui| {
        if tab.visible.is_empty() {
            ui.centered_and_justified(|ui| {
                if tab.loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak("加载中…");
                    });
                } else {
                    ui.weak(if tab.entries.is_empty() {
                        "空目录"
                    } else {
                        "无匹配项"
                    });
                }
            });
            return;
        }

        let mut clicked = None;
        let mut opened = None;
        let mut area =
            egui::ScrollArea::vertical().auto_shrink([false, false]);
        if let Some(offset) = tab.scroll_offset {
            area = area.vertical_scroll_offset(offset);
        }
        let out = area.show_rows(ui, ROW_HEIGHT, tab.visible.len(), |ui, range| {
            for row in range {
                let entry = &tab.entries[tab.visible[row]];
                let selected = row == tab.selected;
                let marked = tab.marked.contains(&entry.path);
                let entry_path = entry.path.clone();
                let entry_is_dir = entry.is_dir();
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), ROW_HEIGHT),
                    Sense::click(),
                );
                if selected {
                    ui.painter().rect_filled(
                        rect,
                        egui::CornerRadius::same(3),
                        Color32::from_rgb(38, 79, 120),
                    );
                }
                paint_row(ui, rect, entry, selected, marked);
                if resp.clicked() {
                    clicked = Some(row);
                }
                if resp.double_clicked() {
                    opened = Some(row);
                }
                if resp.secondary_clicked() && !marked {
                    if !tab.marked.is_empty() || tab.visual_anchor.is_some() {
                        actions.push(Action::ClearMarks);
                    }
                    if !selected {
                        actions.push(Action::SelectRow(row));
                    }
                }
                resp.context_menu(|ui| {
                    if ui.button("打开").clicked() {
                        ui.close();
                        actions.push(Action::EnterSelected);
                    }
                    ui.separator();
                    if ui.button("复制 (y)").clicked() {
                        ui.close();
                        actions.push(Action::Yank { cut: false });
                    }
                    if ui.button("剪切 (x)").clicked() {
                        ui.close();
                        actions.push(Action::Yank { cut: true });
                    }
                    if ui
                        .add_enabled(has_yank, egui::Button::new("粘贴 (p)"))
                        .clicked()
                    {
                        ui.close();
                        actions.push(Action::Paste);
                    }
                    if ui
                        .add_enabled(
                            tab.marked.len() <= 1,
                            egui::Button::new("重命名 (r)"),
                        )
                        .clicked()
                    {
                        ui.close();
                        actions.push(Action::StartRename);
                    }
                    if ui.button("移入回收站 (d)").clicked() {
                        ui.close();
                        actions.push(Action::RequestDelete);
                    }
                    ui.separator();
                    if ui.button("复制路径 (c)").clicked() {
                        ui.close();
                        actions.push(Action::CopyPath { name_only: false });
                    }
                    if ui.button("复制文件名 (C)").clicked() {
                        ui.close();
                        actions.push(Action::CopyPath { name_only: true });
                    }
                    let terminal_target = if entry_is_dir {
                        Some(entry_path.clone())
                    } else {
                        None
                    };
                    if ui.button("在终端打开 (T)").clicked() {
                        ui.close();
                        actions.push(Action::OpenTerminal(terminal_target));
                    }
                    if ui.button(reveal_menu_label()).clicked() {
                        ui.close();
                        actions.push(Action::RevealInSystem(Some(
                            entry_path.clone(),
                        )));
                    }
                });
            }
        });

        let view_h = out.inner_rect.height();
        let half_page = ((view_h / ROW_HEIGHT).floor() as isize) / 2;
        let page_step = half_page.max(5);
        if page_step != current_page_step {
            actions.push(Action::SetPageStep(page_step));
        }
        if tab.scroll_offset.is_some() {
            actions.push(Action::SetScrollOffset(None));
        }
        if let Some(target) = tab.scroll_to {
            actions.push(Action::ClearScrollTo);
            let current_offset = out.state.clamped_offset().y;
            if let Some(offset) = compute_edge_scroll_offset(
                current_offset,
                view_h,
                ROW_HEIGHT,
                target,
            ) {
                actions.push(Action::SetScrollOffset(Some(offset)));
                ui.ctx().request_repaint();
            }
        }

        if let Some(row) = clicked {
            actions.push(Action::SelectRow(row));
        }
        if let Some(row) = opened {
            actions.push(Action::OpenRow(row));
        }
    });
}

fn marker_for(kind: Kind) -> (&'static str, Color32) {
    match kind {
        Kind::Dir => ("▸", Color32::from_rgb(110, 170, 255)),
        Kind::Link => ("↗", Color32::from_rgb(190, 140, 255)),
        Kind::File => ("·", Color32::from_rgb(120, 120, 130)),
    }
}

fn kind_name_color(kind: Kind) -> Color32 {
    match kind {
        Kind::Dir => Color32::from_rgb(110, 170, 255),
        Kind::Link => Color32::from_rgb(190, 140, 255),
        Kind::File => Color32::from_rgb(215, 215, 220),
    }
}

fn paint_compact_entry(
    ui: &egui::Ui,
    rect: egui::Rect,
    name: &str,
    kind: Kind,
    highlighted: bool,
) {
    let font = FontId::monospace(14.0);
    let y = rect.center().y;
    let (marker, marker_color) = marker_for(kind);
    let name_color = if highlighted {
        Color32::WHITE
    } else {
        kind_name_color(kind)
    };
    let painter = ui.painter();
    painter.text(
        egui::pos2(rect.left() + 10.0, y),
        Align2::LEFT_CENTER,
        marker,
        font.clone(),
        marker_color,
    );
    let name_left = rect.left() + 28.0;
    let name_right = rect.right() - 8.0;
    let name_width = (name_right - name_left).max(20.0);
    let mut label = name.to_owned();
    if kind == Kind::Dir {
        label.push('/');
    }
    let mut job =
        egui::text::LayoutJob::simple(label, font, name_color, f32::INFINITY);
    job.wrap = egui::text::TextWrapping::truncate_at_width(name_width);
    let galley = painter.layout_job(job);
    let clip_rect = egui::Rect::from_min_max(
        egui::pos2(name_left, rect.top()),
        egui::pos2(name_right, rect.bottom()),
    );
    painter.with_clip_rect(clip_rect).galley(
        egui::pos2(name_left, y - galley.size().y / 2.0),
        galley,
        name_color,
    );
}

fn paint_row(
    ui: &egui::Ui,
    rect: egui::Rect,
    entry: &fs_util::Entry,
    selected: bool,
    marked: bool,
) {
    let font = FontId::monospace(14.0);
    let meta_font = FontId::monospace(12.0);
    let y = rect.center().y;

    if marked {
        let painter = ui.painter();
        if !selected {
            painter.rect_filled(
                rect,
                egui::CornerRadius::same(3),
                Color32::from_rgba_unmultiplied(230, 185, 75, 22),
            );
        }
        let bar = egui::Rect::from_min_size(
            rect.left_top(),
            egui::vec2(3.0, rect.height()),
        );
        painter.rect_filled(
            bar,
            egui::CornerRadius::ZERO,
            Color32::from_rgb(230, 185, 75),
        );
    }

    let (marker, marker_color) = marker_for(entry.kind);
    let name_color = if selected {
        Color32::WHITE
    } else if entry.hidden {
        Color32::from_rgb(110, 110, 118)
    } else {
        kind_name_color(entry.kind)
    };

    let painter = ui.painter();
    painter.text(
        egui::pos2(rect.left() + 10.0, y),
        Align2::LEFT_CENTER,
        marker,
        font.clone(),
        marker_color,
    );

    let name_left = rect.left() + 28.0;
    let name_right = rect.right() - META_WIDTH;
    let name_width = (name_right - name_left).max(20.0);
    let mut name = entry.name.clone();
    if entry.kind == Kind::Dir {
        name.push('/');
    }
    let mut job =
        egui::text::LayoutJob::simple(name, font, name_color, f32::INFINITY);
    job.wrap = egui::text::TextWrapping::truncate_at_width(name_width);
    let galley = painter.layout_job(job);
    let clip_rect = egui::Rect::from_min_max(
        egui::pos2(name_left, rect.top()),
        egui::pos2(name_right, rect.bottom()),
    );
    painter.with_clip_rect(clip_rect).galley(
        egui::pos2(name_left, y - galley.size().y / 2.0),
        galley,
        name_color,
    );

    let meta_color = if selected {
        Color32::from_rgb(225, 225, 230)
    } else {
        Color32::from_rgb(125, 125, 135)
    };
    let size = if entry.kind == Kind::Dir {
        String::new()
    } else {
        fs_util::human_size(entry.size)
    };
    painter.text(
        egui::pos2(rect.right() - 78.0, y),
        Align2::RIGHT_CENTER,
        size,
        meta_font.clone(),
        meta_color,
    );
    painter.text(
        egui::pos2(rect.right() - 10.0, y),
        Align2::RIGHT_CENTER,
        fs_util::age(entry.modified),
        meta_font,
        meta_color,
    );
}

fn dialog_window(app: &App, ctx: &egui::Context, actions: &mut Vec<Action>) {
    let Some(dialog) = app.dialog.clone() else {
        return;
    };
    let (title, hint) = match &dialog {
        Dialog::Rename { .. } => ("重命名", "新名称"),
        Dialog::NewDir { .. } => ("新建文件夹", "文件夹名"),
        Dialog::NewFile { .. } => ("新建文件", "文件名"),
    };
    let mut value = match &dialog {
        Dialog::Rename { value, .. }
        | Dialog::NewDir { value }
        | Dialog::NewFile { value } => value.clone(),
    };
    let error_text = app.dialog_error.clone();
    let focus = app.dialog_focus;
    let ime_composing = app.ime_composing;
    let mut clear_error = false;
    let mut commit = false;
    let mut cancel = false;
    let mut refocus = false;

    egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(&mut value)
                    .hint_text(hint)
                    .desired_width(320.0),
            );
            if focus {
                resp.request_focus();
            }
            if resp.changed() {
                clear_error = true;
            }
            if let Some(message) = &error_text {
                ui.add_space(4.0);
                ui.colored_label(Color32::from_rgb(235, 110, 110), message);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("确定").clicked() {
                    commit = true;
                }
                if ui.button("取消").clicked() {
                    cancel = true;
                }
            });
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            let ime_event = ui.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::Ime(_)))
            });
            if ime_composing || ime_event {
                if resp.lost_focus() {
                    refocus = true;
                }
            } else if enter && (resp.lost_focus() || resp.has_focus()) {
                commit = true;
            }
        });

    if clear_error {
        actions.push(Action::UpdateDialogValue(value));
    }
    if refocus != focus {
        actions.push(Action::SetDialogFocus(refocus));
    }
    if cancel {
        actions.push(Action::CancelDialog);
    } else if commit {
        actions.push(Action::CommitDialog);
    }
}

fn delete_confirm_window(app: &App, ctx: &egui::Context, actions: &mut Vec<Action>) {
    let Some(pending) = app.pending_delete.clone() else {
        return;
    };
    let mut confirm = false;
    let mut cancel = false;
    egui::Window::new("确认删除")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            if pending.paths.len() <= 1 {
                let kind = if pending.single_is_dir {
                    "文件夹"
                } else {
                    "文件"
                };
                let name = pending
                    .sample_names
                    .first()
                    .map(String::as_str)
                    .unwrap_or("");
                ui.label(format!("将{kind} “{name}” 移入回收站？"));
            } else {
                ui.label(format!(
                    "将 {} 项移入回收站？",
                    pending.paths.len()
                ));
                for name in &pending.sample_names {
                    ui.weak(name);
                }
                if pending.paths.len() > pending.sample_names.len() {
                    ui.weak(format!(
                        "… 等 {} 项",
                        pending.paths.len()
                    ));
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("移入回收站 (y)").clicked() {
                    confirm = true;
                }
                if ui.button("取消 (n)").clicked() {
                    cancel = true;
                }
            });
        });
    if confirm {
        actions.push(Action::ConfirmDelete);
    } else if cancel {
        actions.push(Action::CancelDelete);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_volume_uses_longest_prefix_match() {
        let volumes = vec![
            PathBuf::from("/"),
            PathBuf::from("/Volumes/USB"),
            PathBuf::from("/Volumes/USB/extra"),
        ];
        assert_eq!(
            current_volume(&volumes, Path::new("/Volumes/USB/work")),
            Some(Path::new("/Volumes/USB"))
        );
        assert_eq!(
            current_volume(&volumes, Path::new("/Volumes/USB/extra/data")),
            Some(Path::new("/Volumes/USB/extra"))
        );
        assert_eq!(
            current_volume(&volumes, Path::new("/Users/me")),
            Some(Path::new("/"))
        );
        assert_eq!(
            current_volume(&volumes, Path::new("/Volumes/USB2")),
            Some(Path::new("/"))
        );
        assert_eq!(current_volume(&[], Path::new("/")), None);
    }

    #[test]
    fn edge_scroll_aligns_above_and_below_and_keeps_inside_rows() {
        assert_eq!(
            compute_edge_scroll_offset(50.0, 100.0, 20.0, 0),
            Some(0.0)
        );
        assert_eq!(
            compute_edge_scroll_offset(0.0, 100.0, 20.0, 7),
            Some(60.0)
        );
        assert_eq!(
            compute_edge_scroll_offset(40.0, 100.0, 20.0, 3),
            None
        );
        assert_eq!(
            compute_edge_scroll_offset(40.0, 100.0, 20.0, 2),
            None
        );
        assert_eq!(
            compute_edge_scroll_offset(40.0, 100.0, 20.0, 7),
            Some(60.0)
        );
    }

    #[test]
    fn collapse_breadcrumbs_keeps_short_paths_and_folds_long_paths() {
        let short = vec![
            PathBuf::from("/"),
            PathBuf::from("/Users"),
            PathBuf::from("/Users/me"),
        ];
        assert_eq!(
            collapse_breadcrumbs(&short, 3),
            vec![
                BreadcrumbSegment::Path(short[0].clone()),
                BreadcrumbSegment::Path(short[1].clone()),
                BreadcrumbSegment::Path(short[2].clone()),
            ]
        );

        let long = vec![
            PathBuf::from("/"),
            PathBuf::from("/Users"),
            PathBuf::from("/Users/me"),
            PathBuf::from("/Users/me/projects"),
            PathBuf::from("/Users/me/projects/wyazi"),
        ];
        assert_eq!(
            collapse_breadcrumbs(&long, 3),
            vec![
                BreadcrumbSegment::Path(long[0].clone()),
                BreadcrumbSegment::Ellipsis,
                BreadcrumbSegment::Path(long[3].clone()),
                BreadcrumbSegment::Path(long[4].clone()),
            ]
        );
        assert_eq!(
            collapse_breadcrumbs(&long, 2),
            vec![
                BreadcrumbSegment::Path(long[0].clone()),
                BreadcrumbSegment::Ellipsis,
                BreadcrumbSegment::Path(long[4].clone()),
            ]
        );
        assert!(collapse_breadcrumbs(&[], 3).is_empty());
    }
}
