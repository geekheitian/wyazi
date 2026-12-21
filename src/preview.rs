use std::path::Path;

use crate::fs_util::Entry;

const MAX_TEXT: u64 = 512 * 1024;
const MAX_IMAGE: u64 = 32 * 1024 * 1024;

pub enum Preview {
    Dir { count: usize },
    Text {
        content: String,
        language: &'static str,
    },
    Image {
        texture: egui::TextureHandle,
    },
    Binary {
        size: u64,
    },
    TooLarge {
        size: u64,
    },
    Error(String),
}

pub fn load(ctx: &egui::Context, entry: &Entry) -> Preview {
    if entry.is_dir() {
        let count = std::fs::read_dir(&entry.path)
            .map(|items| items.count())
            .unwrap_or(0);
        return Preview::Dir { count };
    }
    load_file(ctx, &entry.path, entry.size)
}

fn load_file(ctx: &egui::Context, path: &Path, size: u64) -> Preview {
    if is_image(path) {
        if size > MAX_IMAGE {
            return Preview::TooLarge { size };
        }
        return match image::open(path) {
            Ok(img) => {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let color_image = egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    rgba.as_raw(),
                );
                let texture = ctx.load_texture(
                    format!("preview:{}", path.display()),
                    color_image,
                    egui::TextureOptions::LINEAR,
                );
                Preview::Image { texture }
            }
            Err(err) => Preview::Error(format!("图片加载失败: {err}")),
        };
    }

    if size > MAX_TEXT {
        return Preview::TooLarge { size };
    }

    match std::fs::read(path) {
        Ok(bytes) => {
            if bytes.iter().take(8192).any(|b| *b == 0) {
                return Preview::Binary { size };
            }
            match String::from_utf8(bytes) {
                Ok(content) => Preview::Text {
                    content,
                    language: language_for(path),
                },
                Err(_) => Preview::Binary { size },
            }
        }
        Err(err) => Preview::Error(err.to_string()),
    }
}

fn is_image(path: &Path) -> bool {
    matches!(
        ext(path).as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
    )
}

fn ext(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

pub fn language_for(path: &Path) -> &'static str {
    match ext(path).as_str() {
        "rs" => "rs",
        "py" => "py",
        "js" | "mjs" | "cjs" => "js",
        "ts" => "ts",
        "tsx" => "tsx",
        "json" => "json",
        "toml" => "toml",
        "md" | "markdown" => "md",
        "c" | "h" => "c",
        "cpp" | "cc" | "hpp" | "hxx" => "cpp",
        "go" => "go",
        "java" => "java",
        "sh" | "bash" => "sh",
        "css" => "css",
        "html" | "htm" => "html",
        "xml" => "xml",
        "yaml" | "yml" => "yaml",
        "sql" => "sql",
        "ps1" => "ps1",
        "lua" => "lua",
        _ => "txt",
    }
}
