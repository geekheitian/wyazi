use egui::Color32;
use egui_extras::syntax_highlighting::CodeTheme;

use crate::config::ThemeMode;

#[derive(Clone, Copy, Debug)]
pub struct ThemePalette {
    pub mode: ThemeMode,
    pub selected_bg: Color32,
    pub selected_text: Color32,
    pub parent_current_bg: Color32,
    pub dir_color: Color32,
    pub link_color: Color32,
    pub file_color: Color32,
    pub hidden_color: Color32,
    pub meta_color: Color32,
    pub meta_selected_color: Color32,
    pub mark_bar_color: Color32,
    pub mark_bg_color: Color32,
    pub status_color: Color32,
    pub status_error_color: Color32,
    pub badge_color: Color32,
    pub md_heading_color: Color32,
    pub md_link_color: Color32,
    pub md_code_bg: Color32,
    pub md_quote_bar: Color32,
    pub table_header_bg: Color32,
    pub table_border: Color32,
    pub card_bg: Color32,
    pub drop_overlay_bg: Color32,
    pub drop_overlay_border: Color32,
}

impl ThemePalette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
        }
    }

    pub fn dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            selected_bg: Color32::from_rgb(38, 79, 120),
            selected_text: Color32::from_rgb(255, 255, 255),
            parent_current_bg: Color32::from_rgb(42, 48, 58),
            dir_color: Color32::from_rgb(110, 170, 255),
            link_color: Color32::from_rgb(190, 140, 255),
            file_color: Color32::from_rgb(215, 215, 220),
            hidden_color: Color32::from_rgb(110, 110, 118),
            meta_color: Color32::from_rgb(125, 125, 135),
            meta_selected_color: Color32::from_rgb(225, 225, 230),
            mark_bar_color: Color32::from_rgb(230, 185, 75),
            mark_bg_color: Color32::from_rgba_unmultiplied(230, 185, 75, 22),
            status_color: Color32::from_rgb(140, 140, 150),
            status_error_color: Color32::from_rgb(235, 110, 110),
            badge_color: Color32::from_rgb(230, 185, 75),
            md_heading_color: Color32::from_rgb(130, 190, 255),
            md_link_color: Color32::from_rgb(120, 170, 255),
            md_code_bg: Color32::from_rgba_unmultiplied(255, 255, 255, 20),
            md_quote_bar: Color32::from_rgb(88, 132, 184),
            table_header_bg: Color32::from_rgb(48, 56, 68),
            table_border: Color32::from_rgb(72, 80, 92),
            card_bg: Color32::from_rgb(40, 44, 52),
            drop_overlay_bg: Color32::from_rgba_unmultiplied(24, 38, 58, 228),
            drop_overlay_border: Color32::from_rgb(110, 170, 255),
        }
    }

    pub fn light() -> Self {
        Self {
            mode: ThemeMode::Light,
            selected_bg: Color32::from_rgb(204, 225, 247),
            selected_text: Color32::from_rgb(20, 25, 35),
            parent_current_bg: Color32::from_rgb(226, 232, 240),
            dir_color: Color32::from_rgb(25, 95, 180),
            link_color: Color32::from_rgb(130, 60, 180),
            file_color: Color32::from_rgb(45, 50, 60),
            hidden_color: Color32::from_rgb(150, 155, 165),
            meta_color: Color32::from_rgb(105, 110, 120),
            meta_selected_color: Color32::from_rgb(35, 45, 60),
            mark_bar_color: Color32::from_rgb(190, 135, 15),
            mark_bg_color: Color32::from_rgba_unmultiplied(190, 135, 15, 26),
            status_color: Color32::from_rgb(95, 100, 110),
            status_error_color: Color32::from_rgb(190, 50, 50),
            badge_color: Color32::from_rgb(170, 115, 10),
            md_heading_color: Color32::from_rgb(30, 85, 150),
            md_link_color: Color32::from_rgb(25, 95, 180),
            md_code_bg: Color32::from_rgba_unmultiplied(40, 50, 70, 16),
            md_quote_bar: Color32::from_rgb(140, 160, 185),
            table_header_bg: Color32::from_rgb(232, 238, 246),
            table_border: Color32::from_rgb(200, 208, 220),
            card_bg: Color32::from_rgb(245, 247, 250),
            drop_overlay_bg: Color32::from_rgba_unmultiplied(232, 241, 252, 236),
            drop_overlay_border: Color32::from_rgb(25, 95, 180),
        }
    }

    pub fn code_theme(&self, font_size: f32) -> CodeTheme {
        match self.mode {
            ThemeMode::Dark => CodeTheme::dark(font_size),
            ThemeMode::Light => CodeTheme::light(font_size),
        }
    }
}

pub fn apply_theme(ctx: &egui::Context, mode: ThemeMode) {
    let (preference, visuals) = match mode {
        ThemeMode::Dark => (egui::ThemePreference::Dark, egui::Visuals::dark()),
        ThemeMode::Light => {
            (egui::ThemePreference::Light, egui::Visuals::light())
        }
    };
    ctx.set_theme(preference);
    ctx.set_visuals(visuals);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_palettes_differ_in_key_colors() {
        let dark = ThemePalette::for_mode(ThemeMode::Dark);
        let light = ThemePalette::for_mode(ThemeMode::Light);
        assert_ne!(dark.selected_bg, light.selected_bg);
        assert_ne!(dark.file_color, light.file_color);
        assert_ne!(dark.status_error_color, light.status_error_color);
    }
}
