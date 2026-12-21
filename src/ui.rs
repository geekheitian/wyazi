use std::path::PathBuf;

use egui::{Align2, Color32, FontId, Key, Sense};

use crate::app::{App, Dialog};
use crate::fs_util::{self, Kind};
use crate::preview::Preview;

const ROW_HEIGHT: f32 = 22.0;
const META_WIDTH: f32 = 140.0;

fn search_id() -> egui::Id {
    #[allow(deprecated)]
    egui::Id::new("wyazi-search")
}

pub fn draw(app: &mut App, ui: &mut egui::Ui) {
    handle_input(app, ui.ctx());
    app.update_preview(ui.ctx());

    top_bar(app, ui);
    status_bar(app, ui);
    preview_panel(app, ui);
    file_list(app, ui);
    dialog_window(app, ui.ctx());
}

fn handle_input(app: &mut App, ctx: &egui::Context) {
    let events = ctx.input(|i| i.events.clone());

    if app.dialog.is_some() {
        for event in &events {
            if let egui::Event::Key {
                key,
                pressed: true,
                ..
            } = event
            {
                match key {
                    Key::Escape => {
                        app.dialog = None;
                        app.dialog_focus = false;
                    }
                    Key::Enter => {
                        app.dialog_focus = false;
                        app.commit_dialog();
                    }
                    _ => {}
                }
            }
        }
        return;
    }

    let search_focused = ctx.memory(|m| m.has_focus(search_id()));
    if search_focused {
        for event in &events {
            if let egui::Event::Key {
                key: Key::Escape,
                pressed: true,
                ..
            } = event
            {
                app.filter = None;
                app.recompute_visible();
                ctx.memory_mut(|m| m.surrender_focus(search_id()));
            }
        }
        return;
    }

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
        let ctrl = modifiers.command;
        match key {
            Key::J | Key::ArrowDown => app.move_sel(1),
            Key::K | Key::ArrowUp => app.move_sel(-1),
            Key::H | Key::ArrowLeft | Key::Backspace => app.go_parent(),
            Key::L | Key::ArrowRight | Key::Enter | Key::O => app.enter_selected(),
            Key::PageDown => app.move_sel(20),
            Key::PageUp => app.move_sel(-20),
            Key::Home => app.move_to(0),
            Key::End => app.move_to(usize::MAX),
            Key::G if modifiers.shift => {
                app.pending_g = false;
                app.move_to(usize::MAX);
            }
            Key::G if app.pending_g => {
                app.pending_g = false;
                app.move_to(0);
            }
            Key::G => app.pending_g = true,
            Key::D if ctrl => app.move_sel(5),
            Key::U if ctrl => app.move_sel(-5),
            Key::F if ctrl => app.move_sel(20),
            Key::B if ctrl => app.move_sel(-20),
            Key::R if ctrl => app.reload(),
            Key::Y if !ctrl => app.yank_selected(false),
            Key::X if !ctrl => app.yank_selected(true),
            Key::P if !ctrl => app.paste(),
            Key::D => app.delete_selected(),
            Key::R => app.start_rename(),
            Key::A if modifiers.shift => app.start_new(true),
            Key::A => app.start_new(false),
            Key::Period => app.toggle_hidden(),
            Key::Slash => {
                app.filter = Some(String::new());
                app.filter_focus = true;
            }
            Key::Escape => {
                app.filter = None;
                app.recompute_visible();
                app.status.clear();
            }
            _ => {
                if *key != Key::G {
                    app.pending_g = false;
                }
            }
        }
    }
}

fn top_bar(app: &mut App, ui: &mut egui::Ui) {
    let mut go_parent = false;
    let mut refresh = false;
    let mut jump: Option<PathBuf> = None;
    let mut toggle_hidden = false;
    let mut search_open = false;
    let mut search_close = false;
    let mut search_text: Option<String> = None;

    egui::Panel::top("top_bar").show(ui, |ui| {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            if ui.button("↑").on_hover_text("上级 (h)").clicked() {
                go_parent = true;
            }
            if ui.button("⟳").on_hover_text("刷新").clicked() {
                refresh = true;
            }

            let cwd = app.cwd.clone();
            let mut parts: Vec<PathBuf> = cwd.ancestors().map(|p| p.to_path_buf()).collect();
            parts.retain(|p| !p.as_os_str().is_empty());
            for path in parts.iter().rev() {
                let label = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                if ui.link(egui::RichText::new(label).monospace()).clicked() {
                    jump = Some(path.clone());
                }
                ui.label(egui::RichText::new("›").weak());
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut hidden = app.show_hidden;
                if ui.checkbox(&mut hidden, "隐藏文件").changed() {
                    toggle_hidden = true;
                }
                if ui.button("🔍").on_hover_text("过滤 (/)").clicked() {
                    search_open = true;
                }
                let current = app
                    .drives
                    .iter()
                    .find(|d| app.cwd.starts_with(d.as_path()))
                    .cloned();
                egui::ComboBox::from_id_salt("drive_combo")
                    .selected_text(
                        current
                            .map(|d| d.display().to_string())
                            .unwrap_or_else(|| "盘符".to_owned()),
                    )
                    .width(80.0)
                    .show_ui(ui, |ui| {
                        for drive in &app.drives {
                            if ui
                                .selectable_label(false, drive.display().to_string())
                                .clicked()
                            {
                                jump = Some(drive.clone());
                            }
                        }
                    });
                ui.weak(format!("{} 项", app.visible.len()));
            });
        });

        if app.filter.is_some() {
            ui.horizontal(|ui| {
                ui.label("过滤:");
                let mut text = app.filter.clone().unwrap_or_default();
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut text)
                        .id(search_id())
                        .hint_text("输入以过滤…")
                        .desired_width(320.0),
                );
                if app.filter_focus {
                    resp.request_focus();
                }
                if resp.changed() {
                    search_text = Some(text);
                }
                if ui.button("✕").clicked() {
                    search_close = true;
                }
            });
        }
        ui.add_space(2.0);
    });

    app.filter_focus = false;
    if go_parent {
        app.go_parent();
    }
    if refresh {
        app.reload();
    }
    if let Some(path) = jump {
        app.jump_to(path);
    }
    if toggle_hidden {
        app.toggle_hidden();
    }
    if search_open {
        app.filter = Some(String::new());
        app.filter_focus = true;
    }
    if let Some(text) = search_text {
        app.filter = Some(text);
        app.selected = 0;
        app.recompute_visible();
    }
    if search_close {
        app.filter = None;
        app.selected = 0;
        app.recompute_visible();
        ui.ctx().memory_mut(|m| m.surrender_focus(search_id()));
    }
}

fn status_bar(app: &mut App, ui: &mut egui::Ui) {
    egui::Panel::bottom("status_bar").show(ui, |ui| {
        ui.horizontal(|ui| {
            if app.status.is_empty() {
                ui.weak(
                    "j/k 移动 · l 打开 · h 上级 · y/x/p 复制/剪切/粘贴 · d 删除 · r 重命名 · a 新建 · . 隐藏 · / 过滤",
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
        });
    });
}

fn preview_panel(app: &mut App, ui: &mut egui::Ui) {
    egui::Panel::right("preview_panel")
        .resizable(true)
        .default_size(430.0)
        .min_size(200.0)
        .show(ui, |ui| {
            ui.add_space(4.0);
            let Some(entry) = app.selected_entry() else {
                ui.weak("没有选中项");
                return;
            };
            ui.horizontal(|ui| {
                ui.strong(&entry.name);
            });
            ui.separator();

            match &app.preview {
                None => {
                    ui.spinner();
                }
                Some(Preview::Dir { count }) => {
                    ui.label(format!("目录 · {count} 项"));
                }
                Some(Preview::Text { content, language }) => {
                    egui::ScrollArea::both()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let theme = egui_extras::syntax_highlighting::CodeTheme::dark(13.0);
                            egui_extras::syntax_highlighting::code_view_ui(
                                ui, &theme, content, language,
                            );
                        });
                }
                Some(Preview::Image { texture }) => {
                    let avail = ui.available_size();
                    let tex_size = texture.resolution_vec2();
                    let scale = (avail.x / tex_size.x)
                        .min(avail.y / tex_size.y)
                        .min(1.0)
                        .max(0.05);
                    let shown = tex_size * scale;
                    ui.add(egui::Image::new(egui::load::SizedTexture::new(
                        texture.id(),
                        shown,
                    )));
                }
                Some(Preview::Binary { size }) => {
                    ui.label(format!("二进制文件 · {}", fs_util::human_size(*size)));
                }
                Some(Preview::TooLarge { size }) => {
                    ui.label(format!(
                        "文件过大，跳过预览 · {}",
                        fs_util::human_size(*size)
                    ));
                }
                Some(Preview::Error(message)) => {
                    ui.colored_label(Color32::from_rgb(235, 110, 110), message);
                }
            }
        });
}

fn file_list(app: &mut App, ui: &mut egui::Ui) {
    egui::CentralPanel::default().show(ui, |ui| {
        if app.visible.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.weak(if app.entries.is_empty() {
                    "空目录"
                } else {
                    "无匹配项"
                });
            });
            return;
        }

        let mut clicked = None;
        let mut opened = None;
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if let Some(offset) = app.scroll_offset.take() {
            area = area.vertical_scroll_offset(offset);
        }
        let out = area.show_rows(ui, ROW_HEIGHT, app.visible.len(), |ui, range| {
                for row in range {
                    let entry = &app.entries[app.visible[row]];
                    let selected = row == app.selected;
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
                    } else if resp.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            egui::CornerRadius::same(3),
                            Color32::from_rgb(32, 32, 38),
                        );
                    }
                    paint_row(ui, rect, entry, selected);
                    if resp.clicked() {
                        clicked = Some(row);
                    }
                    if resp.double_clicked() {
                        opened = Some(row);
                    }
                }
            });

        if let Some(target) = app.scroll_to.take() {
            let view_h = out.inner_rect.height();
            let top = (out.state.clamped_offset().y / ROW_HEIGHT).floor() as usize;
            let visible = (view_h / ROW_HEIGHT).ceil() as usize + 1;
            if target < top || target >= top + visible {
                app.scroll_offset = Some(((target as f32 * ROW_HEIGHT) - view_h / 2.0).max(0.0));
                ui.ctx().request_repaint();
            }
        }

        if let Some(row) = clicked {
            app.move_to(row);
        }
        if let Some(row) = opened {
            app.move_to(row);
            app.enter_selected();
        }
    });
}

fn paint_row(ui: &egui::Ui, rect: egui::Rect, entry: &fs_util::Entry, selected: bool) {
    let font = FontId::monospace(14.0);
    let meta_font = FontId::monospace(12.0);
    let y = rect.center().y;

    let (marker, marker_color) = match entry.kind {
        Kind::Dir => ("▸", Color32::from_rgb(110, 170, 255)),
        Kind::Link => ("↗", Color32::from_rgb(190, 140, 255)),
        Kind::File => ("·", Color32::from_rgb(120, 120, 130)),
    };
    let name_color = if selected {
        Color32::WHITE
    } else if entry.hidden {
        Color32::from_rgb(110, 110, 118)
    } else {
        match entry.kind {
            Kind::Dir => Color32::from_rgb(110, 170, 255),
            Kind::Link => Color32::from_rgb(190, 140, 255),
            Kind::File => Color32::from_rgb(215, 215, 220),
        }
    };

    let painter = ui.painter();
    painter.text(
        egui::pos2(rect.left() + 10.0, y),
        Align2::LEFT_CENTER,
        marker,
        font.clone(),
        marker_color,
    );

    let name_width = (rect.width() - META_WIDTH - 30.0).max(60.0);
    let mut name = entry.name.clone();
    if entry.kind == Kind::Dir {
        name.push('/');
    }
    let max_chars = (name_width / 8.2) as usize;
    if max_chars > 1 && name.chars().count() > max_chars {
        name = name.chars().take(max_chars - 1).collect::<String>() + "…";
    }
    painter.text(
        egui::pos2(rect.left() + 28.0, y),
        Align2::LEFT_CENTER,
        name,
        font,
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

fn dialog_window(app: &mut App, ctx: &egui::Context) {
    let Some(mut dialog) = app.dialog.take() else {
        return;
    };
    let mut commit = false;
    let mut cancel = false;

    let (title, hint) = match &dialog {
        Dialog::Rename { .. } => ("重命名", "新名称"),
        Dialog::NewDir { .. } => ("新建文件夹", "文件夹名"),
        Dialog::NewFile { .. } => ("新建文件", "文件名"),
    };
    let value = match &mut dialog {
        Dialog::Rename { value, .. } | Dialog::NewDir { value } | Dialog::NewFile { value } => value,
    };

    egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(value)
                    .hint_text(hint)
                    .desired_width(320.0),
            );
            if app.dialog_focus {
                resp.request_focus();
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
        });

    app.dialog_focus = false;
    if commit {
        app.dialog = Some(dialog);
        app.commit_dialog();
    } else if !cancel {
        app.dialog = Some(dialog);
    }
}
