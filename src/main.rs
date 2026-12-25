#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod action;
mod app;
mod archive;
mod bookmarks;
mod config;
mod fs_util;
mod history;
mod keymap;
mod markdown;
mod media;
mod office;
mod preview;
mod sys_clipboard;
mod tab;
mod theme;
mod ui;
mod undo;
mod vfs;
mod worker;

use std::sync::Arc;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([720.0, 480.0])
            .with_title("wyazi"),
        ..Default::default()
    };

    eframe::run_native(
        "wyazi",
        options,
        Box::new(|cc| {
            setup_fonts(&cc.egui_ctx);
            setup_style(&cc.egui_ctx);
            Ok(Box::new(app::App::new(&cc.egui_ctx)))
        }),
    )
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    // egui's bundled fonts have no CJK glyphs; borrow a system CJK font.
    for path in cjk_font_candidates() {
        if let Ok(bytes) = std::fs::read(&path) {
            fonts
                .font_data
                .insert("cjk".to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(family).or_default().push("cjk".to_owned());
            }
            break;
        }
    }
    ctx.set_fonts(fonts);
}

#[cfg(windows)]
fn cjk_font_candidates() -> Vec<std::path::PathBuf> {
    let fonts_dir = std::env::var_os("WINDIR")
        .map(|dir| std::path::PathBuf::from(dir).join("Fonts"))
        .unwrap_or_else(|| std::path::PathBuf::from("C:/Windows/Fonts"));
    ["Deng.ttf", "msyh.ttc", "simhei.ttf", "simsun.ttc"]
        .iter()
        .map(|name| fonts_dir.join(name))
        .collect()
}

#[cfg(target_os = "macos")]
fn cjk_font_candidates() -> Vec<std::path::PathBuf> {
    [
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "/System/Library/Fonts/STHeiti Medium.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "/System/Library/Fonts/Supplemental/Songti.ttc",
        "/System/Library/Fonts/PingFang.ttc",
    ]
    .iter()
    .map(std::path::PathBuf::from)
    .collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn cjk_font_candidates() -> Vec<std::path::PathBuf> {
    [
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
    ]
    .iter()
    .map(std::path::PathBuf::from)
    .collect()
}

#[cfg(not(any(unix, windows)))]
fn cjk_font_candidates() -> Vec<std::path::PathBuf> {
    Vec::new()
}

fn setup_style(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 4.0);
        style.spacing.button_padding = egui::vec2(6.0, 3.0);
    });
}
