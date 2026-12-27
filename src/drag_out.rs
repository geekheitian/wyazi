use std::collections::HashSet;
use std::path::{Path, PathBuf};
#[cfg(any(test, target_os = "macos", windows))]
use std::sync::OnceLock;
#[cfg(any(target_os = "macos", windows))]
use std::sync::{Arc, Mutex};

use crate::fs_util::Entry;

/// Pointer travel in points required before a press on a row becomes a native drag.
pub const DRAG_START_THRESHOLD: f32 = 6.0;

#[cfg(any(test, target_os = "macos", windows))]
const ICON_SIZE: u32 = 32;
#[cfg(any(test, target_os = "macos", windows))]
const ICON_BG: [f32; 4] = [37.0 / 255.0, 99.0 / 255.0, 235.0 / 255.0, 1.0];
#[cfg(any(test, target_os = "macos", windows))]
const ICON_FG: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragOutcome {
    Started,
    #[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
    Dropped,
    #[cfg_attr(not(any(test, target_os = "macos", windows)), allow(dead_code))]
    Cancelled,
}

pub trait DragOutBackend: Send + Sync {
    fn start_file_drag(
        &self,
        window: Option<&eframe::Frame>,
        paths: &[PathBuf],
        ctx: Option<egui::Context>,
    ) -> Result<DragOutcome, String>;
}

pub fn resolve_drag_targets(
    row_path: &Path,
    entries: &[Entry],
    marked: &HashSet<PathBuf>,
) -> Vec<PathBuf> {
    if !marked.contains(row_path) {
        return vec![row_path.to_path_buf()];
    }
    entries
        .iter()
        .filter(|entry| marked.contains(&entry.path))
        .map(|entry| entry.path.clone())
        .collect()
}

#[cfg(any(test, target_os = "macos", windows))]
pub fn drag_icon_png() -> &'static [u8] {
    static ICON: OnceLock<Vec<u8>> = OnceLock::new();
    ICON.get_or_init(encode_drag_icon)
}

#[cfg(any(test, target_os = "macos", windows))]
fn encode_drag_icon() -> Vec<u8> {
    let mut image = image::RgbaImage::new(ICON_SIZE, ICON_SIZE);
    for py in 0..ICON_SIZE {
        for px in 0..ICON_SIZE {
            let mut acc = [0.0_f32; 4];
            for sy in 0..4 {
                for sx in 0..4 {
                    let x = px as f32 + (sx as f32 + 0.5) / 4.0;
                    let y = py as f32 + (sy as f32 + 0.5) / 4.0;
                    let sample = icon_sample(x, y);
                    for (slot, value) in acc.iter_mut().zip(sample) {
                        *slot += value;
                    }
                }
            }
            let inv = 1.0 / 16.0;
            let alpha = acc[3] * inv;
            let (r, g, b) = if alpha > 0.0 {
                (
                    acc[0] * inv / alpha,
                    acc[1] * inv / alpha,
                    acc[2] * inv / alpha,
                )
            } else {
                (0.0, 0.0, 0.0)
            };
            image.put_pixel(
                px,
                py,
                image::Rgba([
                    to_u8(r),
                    to_u8(g),
                    to_u8(b),
                    to_u8(alpha),
                ]),
            );
        }
    }
    let mut bytes = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut bytes);
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("encode drag icon PNG");
    bytes
}

#[cfg(any(test, target_os = "macos", windows))]
fn icon_sample(x: f32, y: f32) -> [f32; 4] {
    let mut out = [0.0_f32; 4];
    if inside_rounded_rect(x, y, 0.5, 0.5, 31.5, 31.5, 7.0) {
        over(&mut out, ICON_BG);
    }
    if inside_rounded_rect(x, y, 8.0, 5.0, 24.0, 27.0, 2.5) {
        over(&mut out, ICON_FG);
    }
    let line = inside_rect(x, y, 11.5, 10.8, 20.5, 12.2)
        || inside_rect(x, y, 11.5, 15.0, 20.5, 16.4)
        || inside_rect(x, y, 11.5, 19.2, 20.5, 20.6);
    if line {
        over(&mut out, ICON_BG);
    }
    out
}

#[cfg(any(test, target_os = "macos", windows))]
fn over(dst: &mut [f32; 4], src: [f32; 4]) {
    let sa = src[3];
    let inv = 1.0 - sa;
    for i in 0..3 {
        dst[i] = src[i] * sa + dst[i] * inv;
    }
    dst[3] = sa + dst[3] * inv;
}

#[cfg(any(test, target_os = "macos", windows))]
fn inside_rect(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> bool {
    x >= x0 && x <= x1 && y >= y0 && y <= y1
}

#[cfg(any(test, target_os = "macos", windows))]
fn inside_rounded_rect(
    x: f32,
    y: f32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    radius: f32,
) -> bool {
    if x < x0 || x > x1 || y < y0 || y > y1 {
        return false;
    }
    let cx = x.clamp(x0 + radius, x1 - radius);
    let cy = y.clamp(y0 + radius, y1 - radius);
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= radius * radius
}

#[cfg(any(test, target_os = "macos", windows))]
fn to_u8(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub struct NativeDragOut;

impl DragOutBackend for NativeDragOut {
    #[cfg(any(target_os = "macos", windows))]
    fn start_file_drag(
        &self,
        window: Option<&eframe::Frame>,
        paths: &[PathBuf],
        ctx: Option<egui::Context>,
    ) -> Result<DragOutcome, String> {
        let Some(frame) = window else {
            return Err("无法获取窗口句柄".to_owned());
        };
        let existing = existing_absolute_paths(paths);
        if existing.is_empty() {
            return Err("没有可拖出的文件".to_owned());
        }
        let outcome = Arc::new(Mutex::new(None));
        let callback_outcome = Arc::clone(&outcome);
        let options = drag::Options {
            mode: drag::DragMode::Copy,
            ..Default::default()
        };
        drag::start_drag(
            frame,
            drag::DragItem::Files(existing),
            drag::Image::Raw(drag_icon_png().to_vec()),
            move |result, _cursor| {
                let mapped = match result {
                    drag::DragResult::Dropped => DragOutcome::Dropped,
                    drag::DragResult::Cancel => DragOutcome::Cancelled,
                };
                if let Ok(mut slot) = callback_outcome.lock() {
                    *slot = Some(mapped);
                }
                if let Some(ctx) = &ctx {
                    ctx.request_repaint();
                }
            },
            options,
        )
        .map_err(|err| err.to_string())?;
        let recorded = outcome
            .lock()
            .ok()
            .and_then(|slot| *slot)
            .unwrap_or(DragOutcome::Started);
        Ok(recorded)
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn start_file_drag(
        &self,
        _window: Option<&eframe::Frame>,
        _paths: &[PathBuf],
        _ctx: Option<egui::Context>,
    ) -> Result<DragOutcome, String> {
        Err("当前平台暂不支持原生拖出".to_owned())
    }
}

#[cfg(any(target_os = "macos", windows))]
fn existing_absolute_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut existing = Vec::new();
    for path in paths {
        if std::fs::symlink_metadata(path).is_err() {
            continue;
        }
        let resolved = match std::path::absolute(path) {
            Ok(path) => path,
            Err(_) => match std::fs::canonicalize(path) {
                Ok(path) => path,
                Err(_) => continue,
            },
        };
        if !existing.contains(&resolved) {
            existing.push(resolved);
        }
    }
    existing
}

pub struct NoopDragOut;

impl DragOutBackend for NoopDragOut {
    fn start_file_drag(
        &self,
        _window: Option<&eframe::Frame>,
        _paths: &[PathBuf],
        _ctx: Option<egui::Context>,
    ) -> Result<DragOutcome, String> {
        Ok(DragOutcome::Started)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_util::Kind;

    fn entry(name: &str) -> Entry {
        Entry {
            name: name.to_owned(),
            path: PathBuf::from(format!("/tmp/{name}")),
            kind: Kind::File,
            size: 0,
            modified: None,
            hidden: false,
        }
    }

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn dragging_unmarked_row_targets_only_that_row() {
        let entries = vec![entry("a.txt"), entry("b.txt"), entry("c.txt")];
        let marked: HashSet<PathBuf> = [
            PathBuf::from("/tmp/a.txt"),
            PathBuf::from("/tmp/c.txt"),
        ]
        .into_iter()
        .collect();
        let row = PathBuf::from("/tmp/b.txt");
        let targets = resolve_drag_targets(&row, &entries, &marked);
        assert_eq!(targets, vec![row]);
    }

    #[test]
    fn dragging_marked_row_targets_all_marked_in_entry_order() {
        let entries = vec![entry("a.txt"), entry("b.txt"), entry("c.txt")];
        let marked: HashSet<PathBuf> = [
            PathBuf::from("/tmp/c.txt"),
            PathBuf::from("/tmp/a.txt"),
        ]
        .into_iter()
        .collect();
        let targets =
            resolve_drag_targets(Path::new("/tmp/c.txt"), &entries, &marked);
        assert_eq!(
            targets,
            vec![PathBuf::from("/tmp/a.txt"), PathBuf::from("/tmp/c.txt")]
        );
    }

    #[test]
    fn drag_icon_is_decodable_32x32_png() {
        let bytes = drag_icon_png();
        let decoded = image::load_from_memory(bytes).unwrap();
        assert_eq!(decoded.width(), 32);
        assert_eq!(decoded.height(), 32);
        let rgba = decoded.to_rgba8();
        assert!(rgba.get_pixel(16, 16)[3] > 0);
        assert_eq!(rgba.get_pixel(0, 0)[3], 0);
    }

    #[test]
    fn backends_are_send_sync_and_native_rejects_missing_window() {
        assert_send_sync::<NoopDragOut>();
        assert_send_sync::<NativeDragOut>();
        let err = NativeDragOut
            .start_file_drag(None, &[PathBuf::from("/tmp/a.txt")], None)
            .unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(
            NoopDragOut
                .start_file_drag(None, &[PathBuf::from("/tmp/a.txt")], None)
                .unwrap(),
            DragOutcome::Started
        );
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn existing_absolute_paths_filters_missing_and_deduplicates() {
        let dir = std::env::temp_dir().join(format!(
            "wyazi-drag-out-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("sample.txt");
        std::fs::write(&file, b"ok").unwrap();
        let missing = dir.join("missing.txt");

        let resolved = existing_absolute_paths(&[
            missing,
            file.clone(),
            file.clone(),
        ]);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(resolved.len(), 1);
        assert!(resolved[0].is_absolute());
        assert_eq!(resolved[0].file_name(), file.file_name());
    }
}
