use std::io::Read;
use std::path::Path;

use crate::fs_util::Entry;

const MAX_TEXT: u64 = 512 * 1024;
const MAX_IMAGE: u64 = 32 * 1024 * 1024;
const MAX_LINE_LEN: usize = 4096;
const MAX_LINES: usize = 10_000;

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
        reason: &'static str,
    },
    Error(String),
}

pub fn load(ctx: &egui::Context, entry: &Entry) -> Preview {
    if entry.is_dir() {
        return match std::fs::read_dir(&entry.path) {
            Ok(items) => Preview::Dir {
                count: items.count(),
            },
            Err(err) => Preview::Error(format!("无法读取目录: {err}")),
        };
    }
    load_file(ctx, &entry.path, entry.size)
}

fn load_file(ctx: &egui::Context, path: &Path, size: u64) -> Preview {
    if is_image(path) {
        if size > MAX_IMAGE {
            return Preview::TooLarge {
                size,
                reason: "文件过大",
            };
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
        return Preview::TooLarge {
            size,
            reason: "文件过大",
        };
    }

    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(err) => return Preview::Error(err.to_string()),
    };
    let mut bytes = Vec::new();
    if let Err(err) = file.take(MAX_TEXT + 1).read_to_end(&mut bytes) {
        return Preview::Error(err.to_string());
    }
    if bytes.len() as u64 > MAX_TEXT {
        return Preview::TooLarge {
            size: size.max(bytes.len() as u64),
            reason: "文件过大",
        };
    }
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return Preview::Binary { size };
    }
    match String::from_utf8(bytes) {
        Ok(content) => {
            if exceeds_layout_limits(&content) {
                return Preview::TooLarge {
                    size: size.max(content.len() as u64),
                    reason: "单行过长或行数过多",
                };
            }
            Preview::Text {
                content,
                language: language_for(path),
            }
        }
        Err(_) => Preview::Binary { size },
    }
}

fn exceeds_layout_limits(content: &str) -> bool {
    if content.bytes().filter(|b| *b == b'\n').count() + 1 > MAX_LINES {
        return true;
    }
    content.split('\n').any(|line| line.len() > MAX_LINE_LEN)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "wyazi-preview-test-{}-{id}",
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

    #[test]
    fn load_file_reads_text() {
        let tmp = TempDir::new();
        let path = tmp.path().join("sample.rs");
        fs::write(&path, b"fn main() {}\n").unwrap();
        let ctx = egui::Context::default();
        match load_file(&ctx, &path, 13) {
            Preview::Text { content, language } => {
                assert_eq!(content, "fn main() {}\n");
                assert_eq!(language, "rs");
            }
            _ => panic!("expected text preview"),
        }
    }

    #[test]
    fn load_file_detects_binary() {
        let tmp = TempDir::new();
        let path = tmp.path().join("data.bin");
        fs::write(&path, [0u8, 1, 2, 3]).unwrap();
        let ctx = egui::Context::default();
        match load_file(&ctx, &path, 4) {
            Preview::Binary { size } => assert_eq!(size, 4),
            _ => panic!("expected binary preview"),
        }
    }

    #[test]
    fn load_file_enforces_limit_even_when_metadata_size_is_stale() {
        let tmp = TempDir::new();
        let path = tmp.path().join("large.txt");
        let data = vec![b'a'; MAX_TEXT as usize + 1];
        fs::write(&path, &data).unwrap();
        let ctx = egui::Context::default();
        match load_file(&ctx, &path, 0) {
            Preview::TooLarge { size, reason } => {
                assert!(size > MAX_TEXT);
                assert_eq!(reason, "文件过大");
            }
            _ => panic!("expected too-large preview"),
        }
    }

    #[test]
    fn load_file_rejects_huge_single_line() {
        let tmp = TempDir::new();
        let path = tmp.path().join("minified.json");
        let data = "a".repeat(MAX_LINE_LEN + 1);
        fs::write(&path, data).unwrap();
        let ctx = egui::Context::default();
        match load_file(&ctx, &path, 0) {
            Preview::TooLarge { reason, .. } => {
                assert_eq!(reason, "单行过长或行数过多");
            }
            _ => panic!("expected too-large preview for huge single line"),
        }
    }
}
