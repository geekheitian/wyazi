use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::fs_util::Entry;

const MAX_TEXT: u64 = 512 * 1024;
const MAX_IMAGE: u64 = 32 * 1024 * 1024;
const MAX_LINE_LEN: usize = 4096;
const MAX_LINES: usize = 10_000;
pub const PREVIEW_CACHE_CAPACITY: usize = 24;

pub enum PreviewData {
    Dir {
        count: usize,
    },
    Text {
        content: String,
        language: &'static str,
    },
    Image {
        width: usize,
        height: usize,
        rgba: Vec<u8>,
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

#[derive(Clone)]
pub enum Preview {
    Dir {
        count: usize,
    },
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

impl Preview {
    pub fn from_data(ctx: &egui::Context, path: &Path, data: PreviewData) -> Self {
        match data {
            PreviewData::Dir { count } => Preview::Dir { count },
            PreviewData::Text { content, language } => {
                Preview::Text { content, language }
            }
            PreviewData::Image {
                width,
                height,
                rgba,
            } => {
                let color_image =
                    egui::ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                let texture = ctx.load_texture(
                    format!("preview:{}", path.display()),
                    color_image,
                    egui::TextureOptions::LINEAR,
                );
                Preview::Image { texture }
            }
            PreviewData::Binary { size } => Preview::Binary { size },
            PreviewData::TooLarge { size, reason } => {
                Preview::TooLarge { size, reason }
            }
            PreviewData::Error(message) => Preview::Error(message),
        }
    }
}

pub trait Previewer: Send + Sync {
    fn preview(&self, entry: &Entry) -> Option<PreviewData>;
}

pub struct DirPreviewer;

impl Previewer for DirPreviewer {
    fn preview(&self, entry: &Entry) -> Option<PreviewData> {
        if !entry.is_dir() {
            return None;
        }
        let data = match std::fs::read_dir(&entry.path) {
            Ok(items) => PreviewData::Dir {
                count: items.count(),
            },
            Err(err) => PreviewData::Error(format!("无法读取目录: {err}")),
        };
        Some(data)
    }
}

pub struct ImagePreviewer;

impl Previewer for ImagePreviewer {
    fn preview(&self, entry: &Entry) -> Option<PreviewData> {
        if entry.is_dir() || !is_image(&entry.path) {
            return None;
        }
        if entry.size > MAX_IMAGE {
            return Some(PreviewData::TooLarge {
                size: entry.size,
                reason: "文件过大",
            });
        }
        let data = match image::open(&entry.path) {
            Ok(img) => {
                let rgba = img.to_rgba8();
                let (width, height) = rgba.dimensions();
                PreviewData::Image {
                    width: width as usize,
                    height: height as usize,
                    rgba: rgba.into_raw(),
                }
            }
            Err(err) => PreviewData::Error(format!("图片加载失败: {err}")),
        };
        Some(data)
    }
}

pub struct TextPreviewer;

impl Previewer for TextPreviewer {
    fn preview(&self, entry: &Entry) -> Option<PreviewData> {
        if entry.is_dir() || is_image(&entry.path) {
            return None;
        }
        Some(load_file_data(&entry.path, entry.size))
    }
}

pub struct PreviewPipeline {
    previewers: Vec<Box<dyn Previewer>>,
}

impl Default for PreviewPipeline {
    fn default() -> Self {
        Self::default_pipeline()
    }
}

impl PreviewPipeline {
    pub fn default_pipeline() -> Self {
        Self::new(vec![
            Box::new(DirPreviewer),
            Box::new(ImagePreviewer),
            Box::new(TextPreviewer),
        ])
    }

    pub fn new(previewers: Vec<Box<dyn Previewer>>) -> Self {
        Self { previewers }
    }

    pub fn preview(&self, entry: &Entry) -> Option<PreviewData> {
        self.previewers.iter().find_map(|previewer| previewer.preview(entry))
    }
}

fn load_file_data(path: &Path, size: u64) -> PreviewData {
    if size > MAX_TEXT {
        return PreviewData::TooLarge {
            size,
            reason: "文件过大",
        };
    }

    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(err) => return PreviewData::Error(err.to_string()),
    };
    let mut bytes = Vec::new();
    if let Err(err) = file.take(MAX_TEXT + 1).read_to_end(&mut bytes) {
        return PreviewData::Error(err.to_string());
    }
    if bytes.len() as u64 > MAX_TEXT {
        return PreviewData::TooLarge {
            size: size.max(bytes.len() as u64),
            reason: "文件过大",
        };
    }
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return PreviewData::Binary { size };
    }
    match String::from_utf8(bytes) {
        Ok(content) => {
            if exceeds_layout_limits(&content) {
                return PreviewData::TooLarge {
                    size: size.max(content.len() as u64),
                    reason: "单行过长或行数过多",
                };
            }
            PreviewData::Text {
                content,
                language: language_for(path),
            }
        }
        Err(_) => PreviewData::Binary { size },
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

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PreviewKey {
    pub path: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl PreviewKey {
    pub fn from_entry(entry: &Entry) -> Self {
        Self {
            path: entry.path.clone(),
            size: entry.size,
            modified: entry.modified,
        }
    }
}

pub struct PreviewCache {
    capacity: usize,
    entries: Vec<(PreviewKey, Preview)>,
}

impl PreviewCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Vec::new(),
        }
    }

    pub fn get(&mut self, key: &PreviewKey) -> Option<Preview> {
        let index = self.entries.iter().position(|(k, _)| k == key)?;
        let entry = self.entries.remove(index);
        let preview = entry.1.clone();
        self.entries.push(entry);
        Some(preview)
    }

    pub fn insert(&mut self, key: PreviewKey, preview: Preview) {
        if self.capacity == 0 {
            return;
        }
        if let Some(index) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(index);
        }
        if self.entries.len() >= self.capacity {
            self.entries.remove(0);
        }
        self.entries.push((key, preview));
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn invalidate_path(&mut self, path: &Path) {
        self.entries.retain(|(key, _)| key.path != path);
    }

    pub fn invalidate_dir(&mut self, dir: &Path) {
        self.entries
            .retain(|(key, _)| key.path.parent() != Some(dir));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_util::Kind;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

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

    fn file_entry(path: &Path) -> Entry {
        let meta = fs::metadata(path).ok();
        Entry {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path: path.to_path_buf(),
            kind: Kind::File,
            size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
            modified: meta.as_ref().and_then(|m| m.modified().ok()),
            hidden: false,
        }
    }

    fn dir_entry(path: &Path) -> Entry {
        Entry {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path: path.to_path_buf(),
            kind: Kind::Dir,
            size: 0,
            modified: None,
            hidden: false,
        }
    }

    #[test]
    fn load_file_reads_text() {
        let tmp = TempDir::new();
        let path = tmp.path().join("sample.rs");
        fs::write(&path, b"fn main() {}\n").unwrap();
        let pipeline = PreviewPipeline::default_pipeline();
        let entry = file_entry(&path);
        match pipeline.preview(&entry) {
            Some(PreviewData::Text { content, language }) => {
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
        let pipeline = PreviewPipeline::default_pipeline();
        let entry = file_entry(&path);
        match pipeline.preview(&entry) {
            Some(PreviewData::Binary { size }) => assert_eq!(size, 4),
            _ => panic!("expected binary preview"),
        }
    }

    #[test]
    fn load_file_enforces_limit_even_when_metadata_size_is_stale() {
        let tmp = TempDir::new();
        let path = tmp.path().join("large.txt");
        let data = vec![b'a'; MAX_TEXT as usize + 1];
        fs::write(&path, &data).unwrap();
        let pipeline = PreviewPipeline::default_pipeline();
        let mut entry = file_entry(&path);
        entry.size = 0;
        match pipeline.preview(&entry) {
            Some(PreviewData::TooLarge { size, reason }) => {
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
        let pipeline = PreviewPipeline::default_pipeline();
        let mut entry = file_entry(&path);
        entry.size = 0;
        match pipeline.preview(&entry) {
            Some(PreviewData::TooLarge { reason, .. }) => {
                assert_eq!(reason, "单行过长或行数过多");
            }
            _ => panic!("expected too-large preview for huge single line"),
        }
    }

    #[test]
    fn pipeline_previews_directories_and_reports_read_errors() {
        let tmp = TempDir::new();
        let sub = tmp.path().join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("a.txt"), b"a").unwrap();
        fs::write(sub.join("b.txt"), b"b").unwrap();
        let pipeline = PreviewPipeline::default_pipeline();
        match pipeline.preview(&dir_entry(&sub)) {
            Some(PreviewData::Dir { count }) => assert_eq!(count, 2),
            _ => panic!("expected directory preview"),
        }

        let missing = tmp.path().join("missing");
        match pipeline.preview(&dir_entry(&missing)) {
            Some(PreviewData::Error(message)) => {
                assert!(message.contains("无法读取目录"));
            }
            _ => panic!("expected directory error preview"),
        }
    }

    #[test]
    fn cache_hits_refresh_lru_order_and_evicts_oldest() {
        let mut cache = PreviewCache::new(2);
        let key_a = PreviewKey {
            path: PathBuf::from("/tmp/a.txt"),
            size: 1,
            modified: None,
        };
        let key_b = PreviewKey {
            path: PathBuf::from("/tmp/b.txt"),
            size: 1,
            modified: None,
        };
        let key_c = PreviewKey {
            path: PathBuf::from("/tmp/c.txt"),
            size: 1,
            modified: None,
        };
        cache.insert(key_a.clone(), Preview::Binary { size: 1 });
        cache.insert(key_b.clone(), Preview::Binary { size: 2 });
        assert!(cache.get(&key_a).is_some());
        cache.insert(key_c.clone(), Preview::Binary { size: 3 });
        assert!(cache.get(&key_b).is_none());
        assert!(cache.get(&key_a).is_some());
        assert!(cache.get(&key_c).is_some());
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn cache_key_invalidates_on_size_or_modified_change() {
        let mut cache = PreviewCache::new(4);
        let modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(10));
        let key = PreviewKey {
            path: PathBuf::from("/tmp/file.txt"),
            size: 4,
            modified,
        };
        cache.insert(key.clone(), Preview::Binary { size: 4 });
        assert!(cache.get(&key).is_some());

        let bigger = PreviewKey {
            size: 5,
            ..key.clone()
        };
        assert!(cache.get(&bigger).is_none());
        let newer = PreviewKey {
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(11)),
            ..key
        };
        assert!(cache.get(&newer).is_none());
    }

    #[test]
    fn cache_invalidates_directory_and_single_path() {
        let mut cache = PreviewCache::new(4);
        let dir = PathBuf::from("/tmp/dir");
        let key_a = PreviewKey {
            path: dir.join("a.txt"),
            size: 1,
            modified: None,
        };
        let key_b = PreviewKey {
            path: dir.join("b.txt"),
            size: 1,
            modified: None,
        };
        let key_other = PreviewKey {
            path: PathBuf::from("/tmp/other/c.txt"),
            size: 1,
            modified: None,
        };
        cache.insert(key_a.clone(), Preview::Binary { size: 1 });
        cache.insert(key_b.clone(), Preview::Binary { size: 1 });
        cache.insert(key_other.clone(), Preview::Binary { size: 1 });
        cache.invalidate_path(&key_a.path);
        assert!(cache.get(&key_a).is_none());
        assert!(cache.get(&key_b).is_some());
        cache.invalidate_dir(&dir);
        assert!(cache.get(&key_b).is_none());
        assert!(cache.get(&key_other).is_some());
    }
}
