#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod action;
mod app;
mod archive;
mod bookmarks;
mod config;
mod drag_out;
mod fs_util;
mod history;
mod keymap;
mod markdown;
mod media;
mod office;
mod pdf;
mod preview;
mod search;
mod sort;
mod sys_clipboard;
mod tab;
mod theme;
mod ui;
mod tools;
mod undo;
mod vfs;
mod worker;

use std::sync::Arc;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        #[cfg(feature = "glow")]
        renderer: eframe::Renderer::Glow,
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
    for path in fs_util::cjk_font_candidates() {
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

fn setup_style(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 4.0);
        style.spacing.button_padding = egui::vec2(6.0, 3.0);
    });
}
