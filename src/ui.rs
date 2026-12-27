use std::path::{Path, PathBuf};

use egui::text::{LayoutJob, TextFormat};
use egui::{Align2, Color32, FontId, Key, Sense};

use crate::action::Action;
use crate::app::{App, Dialog, Picker};
use crate::archive;
use crate::config::ThemeMode;
use crate::drag_out;
use crate::fs_util::{self, Kind};
use crate::history;
use crate::markdown::{InlineSpan, MAX_MD_BLOCKS, MarkdownBlock, MarkdownDoc};
use crate::media;
use crate::office::{
    DocBlock, MAX_SHEETS, MAX_SHEET_COLS, MAX_SHEET_ROWS, OfficeDocument,
    OfficeSlides, OfficeSpreadsheet,
};
use crate::preview::{
    DirPreviewItem, MAX_DIR_PREVIEW_ITEMS, MAX_DIR_SCAN, Preview,
};
use crate::theme::ThemePalette;
use crate::vfs::VfsLocation;

const META_WIDTH: f32 = 140.0;
const THREE_PANE_MIN_WIDTH: f32 = 960.0;

fn row_height_for(font_size: f32) -> f32 {
    (font_size * 1.55).max(22.0)
}

fn picker_id() -> egui::Id {
    #[allow(deprecated)]
    egui::Id::new("wyazi-picker")
}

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
    row_spacing: f32,
    margin_top: f32,
    margin_bottom: f32,
    target_row: usize,
) -> Option<f32> {
    if view_height <= 0.0 {
        return None;
    }
    let row_stride = row_height + row_spacing;
    let target_top = margin_top + target_row as f32 * row_stride;
    let target_bottom = target_top + row_height;
    let desired_top = (target_top - margin_top).max(0.0);
    let desired_bottom = target_bottom + margin_bottom;
    if desired_top < current_offset {
        Some(desired_top)
    } else if desired_bottom > current_offset + view_height {
        Some((desired_bottom - view_height).max(0.0))
    } else {
        None
    }
}

fn search_id() -> egui::Id {
    #[allow(deprecated)]
    egui::Id::new("wyazi-search")
}

pub fn draw(
    app: &mut App,
    ui: &mut egui::Ui,
    frame: Option<&eframe::Frame>,
) {
    let ctx = ui.ctx().clone();
    app.poll_events(&ctx);
    if let Some(panel) = app.tools.take() {
        egui::CentralPanel::default().show(ui, |ui| panel.draw(app, ui));
        return;
    }

    let mut actions = Vec::new();
    handle_input(app, &ctx, &mut actions);
    if actions.iter().any(|action| matches!(action, Action::Tools(_))) {
        dispatch_actions(app, &mut actions, &ctx, frame);
        if let Some(panel) = app.tools.take() {
            egui::CentralPanel::default().show(ui, |ui| panel.draw(app, ui));
            return;
        }
    }
    if app.drag_initiated
        && ctx.input(|i| {
            !i.pointer.primary_down() || i.pointer.primary_pressed()
        })
    {
        actions.push(Action::SetDragInitiated(false));
    }
    let dropped: Vec<PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|file| file.path().to_path_buf())
            .filter(|path| !path.as_os_str().is_empty())
            .collect()
    });
    if !dropped.is_empty() {
        actions.push(Action::DropFiles(dropped));
    }
    dispatch_actions(app, &mut actions, &ctx, frame);

    top_bar(app, ui, &mut actions);
    dispatch_actions(app, &mut actions, &ctx, frame);

    let palette = ThemePalette::for_mode(app.config.theme);
    let font_size = app.config.font_size;
    let row_height = row_height_for(font_size);

    app.tick_preview(&ctx);

    status_bar(app, ui, &mut actions, &palette);
    dispatch_actions(app, &mut actions, &ctx, frame);
    let content_width = ui.available_width();
    if app.three_pane && content_width >= THREE_PANE_MIN_WIDTH {
        parent_panel(
            app,
            ui,
            &mut actions,
            &palette,
            font_size,
            row_height,
        );
        dispatch_actions(app, &mut actions, &ctx, frame);
    }
    preview_panel(
        app,
        ui,
        &mut actions,
        content_width,
        &palette,
        font_size,
        row_height,
    );
    file_list(app, ui, &mut actions, &palette, font_size, row_height);
    dispatch_actions(app, &mut actions, &ctx, frame);

    dialog_window(app, &ctx, &mut actions, &palette);
    dispatch_actions(app, &mut actions, &ctx, frame);
    delete_confirm_window(app, &ctx, &mut actions);
    dispatch_actions(app, &mut actions, &ctx, frame);
    picker_window(app, &ctx, &mut actions);
    dispatch_actions(app, &mut actions, &ctx, frame);
    if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
        draw_drop_overlay(app, &ctx, &palette, font_size);
    }
}

#[allow(deprecated)]
fn draw_drop_overlay(
    app: &App,
    ctx: &egui::Context,
    palette: &ThemePalette,
    font_size: f32,
) {
    let message = if app.active_tab().location.is_archive() {
        "压缩包内为只读模式，无法拖入文件"
    } else {
        "松开鼠标以复制到当前目录"
    };
    egui::Area::new(egui::Id::new("drop_overlay"))
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(palette.drop_overlay_bg)
                .stroke(egui::Stroke::new(2.0, palette.drop_overlay_border))
                .corner_radius(egui::CornerRadius::same(10))
                .inner_margin(egui::Margin::same(24))
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(message)
                            .size(font_size * 1.2)
                            .strong()
                            .color(palette.selected_text),
                    );
                });
        });
}

fn dispatch_actions(
    app: &mut App,
    actions: &mut Vec<Action>,
    ctx: &egui::Context,
    frame: Option<&eframe::Frame>,
) {
    if actions.is_empty() {
        return;
    }
    for action in actions.drain(..) {
        match action {
            Action::StartDragOut { row } => {
                app.start_drag_out(row, frame);
            }
            other => app.dispatch(other),
        }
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

    if app.picker.is_some() {
        let has_ime_event = events
            .iter()
            .any(|event| matches!(event, egui::Event::Ime(_)));
        let ime = ime_composing || has_ime_event;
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
            let ctrl = modifiers.ctrl || modifiers.command;
            match key {
                Key::Escape => actions.push(Action::ClosePicker),
                // The drive picker commits after its text edit has consumed this frame.
                Key::Enter if !ime && !matches!(app.picker, Some(Picker::Drives { .. })) => {
                    actions.push(Action::CommitPicker);
                }
                Key::ArrowDown if !ime => {
                    actions.push(Action::MovePickerSelection(1));
                }
                Key::ArrowUp if !ime => {
                    actions.push(Action::MovePickerSelection(-1));
                }
                Key::J | Key::N
                    if !ime && ctrl && !modifiers.alt && !modifiers.shift =>
                {
                    actions.push(Action::MovePickerSelection(1));
                }
                Key::K | Key::P
                    if !ime && ctrl && !modifiers.alt && !modifiers.shift =>
                {
                    actions.push(Action::MovePickerSelection(-1));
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
    let has_preview_selection = ctx
        .plugin::<egui::text_selection::LabelSelectionState>()
        .lock()
        .has_selection();
    for (index, event) in events.iter().enumerate() {
        let egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        else {
            continue;
        };
        if has_preview_selection {
            if *key == Key::Escape {
                ctx.plugin::<egui::text_selection::LabelSelectionState>()
                    .lock()
                    .clear_selection();
                continue;
            }
            if *key == Key::C
                && (modifiers.ctrl || modifiers.command)
                && !modifiers.shift
                && !modifiers.alt
            {
                continue;
            }
        }
        let resolved = app.keymap.resolve(*key, *modifiers, page_step);
        let Some(action) = resolved else {
            continue;
        };
        if matches!(action, Action::Tools(_))
            || (matches!(action, Action::GoParent) && app.at_drive_root())
        {
            // Route keys typed in the same frame to the new panel. Skip the
            // opener and its own text event so "s" starts an empty search.
            let mut start = index + 1;
            if matches!(events.get(start), Some(egui::Event::Text(_)))
                && !matches!(key, Key::Backspace | Key::ArrowLeft)
                && !modifiers.command && !modifiers.ctrl
            {
                start += 1;
            }
            ctx.input_mut(|input| input.events = events[start..].to_vec());
            actions.push(action);
            break;
        }
        let is_escape = matches!(action, Action::CloseFilterClear);
        let had_marks = app.active_tab().visual_anchor.is_some()
            || !app.active_tab().marked.is_empty();
        if is_escape && had_marks {
            actions.push(Action::ClearMarks);
            continue;
        }
        if is_escape && app.active_size_calc.is_some() {
            actions.push(Action::CancelSizeCalc);
            continue;
        }
        actions.push(action);
        if is_escape {
            actions.push(Action::ClearStatus);
        }
    }
}

fn top_bar(app: &App, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let cwd = app.active_tab().cwd.clone();
    let location = app.active_tab().location.clone();
    let drives = app.drives.clone();
    let show_hidden = app.show_hidden;
    let three_pane = app.three_pane;
    let theme_mode = app.config.theme;
    let filter = app.active_tab().filter.clone();
    let filter_focus = app.filter_focus;
    let visible_len = app.active_tab().visible.len();
    let is_loading = app.active_tab().loading;
    let show_tabs = app.tabs.len() > 1;
    let tabs_info: Vec<(String, String, bool)> = app
        .tabs
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            let short = truncate_tab_title(&tab.title(), 24);
            (
                format!("{}: {short}", index + 1),
                tab.location.display_path(),
                index == app.active_tab,
            )
        })
        .collect();
    let mut panel_actions = Vec::new();

    egui::Panel::top("top_bar").show(ui, |ui| {
        ui.add_space(2.0);
        if show_tabs {
            ui.horizontal(|ui| {
                let plus_reserve = 32.0;
                let strip_width = (ui.available_width() - plus_reserve).max(80.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(strip_width, ui.available_height()),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        egui::ScrollArea::horizontal()
                            .id_salt("tab_bar_scroll")
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                            )
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    for (index, (label, tooltip, active)) in
                                        tabs_info.iter().enumerate()
                                    {
                                        if ui
                                            .selectable_label(*active, label)
                                            .on_hover_text(tooltip)
                                            .clicked()
                                        {
                                            panel_actions
                                                .push(Action::SwitchTab(index));
                                        }
                                        if ui
                                            .small_button("×")
                                            .on_hover_text("关闭标签")
                                            .clicked()
                                        {
                                            panel_actions.push(
                                                Action::CloseTabAt(index),
                                            );
                                        }
                                    }
                                });
                            });
                    },
                );
                if ui
                    .small_button("+")
                    .on_hover_text("新建标签 (t)")
                    .clicked()
                {
                    panel_actions.push(Action::NewTab);
                }
            });
            ui.separator();
        }
        ui.horizontal(|ui| {
            let parent_hint = if app.at_drive_root() {
                "此电脑 · 切换盘符 (h)"
            } else {
                "上级 (h)"
            };
            if ui.button("↑").on_hover_text(parent_hint).clicked() {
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
            let mut parts: Vec<PathBuf> = match &location {
                VfsLocation::Local(dir) => {
                    dir.ancestors().map(Path::to_path_buf).collect()
                }
                VfsLocation::Archive { archive, .. } => archive
                    .parent()
                    .map(|parent| {
                        parent.ancestors().map(Path::to_path_buf).collect()
                    })
                    .unwrap_or_default(),
            };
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
                    if let VfsLocation::Archive { archive, inner } = &location {
                        if !segments.is_empty() {
                            ui.label(egui::RichText::new("›").weak());
                        }
                        let archive_name = archive
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| archive.display().to_string());
                        if ui
                            .link(
                                egui::RichText::new(format!("📦 {archive_name}"))
                                    .monospace(),
                            )
                            .clicked()
                        {
                            panel_actions.push(Action::JumpToLocation(
                                VfsLocation::Archive {
                                    archive: archive.clone(),
                                    inner: String::new(),
                                },
                            ));
                        }
                        let mut cumulative = String::new();
                        for segment in
                            inner.split('/').filter(|s| !s.is_empty())
                        {
                            ui.label(egui::RichText::new("›").weak());
                            if !cumulative.is_empty() {
                                cumulative.push('/');
                            }
                            cumulative.push_str(segment);
                            if ui
                                .link(
                                    egui::RichText::new(segment).monospace(),
                                )
                                .clicked()
                            {
                                panel_actions.push(Action::JumpToLocation(
                                    VfsLocation::Archive {
                                        archive: archive.clone(),
                                        inner: cumulative.clone(),
                                    },
                                ));
                            }
                        }
                    }
                },
            );

            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let theme_icon = match theme_mode {
                        ThemeMode::Dark => "☀",
                        ThemeMode::Light => "☾",
                    };
                    if ui
                        .button(theme_icon)
                        .on_hover_text("切换暗/亮主题")
                        .clicked()
                    {
                        panel_actions.push(Action::ToggleTheme);
                    }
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

fn truncate_tab_title(title: &str, max_chars: usize) -> String {
    let mut chars = title.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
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

fn status_bar(
    app: &App,
    ui: &mut egui::Ui,
    actions: &mut Vec<Action>,
    palette: &ThemePalette,
) {
    egui::Panel::bottom("status_bar").show(ui, |ui| {
        ui.horizontal(|ui| {
            if app.status.is_empty() {
                ui.weak(
                    "j/k 移动 · l 打开 · h 上级 · / 过滤 · s 搜索 · F6 排序 · Ctrl/Cmd+Shift+P 命令 · ? 帮助",
                );
            } else {
                let color = if app.status_error {
                    palette.status_error_color
                } else {
                    palette.status_color
                };
                ui.colored_label(color, &app.status);
            }
            if app.active_tab().location.is_archive() {
                ui.label(
                    egui::RichText::new("[压缩包只读]")
                        .color(palette.badge_color),
                );
            }
            if let Some(yank) = &app.yank {
                ui.label(
                    egui::RichText::new(format!(
                        "[{} {} 项]",
                        if yank.cut { "剪切" } else { "复制" },
                        yank.paths.len()
                    ))
                    .color(palette.badge_color),
                );
            }
            let tab = app.active_tab();
            if tab.visual_anchor.is_some() {
                ui.label(
                    egui::RichText::new(format!(
                        "[范围选 {} 项]",
                        tab.marked.len()
                    ))
                    .color(palette.badge_color),
                );
            } else if !tab.marked.is_empty() {
                ui.label(
                    egui::RichText::new(format!(
                        "[已选 {} 项]",
                        tab.marked.len()
                    ))
                    .color(palette.badge_color),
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
            if let Some(calc) = &app.active_size_calc {
                ui.spinner();
                ui.label(format!(
                    "计算大小中… {}（{} 项）",
                    fs_util::human_size(calc.bytes),
                    calc.files + calc.dirs
                ));
                if ui.small_button("取消").clicked() {
                    actions.push(Action::CancelSizeCalc);
                }
            }
        });
    });
}

fn parent_panel(
    app: &App,
    ui: &mut egui::Ui,
    actions: &mut Vec<Action>,
    palette: &ThemePalette,
    font_size: f32,
    row_height: f32,
) {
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
            if tab.parent_location.is_none() {
                ui.weak("无上级目录");
                return;
            }
            if tab.parent_entries.is_empty() {
                ui.weak("空目录");
                return;
            }
            egui::ScrollArea::vertical()
                .id_salt(("parent_panel_scroll", tab.id))
                .auto_shrink([false, false])
                .show_rows(
                    ui,
                    row_height,
                    tab.parent_entries.len(),
                    |ui, range| {
                        for row in range {
                            let entry = &tab.parent_entries[row];
                            let is_current = match &tab.location {
                                VfsLocation::Local(current) => {
                                    entry.path == *current
                                }
                                VfsLocation::Archive { archive, inner } => {
                                    if inner.is_empty() {
                                        entry.path == *archive
                                    } else {
                                        entry.path == Path::new(inner)
                                    }
                                }
                            };
                            let width = ui.available_width();
                            let (rect, resp) = ui.allocate_exact_size(
                                egui::vec2(width, row_height),
                                Sense::click(),
                            );
                            if is_current {
                                ui.painter().rect_filled(
                                    rect,
                                    egui::CornerRadius::same(3),
                                    palette.parent_current_bg,
                                );
                            }
                            paint_compact_entry(
                                ui,
                                rect,
                                &entry.name,
                                entry.kind,
                                is_current,
                                palette,
                                font_size,
                            );
                            if entry.is_dir() && resp.clicked() {
                                match &tab.parent_location {
                                    Some(VfsLocation::Archive {
                                        archive,
                                        ..
                                    }) => {
                                        let inner = entry
                                            .path
                                            .to_string_lossy()
                                            .replace('\\', "/");
                                        actions.push(Action::JumpToLocation(
                                            VfsLocation::Archive {
                                                archive: archive.clone(),
                                                inner,
                                            },
                                        ));
                                    }
                                    _ => actions.push(Action::JumpTo(
                                        entry.path.clone(),
                                    )),
                                }
                            }
                        }
                    },
                );
        });
}

fn preview_panel(
    app: &App,
    ui: &mut egui::Ui,
    actions: &mut Vec<Action>,
    content_width: f32,
    palette: &ThemePalette,
    font_size: f32,
    row_height: f32,
) {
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
                    Some(Preview::Markdown { encoding, .. })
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
                    Some(Preview::Document(_)) => {
                        ui.weak("[DOCX]");
                    }
                    Some(Preview::Spreadsheet(book)) => {
                        ui.weak(format!(
                            "[表格 · {} 个工作表]",
                            book.sheets.len()
                        ));
                    }
                    Some(Preview::Slides(deck)) => {
                        ui.weak(format!(
                            "[PPTX · {} 页]",
                            deck.total_slides
                        ));
                    }
                    Some(Preview::Media { meta, .. }) => {
                        ui.weak(format!("[{}]", meta.kind_label));
                    }
                    Some(Preview::Pdf {
                        page_index,
                        total_pages,
                        ..
                    }) => {
                        ui.weak(format!(
                            "[PDF · {}/{} 页]",
                            page_index + 1,
                            total_pages
                        ));
                    }
                    _ => {}
                }
                if matches!(
                    app.preview,
                    Some(Preview::Text { .. } | Preview::Markdown { .. })
                ) {
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            if ui.small_button("复制").clicked() {
                                actions.push(Action::CopyPreviewText);
                            }
                            if matches!(
                                app.preview,
                                Some(Preview::Markdown { .. })
                            ) {
                                let label = if app.markdown_source_mode {
                                    "渲染 (m)"
                                } else {
                                    "源码 (m)"
                                };
                                if ui.small_button(label).clicked() {
                                    actions.push(Action::ToggleMarkdownSource);
                                }
                            }
                        },
                    );
                }
                if let Some(Preview::Pdf {
                    page_index,
                    total_pages,
                    ..
                }) = &app.preview
                {
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            ui.add_enabled_ui(
                                page_index + 1 < *total_pages,
                                |ui| {
                                    if ui.small_button("下一页 (])").clicked()
                                    {
                                        actions.push(Action::NextPreviewPage);
                                    }
                                },
                            );
                            ui.add_enabled_ui(*page_index > 0, |ui| {
                                if ui.small_button("上一页 ([)").clicked() {
                                    actions.push(Action::PrevPreviewPage);
                                }
                            });
                        },
                    );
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
                                    paint_dir_preview_row(
                                        ui,
                                        item,
                                        palette,
                                        font_size,
                                        row_height,
                                    );
                                }
                                if *truncated {
                                    ui.weak(format!(
                                        "… 仅展示前 {MAX_DIR_PREVIEW_ITEMS} 项"
                                    ));
                                }
                            });
                    }
                }
                Some(Preview::Archive {
                    format,
                    total,
                    entries,
                    truncated,
                }) => {
                    ui.label(format!(
                        "{format} 压缩包 · {total} 项（l 浏览 / e 解压）"
                    ));
                    if entries.is_empty() {
                        ui.weak("空压缩包");
                    } else {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for item in entries {
                                    paint_dir_preview_row(
                                        ui,
                                        item,
                                        palette,
                                        font_size,
                                        row_height,
                                    );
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
                            let theme = palette.code_theme(font_size);
                            egui_extras::syntax_highlighting::code_view_ui(
                                ui, &theme, content, language,
                            );
                        });
                }
                Some(Preview::Markdown { doc, raw, .. }) => {
                    if app.markdown_source_mode {
                        egui::ScrollArea::both()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let theme = palette.code_theme(font_size);
                                egui_extras::syntax_highlighting::code_view_ui(
                                    ui, &theme, raw, "md",
                                );
                            });
                    } else {
                        render_markdown_doc(ui, doc, palette, font_size);
                    }
                }
                Some(Preview::Document(doc)) => {
                    render_document_ui(ui, doc, palette, font_size);
                }
                Some(Preview::Spreadsheet(book)) => {
                    render_spreadsheet_ui(
                        ui,
                        book,
                        app.preview_sheet,
                        actions,
                        palette,
                        font_size,
                    );
                }
                Some(Preview::Slides(deck)) => {
                    render_slides_ui(ui, deck, palette, font_size);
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
                Some(Preview::Media { meta, thumbnail }) => {
                    let mut parts = Vec::new();
                    if let (Some(width), Some(height)) =
                        (meta.width, meta.height)
                    {
                        parts.push(format!("{width} × {height}"));
                    }
                    if let Some(duration) = meta.duration_secs {
                        parts.push(media::format_duration(duration));
                    }
                    if let Some(codec) = &meta.codec {
                        parts.push(codec.clone());
                    }
                    parts.push(fs_util::human_size(meta.file_size));
                    ui.label(parts.join(" · "));
                    if let Some(texture) = thumbnail {
                        let avail = ui.available_size();
                        let tex_size = texture.resolution_vec2();
                        let scale = (avail.x / tex_size.x)
                            .min(avail.y / tex_size.y)
                            .clamp(0.05, 1.0);
                        let shown = tex_size * scale;
                        ui.add(egui::Image::new(
                            egui::load::SizedTexture::new(
                                texture.id(),
                                shown,
                            ),
                        ));
                    } else {
                        egui::Frame::new()
                            .fill(palette.card_bg)
                            .stroke(egui::Stroke::new(
                                1.0,
                                palette.table_border,
                            ))
                            .corner_radius(egui::CornerRadius::same(6))
                            .inner_margin(egui::Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.strong(meta.kind_label);
                                if let (Some(width), Some(height)) =
                                    (meta.width, meta.height)
                                {
                                    ui.label(format!(
                                        "分辨率: {width} × {height}"
                                    ));
                                }
                                if let Some(duration) = meta.duration_secs {
                                    ui.label(format!(
                                        "时长: {}",
                                        media::format_duration(duration)
                                    ));
                                }
                                if let Some(codec) = &meta.codec {
                                    ui.label(format!("编码: {codec}"));
                                }
                                ui.label(format!(
                                    "大小: {}",
                                    fs_util::human_size(meta.file_size)
                                ));
                                ui.add_space(4.0);
                                ui.weak("按 l 使用系统默认应用打开");
                            });
                    }
                }
                Some(Preview::Pdf { texture, .. }) => {
                    let avail = ui.available_size();
                    let inner_w = (avail.x - 2.0).max(1.0);
                    let inner_h = (avail.y - 2.0).max(1.0);
                    let tex_size = texture.resolution_vec2();
                    let scale = (inner_w / tex_size.x)
                        .min(inner_h / tex_size.y)
                        .clamp(0.05, 1.0);
                    let shown = tex_size * scale;
                    egui::Frame::new()
                        .fill(palette.card_bg)
                        .stroke(egui::Stroke::new(
                            1.0,
                            palette.table_border,
                        ))
                        .show(ui, |ui| {
                            ui.add(egui::Image::new(
                                egui::load::SizedTexture::new(
                                    texture.id(),
                                    shown,
                                ),
                            ));
                        });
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
                    ui.colored_label(palette.status_error_color, message);
                }
            }
        });
}

fn map_code_language(language: &str) -> &'static str {
    let tag = language
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match tag.as_str() {
        "rust" => "rs",
        "python" => "py",
        "javascript" => "js",
        "typescript" => "ts",
        "shell" | "bash" | "zsh" => "sh",
        "c++" => "cpp",
        "yml" => "yaml",
        "markdown" => "md",
        "rs" => "rs",
        "py" => "py",
        "js" => "js",
        "ts" => "ts",
        "tsx" => "tsx",
        "json" => "json",
        "toml" => "toml",
        "md" => "md",
        "c" => "c",
        "cpp" => "cpp",
        "go" => "go",
        "java" => "java",
        "sh" => "sh",
        "css" => "css",
        "html" => "html",
        "xml" => "xml",
        "yaml" => "yaml",
        "sql" => "sql",
        "ps1" => "ps1",
        "lua" => "lua",
        _ => "txt",
    }
}

fn markdown_heading_size(level: u8, font_size: f32) -> f32 {
    let scale = match level {
        1 => 1.7,
        2 => 1.5,
        3 => 1.35,
        4 => 1.2,
        5 => 1.1,
        _ => 1.0,
    };
    font_size * scale
}

fn render_inline_spans(
    ui: &mut egui::Ui,
    spans: &[InlineSpan],
    palette: &ThemePalette,
    font_size: f32,
    base_color: Color32,
    bold_base: bool,
    italic_base: bool,
) -> egui::Response {
    let mut job = LayoutJob::default();
    job.wrap.max_width = ui.available_width().max(80.0);
    let strong_color = if bold_base {
        base_color
    } else {
        ui.visuals().strong_text_color()
    };
    let mut link_urls = Vec::new();
    for span in spans {
        match span {
            InlineSpan::Text(text) => {
                job.append(
                    text,
                    0.0,
                    TextFormat {
                        font_id: FontId::proportional(font_size),
                        color: base_color,
                        italics: italic_base,
                        ..TextFormat::default()
                    },
                );
            }
            InlineSpan::Strong(text) => {
                job.append(
                    text,
                    0.0,
                    TextFormat {
                        font_id: FontId::proportional(font_size),
                        color: strong_color,
                        italics: italic_base,
                        ..TextFormat::default()
                    },
                );
            }
            InlineSpan::Emphasis(text) => {
                job.append(
                    text,
                    0.0,
                    TextFormat {
                        font_id: FontId::proportional(font_size),
                        color: base_color,
                        italics: true,
                        ..TextFormat::default()
                    },
                );
            }
            InlineSpan::Strikethrough(text) => {
                job.append(
                    text,
                    0.0,
                    TextFormat {
                        font_id: FontId::proportional(font_size),
                        color: base_color,
                        italics: italic_base,
                        strikethrough: egui::Stroke::new(1.0, base_color),
                        ..TextFormat::default()
                    },
                );
            }
            InlineSpan::Code(text) => {
                job.append(
                    text,
                    0.0,
                    TextFormat {
                        font_id: FontId::monospace(font_size * 0.95),
                        color: base_color,
                        background: palette.md_code_bg,
                        ..TextFormat::default()
                    },
                );
            }
            InlineSpan::Link { text, url } => {
                job.append(
                    text,
                    0.0,
                    TextFormat {
                        font_id: FontId::proportional(font_size),
                        color: palette.md_link_color,
                        underline: egui::Stroke::new(
                            1.0,
                            palette.md_link_color,
                        ),
                        ..TextFormat::default()
                    },
                );
                link_urls.push(url.as_str());
            }
        }
    }
    if job.text.is_empty() {
        return ui.label("");
    }
    let response =
        ui.add(egui::Label::new(job).wrap().selectable(true));
    if link_urls.is_empty() {
        response
    } else {
        response.on_hover_text(link_urls.join("\n"))
    }
}

fn render_markdown_table(
    ui: &mut egui::Ui,
    headers: &[String],
    rows: &[Vec<String>],
    table_index: usize,
    palette: &ThemePalette,
    font_size: f32,
) {
    let columns = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if columns == 0 {
        return;
    }
    egui::ScrollArea::horizontal()
        .id_salt(("md_table_scroll", table_index))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new(("md_table_grid", table_index))
                .striped(true)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    for column in 0..columns {
                        let text = headers
                            .get(column)
                            .map(String::as_str)
                            .unwrap_or_default();
                        egui::Frame::new()
                            .fill(palette.table_header_bg)
                            .inner_margin(egui::Margin::symmetric(6, 3))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(text)
                                            .size(font_size)
                                            .strong(),
                                    )
                                    .selectable(true),
                                );
                            });
                    }
                    ui.end_row();
                    for row in rows {
                        for column in 0..columns {
                            let text = row
                                .get(column)
                                .map(String::as_str)
                                .unwrap_or_default();
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(text)
                                        .size(font_size),
                                )
                                .selectable(true),
                            );
                        }
                        ui.end_row();
                    }
                });
        });
    ui.add_space(4.0);
}

fn render_markdown_doc(
    ui: &mut egui::Ui,
    doc: &MarkdownDoc,
    palette: &ThemePalette,
    font_size: f32,
) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (index, block) in doc.blocks.iter().enumerate() {
                match block {
                    MarkdownBlock::Heading { level, spans } => {
                        let size = markdown_heading_size(*level, font_size);
                        let _ = render_inline_spans(
                            ui,
                            spans,
                            palette,
                            size,
                            palette.md_heading_color,
                            true,
                            false,
                        );
                        if *level <= 2 {
                            ui.separator();
                        } else {
                            ui.add_space(2.0);
                        }
                    }
                    MarkdownBlock::Paragraph(spans) => {
                        let color = ui.visuals().text_color();
                        let _ = render_inline_spans(
                            ui, spans, palette, font_size, color, false,
                            false,
                        );
                        ui.add_space(4.0);
                    }
                    MarkdownBlock::Quote(spans) => {
                        let weak = ui.visuals().weak_text_color();
                        let frame = egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(12, 4))
                            .show(ui, |ui| {
                                let _ = render_inline_spans(
                                    ui, spans, palette, font_size, weak,
                                    false, true,
                                );
                            });
                        let rect = frame.response.rect;
                        let bar = egui::Rect::from_min_max(
                            rect.left_top(),
                            egui::pos2(rect.left() + 3.0, rect.bottom()),
                        );
                        ui.painter().rect_filled(
                            bar,
                            1.0,
                            palette.md_quote_bar,
                        );
                        ui.add_space(4.0);
                    }
                    MarkdownBlock::CodeBlock { language, code } => {
                        let lang = map_code_language(language);
                        let theme = palette.code_theme(font_size);
                        egui::Frame::new()
                            .fill(palette.md_code_bg)
                            .stroke(egui::Stroke::new(
                                1.0,
                                palette.table_border,
                            ))
                            .corner_radius(egui::CornerRadius::same(4))
                            .inner_margin(egui::Margin::same(6))
                            .show(ui, |ui| {
                                egui::ScrollArea::horizontal()
                                    .id_salt(("md_code", index))
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        egui_extras::syntax_highlighting::code_view_ui(
                                            ui, &theme, code, lang,
                                        );
                                    });
                            });
                        ui.add_space(4.0);
                    }
                    MarkdownBlock::ListItem {
                        ordered,
                        index: item_index,
                        depth,
                        checked,
                        spans,
                    } => {
                        let indent = *depth as f32 * 16.0;
                        ui.horizontal(|ui| {
                            ui.add_space(indent);
                            let prefix = match checked {
                                Some(true) => "☑ ".to_owned(),
                                Some(false) => "☐ ".to_owned(),
                                None if *ordered => {
                                    format!("{item_index}. ")
                                }
                                None => "• ".to_owned(),
                            };
                            ui.label(prefix);
                            ui.vertical(|ui| {
                                let color = ui.visuals().text_color();
                                let _ = render_inline_spans(
                                    ui, spans, palette, font_size, color,
                                    false, false,
                                );
                            });
                        });
                    }
                    MarkdownBlock::Table { headers, rows } => {
                        render_markdown_table(
                            ui, headers, rows, index, palette, font_size,
                        );
                    }
                    MarkdownBlock::Rule => {
                        ui.separator();
                    }
                }
            }
            if doc.truncated {
                ui.weak(format!(
                    "… 文档过长，仅渲染前 {MAX_MD_BLOCKS} 块（可切换源码查看）"
                ));
            }
        });
}

fn render_office_table(
    ui: &mut egui::Ui,
    rows: &[Vec<String>],
    table_index: usize,
    palette: &ThemePalette,
    font_size: f32,
) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return;
    }
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, palette.table_border))
        .inner_margin(egui::Margin::same(4))
        .show(ui, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt(("docx_table_scroll", table_index))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new(("docx_table_grid", table_index))
                        .striped(true)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            for (row_index, row) in rows.iter().enumerate() {
                                for column in 0..columns {
                                    let text = row
                                        .get(column)
                                        .map(String::as_str)
                                        .unwrap_or_default();
                                    if row_index == 0 {
                                        egui::Frame::new()
                                            .fill(palette.table_header_bg)
                                            .inner_margin(
                                                egui::Margin::symmetric(6, 3),
                                            )
                                            .show(ui, |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(
                                                            text,
                                                        )
                                                        .size(font_size)
                                                        .strong(),
                                                    )
                                                    .selectable(true),
                                                );
                                            });
                                    } else {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(text)
                                                    .size(font_size),
                                            )
                                            .selectable(true),
                                        );
                                    }
                                }
                                ui.end_row();
                            }
                        });
                });
        });
    ui.add_space(4.0);
}

fn render_document_ui(
    ui: &mut egui::Ui,
    doc: &OfficeDocument,
    palette: &ThemePalette,
    font_size: f32,
) {
    if doc.blocks.is_empty() {
        ui.weak("文档无文本内容");
        return;
    }
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (index, block) in doc.blocks.iter().enumerate() {
                match block {
                    DocBlock::Heading { level, text } => {
                        let size = markdown_heading_size(*level, font_size);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(text)
                                    .size(size)
                                    .color(palette.md_heading_color)
                                    .strong(),
                            )
                            .selectable(true),
                        );
                        if *level <= 2 {
                            ui.separator();
                        } else {
                            ui.add_space(2.0);
                        }
                    }
                    DocBlock::Paragraph(text) => {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(text).size(font_size),
                            )
                            .wrap()
                            .selectable(true),
                        );
                        ui.add_space(4.0);
                    }
                    DocBlock::Table(rows) => {
                        render_office_table(
                            ui, rows, index, palette, font_size,
                        );
                    }
                }
            }
            if doc.truncated {
                ui.weak("… 文档内容过长，已截断");
            }
        });
}

fn column_label(index: usize) -> String {
    let mut column = index + 1;
    let mut letters = String::new();
    while column > 0 {
        let rem = (column - 1) % 26;
        letters.insert(0, (b'A' + rem as u8) as char);
        column = (column - 1) / 26;
    }
    letters
}

fn render_spreadsheet_ui(
    ui: &mut egui::Ui,
    book: &OfficeSpreadsheet,
    selected_sheet: usize,
    actions: &mut Vec<Action>,
    palette: &ThemePalette,
    font_size: f32,
) {
    let active_index = selected_sheet
        .min(book.sheets.len().saturating_sub(1));
    if book.sheets.len() > 1 {
        egui::ScrollArea::horizontal()
            .id_salt("sheet_tabs")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (index, sheet) in book.sheets.iter().enumerate() {
                        if ui
                            .selectable_label(index == active_index, &sheet.name)
                            .clicked()
                        {
                            actions.push(Action::SelectPreviewSheet(index));
                        }
                    }
                });
            });
        ui.add_space(2.0);
    }
    let Some(sheet) = book
        .sheets
        .get(active_index)
        .or_else(|| book.sheets.first())
    else {
        ui.weak("没有工作表");
        return;
    };
    let mut summary = format!(
        "{} · {} 行 × {} 列",
        sheet.name, sheet.total_rows, sheet.total_cols
    );
    if sheet.truncated {
        summary.push_str(&format!(
            "（仅展示前 {MAX_SHEET_ROWS} 行 × {MAX_SHEET_COLS} 列）"
        ));
    }
    if book.truncated_sheets {
        summary.push_str(&format!(" · 仅展示前 {MAX_SHEETS} 个工作表"));
    }
    ui.add(egui::Label::new(summary).selectable(true));
    if sheet.rows.is_empty() {
        ui.weak("空工作表");
    } else {
        let columns = sheet
            .rows
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(sheet.total_cols.min(MAX_SHEET_COLS));
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new(("sheet_grid", active_index, &sheet.name))
                    .striped(true)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .fill(palette.table_header_bg)
                            .inner_margin(egui::Margin::symmetric(6, 3))
                            .show(ui, |ui| {
                                ui.weak("#");
                            });
                        for column in 0..columns {
                            egui::Frame::new()
                                .fill(palette.table_header_bg)
                                .inner_margin(egui::Margin::symmetric(6, 3))
                                .show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new(column_label(column))
                                            .size(font_size)
                                            .strong(),
                                    );
                                });
                        }
                        ui.end_row();
                        for (row_index, row) in
                            sheet.rows.iter().enumerate()
                        {
                            egui::Frame::new()
                                .inner_margin(egui::Margin::symmetric(6, 3))
                                .show(ui, |ui| {
                                    ui.weak((row_index + 1).to_string());
                                });
                            for column in 0..columns {
                                let text = row
                                    .get(column)
                                    .map(String::as_str)
                                    .unwrap_or_default();
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(text)
                                            .size(font_size),
                                    )
                                    .selectable(true),
                                );
                            }
                            ui.end_row();
                        }
                    });
            });
    }
}

fn render_slides_ui(
    ui: &mut egui::Ui,
    deck: &OfficeSlides,
    palette: &ThemePalette,
    font_size: f32,
) {
    if deck.slides.is_empty() {
        ui.weak("幻灯片无文本内容");
    }
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for slide in &deck.slides {
                egui::Frame::new()
                    .fill(palette.card_bg)
                    .stroke(egui::Stroke::new(1.0, palette.table_border))
                    .corner_radius(egui::CornerRadius::same(4))
                    .inner_margin(egui::Margin::same(8))
                    .outer_margin(egui::Margin::symmetric(0, 3))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.strong(format!("第 {} 页", slide.number));
                        if slide.lines.is_empty() {
                            ui.weak("（本页无文本）");
                        }
                        for line in &slide.lines {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(line)
                                        .size(font_size),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        }
                    });
            }
            if deck.truncated {
                ui.weak("… 幻灯片内容过长，已截断");
            }
        });
}

fn paint_dir_preview_row(
    ui: &mut egui::Ui,
    item: &DirPreviewItem,
    palette: &ThemePalette,
    font_size: f32,
    row_height: f32,
) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(width, row_height),
        Sense::hover(),
    );
    paint_compact_entry(
        ui, rect, &item.name, item.kind, false, palette, font_size,
    );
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

fn file_list(
    app: &App,
    ui: &mut egui::Ui,
    actions: &mut Vec<Action>,
    palette: &ThemePalette,
    font_size: f32,
    row_height: f32,
) {
    let tab = app.active_tab();
    let in_archive = tab.location.is_archive();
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
        let mut drag_requested = false;
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("file_list_scroll", tab.id))
            .auto_shrink([false, false]);
        if let Some(offset) = tab.scroll_offset {
            area = area.vertical_scroll_offset(offset);
        }
        let out = area.show_rows(ui, row_height, tab.visible.len(), |ui, range| {
            for row in range {
                let entry = &tab.entries[tab.visible[row]];
                let selected = row == tab.selected;
                let marked = tab.marked.contains(&entry.path);
                let entry_path = entry.path.clone();
                let entry_is_dir = entry.is_dir();
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), row_height),
                    Sense::click_and_drag(),
                );
                if selected {
                    ui.painter().rect_filled(
                        rect,
                        egui::CornerRadius::same(3),
                        palette.selected_bg,
                    );
                }
                paint_row(
                    ui, rect, entry, selected, marked, palette, font_size,
                );
                if resp.clicked() {
                    clicked = Some(row);
                }
                if resp.double_clicked() {
                    opened = Some(row);
                }
                let modal_open = app.dialog.is_some()
                    || app.pending_delete.is_some()
                    || app.picker.is_some();
                if !modal_open
                    && !app.drag_initiated
                    && !drag_requested
                    && resp.dragged_by(egui::PointerButton::Primary)
                    && ui.input(|i| {
                        i.pointer
                            .press_origin()
                            .zip(i.pointer.interact_pos())
                            .is_some_and(|(origin, pos)| {
                                origin.distance(pos)
                                    >= drag_out::DRAG_START_THRESHOLD
                            })
                    })
                {
                    drag_requested = true;
                    actions.push(Action::SetDragInitiated(true));
                    actions.push(Action::StartDragOut { row });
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
                    if in_archive {
                        if ui.button("打开").clicked() {
                            ui.close();
                            actions.push(Action::EnterSelected);
                        }
                        if ui.button("提取到外部目录 (e)").clicked() {
                            ui.close();
                            actions.push(Action::ExtractArchive);
                        }
                        return;
                    }
                    if ui.button("打开").clicked() {
                        ui.close();
                        actions.push(Action::EnterSelected);
                    }
                    if archive::is_archive_path(&entry_path) && !entry_is_dir {
                        if ui.button("进入压缩包浏览 (l)").clicked() {
                            ui.close();
                            actions.push(Action::EnterSelected);
                        }
                        if ui.button("解压到当前目录 (e)").clicked() {
                            ui.close();
                            actions.push(Action::ExtractArchive);
                        }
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
                    if ui.button("计算大小 (i)").clicked() {
                        ui.close();
                        actions.push(Action::CalcSize);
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

        let spacing_y = ui.spacing().item_spacing.y;
        let scroll_margin = ui.spacing().scroll.content_margin;
        let row_stride = row_height + spacing_y;
        let view_h = out.inner_rect.height();
        let half_page = ((view_h / row_stride).floor() as isize) / 2;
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
                row_height,
                spacing_y,
                scroll_margin.top as f32,
                scroll_margin.bottom as f32,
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

fn marker_for(kind: Kind, palette: &ThemePalette) -> (&'static str, Color32) {
    match kind {
        Kind::Dir => ("▸", palette.dir_color),
        Kind::Link => ("↗", palette.link_color),
        Kind::File => ("·", palette.meta_color),
    }
}

fn kind_name_color(kind: Kind, palette: &ThemePalette) -> Color32 {
    match kind {
        Kind::Dir => palette.dir_color,
        Kind::Link => palette.link_color,
        Kind::File => palette.file_color,
    }
}

fn paint_compact_entry(
    ui: &egui::Ui,
    rect: egui::Rect,
    name: &str,
    kind: Kind,
    highlighted: bool,
    palette: &ThemePalette,
    font_size: f32,
) {
    let font = FontId::monospace(font_size);
    let y = rect.center().y;
    let (marker, marker_color) = marker_for(kind, palette);
    let name_color = if highlighted {
        palette.selected_text
    } else {
        kind_name_color(kind, palette)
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
    palette: &ThemePalette,
    font_size: f32,
) {
    let font = FontId::monospace(font_size);
    let meta_font = FontId::monospace((font_size - 2.0).max(9.0));
    let y = rect.center().y;

    if marked {
        let painter = ui.painter();
        if !selected {
            painter.rect_filled(
                rect,
                egui::CornerRadius::same(3),
                palette.mark_bg_color,
            );
        }
        let bar = egui::Rect::from_min_size(
            rect.left_top(),
            egui::vec2(3.0, rect.height()),
        );
        painter.rect_filled(
            bar,
            egui::CornerRadius::ZERO,
            palette.mark_bar_color,
        );
    }

    let (marker, marker_color) = marker_for(entry.kind, palette);
    let name_color = if selected {
        palette.selected_text
    } else if entry.hidden {
        palette.hidden_color
    } else {
        kind_name_color(entry.kind, palette)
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
        palette.meta_selected_color
    } else {
        palette.meta_color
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

fn dialog_window(
    app: &App,
    ctx: &egui::Context,
    actions: &mut Vec<Action>,
    palette: &ThemePalette,
) {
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
                ui.colored_label(palette.status_error_color, message);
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

fn picker_window(
    app: &App,
    ctx: &egui::Context,
    actions: &mut Vec<Action>,
) {
    let Some(picker) = app.picker.clone() else {
        return;
    };
    let title = match &picker {
        Picker::Drives { .. } => "此电脑 · 选择驱动器",
        Picker::Bookmarks { .. } => "书签",
        Picker::History { .. } => "目录历史",
    };
    let is_bookmarks = matches!(picker, Picker::Bookmarks { .. });
    let is_drives = matches!(picker, Picker::Drives { .. });
    let commit_drive = is_drives && !app.ime_composing
        && ctx.input(|i| i.key_pressed(Key::Enter)
            && !i.events.iter().any(|event| matches!(event, egui::Event::Ime(_))));
    let selected = picker.selected();
    let focus = app.picker_focus;
    let scroll_to_selected = app.picker_scroll_to_selected;
    let mut query = picker.query().to_owned();
    egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            if is_drives && focus {
                ui.memory_mut(|memory| memory.request_focus(picker_id()));
            }
            let hint = if is_drives {
                "输入盘符，例如 D"
            } else if is_bookmarks {
                "搜索书签…"
            } else {
                "搜索最近目录…"
            };
            let resp = ui.add(
                egui::TextEdit::singleline(&mut query)
                    .id(picker_id())
                    .hint_text(hint)
                    .desired_width(420.0),
            );
            if focus {
                resp.request_focus();
                actions.push(Action::SetPickerFocus(false));
            }
            if resp.changed() {
                actions.push(Action::UpdatePickerQuery(query.clone()));
            }
            ui.separator();
            let items: Vec<(String, PathBuf)> = if is_drives {
                app.filtered_drives(&query)
                    .map(|path| (path.display().to_string(), path.clone()))
                    .collect()
            } else if is_bookmarks {
                app.bookmarks
                    .filter(&query)
                    .iter()
                    .map(|bookmark| {
                        (bookmark.name.clone(), bookmark.path.clone())
                    })
                    .collect()
            } else {
                app.history
                    .search(&query, history::current_unix_secs())
                    .iter()
                    .map(|entry| {
                        (
                            entry.path.display().to_string(),
                            entry.path.clone(),
                        )
                    })
                    .collect()
            };
            if items.is_empty() {
                ui.weak(if is_drives {
                    "没有匹配的驱动器"
                } else if is_bookmarks {
                    "没有匹配的书签"
                } else {
                    "没有匹配的目录历史"
                });
            } else {
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .show(ui, |ui| {
                        for (index, (label, path)) in
                            items.iter().enumerate()
                        {
                            ui.horizontal(|ui| {
                                let text = if is_bookmarks {
                                    format!("{label}  {}", path.display())
                                } else {
                                    label.clone()
                                };
                                let row_resp = ui.selectable_label(
                                    index == selected,
                                    text,
                                );
                                if index == selected && scroll_to_selected {
                                    row_resp.scroll_to_me(None);
                                }
                                if row_resp.clicked() {
                                    actions.push(
                                        Action::SetPickerSelected(index),
                                    );
                                    actions.push(Action::CommitPicker);
                                }
                                if is_bookmarks
                                    && ui
                                        .small_button("✕")
                                        .on_hover_text("删除书签")
                                        .clicked()
                                {
                                    actions.push(Action::RemoveBookmark(
                                        path.clone(),
                                    ));
                                }
                            });
                        }
                    });
            }
            if commit_drive && !items.is_empty() {
                actions.push(Action::CommitPicker);
            }
            if scroll_to_selected {
                actions.push(Action::ClearPickerScroll);
            }
            ui.add_space(4.0);
            ui.weak("↑/↓ 选择 · Enter 跳转 · Esc 取消");
        });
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
            compute_edge_scroll_offset(50.0, 100.0, 20.0, 0.0, 0.0, 0.0, 0),
            Some(0.0)
        );
        assert_eq!(
            compute_edge_scroll_offset(0.0, 100.0, 20.0, 0.0, 0.0, 0.0, 7),
            Some(60.0)
        );
        assert_eq!(
            compute_edge_scroll_offset(40.0, 100.0, 20.0, 0.0, 0.0, 0.0, 3),
            None
        );
        assert_eq!(
            compute_edge_scroll_offset(40.0, 100.0, 20.0, 0.0, 0.0, 0.0, 2),
            None
        );
        assert_eq!(
            compute_edge_scroll_offset(40.0, 100.0, 20.0, 0.0, 0.0, 0.0, 7),
            Some(60.0)
        );
    }

    #[test]
    fn edge_scroll_accounts_for_row_spacing_and_margins() {
        // row_height = 22, spacing = 4 -> stride = 26.
        // Row 9 spans 234..256 (fits in 260px viewport); row 10 spans 260..282.
        assert_eq!(
            compute_edge_scroll_offset(0.0, 260.0, 22.0, 4.0, 0.0, 0.0, 9),
            None
        );
        assert_eq!(
            compute_edge_scroll_offset(0.0, 260.0, 22.0, 4.0, 0.0, 0.0, 10),
            Some(22.0)
        );
        assert_eq!(
            compute_edge_scroll_offset(22.0, 260.0, 22.0, 4.0, 0.0, 0.0, 11),
            Some(48.0)
        );
        assert_eq!(
            compute_edge_scroll_offset(48.0, 260.0, 22.0, 4.0, 0.0, 0.0, 1),
            Some(26.0)
        );
        // With 4px top/bottom margin, row 0 still scrolls back to 0.0.
        assert_eq!(
            compute_edge_scroll_offset(20.0, 260.0, 22.0, 4.0, 4.0, 4.0, 0),
            Some(0.0)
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
