use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::preview::DecodedImage;

pub const MAX_SVG_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_MEDIA_THUMB_DIM: u32 = 1600;
const THUMB_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_THUMB_BYTES: u64 = 32 * 1024 * 1024;
const MAX_BOX_DEPTH: usize = 8;
const MAX_BOXES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Heic,
    Video,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaMeta {
    pub kind_label: &'static str,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_secs: Option<f64>,
    pub codec: Option<String>,
    pub file_size: u64,
}

fn extension_lower(path: &Path) -> String {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

pub fn is_svg(path: &Path) -> bool {
    extension_lower(path) == "svg"
}

pub fn detect_media_kind(path: &Path) -> Option<MediaKind> {
    match extension_lower(path).as_str() {
        "heic" | "heif" => Some(MediaKind::Heic),
        "mp4" | "mov" | "m4v" | "mkv" | "webm" | "avi" => {
            Some(MediaKind::Video)
        }
        _ => None,
    }
}

fn media_label(path: &Path, kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Heic => {
            if extension_lower(path) == "heif" {
                "HEIF 图片"
            } else {
                "HEIC 图片"
            }
        }
        MediaKind::Video => match extension_lower(path).as_str() {
            "mp4" => "MP4 视频",
            "mov" => "MOV 视频",
            "m4v" => "M4V 视频",
            _ => "视频",
        },
    }
}

fn is_isobmff_extension(path: &Path) -> bool {
    matches!(
        extension_lower(path).as_str(),
        "heic" | "heif" | "mp4" | "mov" | "m4v"
    )
}

pub fn format_duration(secs: f64) -> String {
    let total = if !secs.is_finite() || secs <= 0.0 {
        0
    } else {
        secs.min(1.0e12).floor() as u64
    };
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

pub fn render_svg_bytes(
    bytes: &[u8],
    max_dim: u32,
) -> Result<(usize, usize, u32, u32, Vec<u8>), String> {
    let tree = resvg::usvg::Tree::from_data(
        bytes,
        &resvg::usvg::Options::default(),
    )
    .map_err(|err| format!("SVG 解析失败: {err}"))?;
    let size = tree.size();
    let orig_w = size.width();
    let orig_h = size.height();
    if !orig_w.is_finite()
        || !orig_h.is_finite()
        || orig_w <= 0.0
        || orig_h <= 0.0
    {
        return Err("SVG 尺寸无效".to_owned());
    }
    let max_dim = max_dim.max(1) as f32;
    let scale = (max_dim / orig_w).min(max_dim / orig_h).min(1.0);
    let target_w = (orig_w * scale).round().clamp(1.0, max_dim) as u32;
    let target_h = (orig_h * scale).round().clamp(1.0, max_dim) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(target_w, target_h)
        .ok_or_else(|| "SVG 尺寸无效".to_owned())?;
    let transform = resvg::tiny_skia::Transform::from_scale(
        target_w as f32 / orig_w,
        target_h as f32 / orig_h,
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let mut rgba = Vec::with_capacity(pixmap.data().len());
    for pixel in pixmap.data().as_chunks::<4>().0 {
        let alpha = pixel[3];
        if alpha == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
            continue;
        }
        let alpha16 = alpha as u16;
        let unpremultiply = |channel: u8| {
            ((channel as u16 * 255 + alpha16 / 2) / alpha16).min(255)
                as u8
        };
        rgba.extend_from_slice(&[
            unpremultiply(pixel[0]),
            unpremultiply(pixel[1]),
            unpremultiply(pixel[2]),
            alpha,
        ]);
    }
    Ok((
        target_w as usize,
        target_h as usize,
        orig_w.round().max(1.0) as u32,
        orig_h.round().max(1.0) as u32,
        rgba,
    ))
}

struct MetaState {
    duration_secs: Option<f64>,
    width: Option<u32>,
    height: Option<u32>,
    ispe: Option<(u32, u32)>,
    codec: Option<String>,
    boxes_seen: usize,
}

fn read_at<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    buf: &mut [u8],
) -> bool {
    if reader.seek(SeekFrom::Start(offset)).is_err() {
        return false;
    }
    reader.read_exact(buf).is_ok()
}

pub fn parse_isobmff_meta<R: Read + Seek>(
    reader: &mut R,
    kind_label: &'static str,
    file_size: u64,
) -> MediaMeta {
    let mut state = MetaState {
        duration_secs: None,
        width: None,
        height: None,
        ispe: None,
        codec: None,
        boxes_seen: 0,
    };
    if let Ok(file_len) = reader.seek(SeekFrom::End(0))
        && file_len > 0
    {
        walk_boxes(reader, 0, file_len, 0, &mut state);
    }
    let (ispe_width, ispe_height) = match state.ispe {
        Some((width, height)) => (Some(width), Some(height)),
        None => (None, None),
    };
    MediaMeta {
        kind_label,
        width: state.width.or(ispe_width),
        height: state.height.or(ispe_height),
        duration_secs: state.duration_secs,
        codec: state.codec,
        file_size,
    }
}

fn walk_boxes<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    depth: usize,
    state: &mut MetaState,
) {
    if depth > MAX_BOX_DEPTH || state.boxes_seen >= MAX_BOXES {
        return;
    }
    let mut offset = start;
    while offset.saturating_add(8) <= end {
        if state.boxes_seen >= MAX_BOXES {
            return;
        }
        let mut header = [0u8; 8];
        if !read_at(reader, offset, &mut header) {
            return;
        }
        state.boxes_seen += 1;
        let size32 = u32::from_be_bytes([
            header[0], header[1], header[2], header[3],
        ]) as u64;
        let kind = [header[4], header[5], header[6], header[7]];
        let (header_size, box_size) = if size32 == 1 {
            let mut extended = [0u8; 8];
            if !read_at(reader, offset + 8, &mut extended) {
                return;
            }
            (16u64, u64::from_be_bytes(extended))
        } else if size32 == 0 {
            (8u64, end - offset)
        } else {
            (8u64, size32)
        };
        if box_size < header_size {
            return;
        }
        let Some(box_end) = offset.checked_add(box_size) else {
            return;
        };
        if box_end > end {
            return;
        }
        let content_start = offset + header_size;
        match &kind {
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"iprp"
            | b"ipco" => {
                walk_boxes(reader, content_start, box_end, depth + 1, state);
            }
            b"meta" => {
                if content_start.saturating_add(4) <= box_end {
                    walk_boxes(
                        reader,
                        content_start + 4,
                        box_end,
                        depth + 1,
                        state,
                    );
                }
            }
            b"mvhd" => parse_mvhd(reader, content_start, box_end, state),
            b"tkhd" => parse_tkhd(reader, content_start, box_end, state),
            b"stsd" => parse_stsd(reader, content_start, box_end, state),
            b"ispe" => parse_ispe(reader, content_start, box_end, state),
            _ => {}
        }
        offset = box_end;
    }
}

fn parse_mvhd<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    state: &mut MetaState,
) {
    if state.duration_secs.is_some() {
        return;
    }
    let available = end.saturating_sub(start);
    let len = available.min(32) as usize;
    if len < 4 {
        return;
    }
    let mut buf = [0u8; 32];
    if !read_at(reader, start, &mut buf[..len]) {
        return;
    }
    let (timescale, duration) = match buf[0] {
        0 => {
            if len < 20 {
                return;
            }
            (
                u32::from_be_bytes([
                    buf[12], buf[13], buf[14], buf[15],
                ]),
                u64::from(u32::from_be_bytes([
                    buf[16], buf[17], buf[18], buf[19],
                ])),
            )
        }
        1 => {
            if len < 32 {
                return;
            }
            (
                u32::from_be_bytes([
                    buf[20], buf[21], buf[22], buf[23],
                ]),
                u64::from_be_bytes([
                    buf[24], buf[25], buf[26], buf[27], buf[28], buf[29],
                    buf[30], buf[31],
                ]),
            )
        }
        _ => return,
    };
    if timescale == 0 {
        return;
    }
    let secs = duration as f64 / timescale as f64;
    if secs.is_finite() && secs >= 0.0 {
        state.duration_secs = Some(secs);
    }
}

fn parse_tkhd<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    state: &mut MetaState,
) {
    let available = end.saturating_sub(start);
    if available < 1 {
        return;
    }
    let mut version = [0u8; 1];
    if !read_at(reader, start, &mut version) {
        return;
    }
    let dims_offset = match version[0] {
        0 if available >= 84 => start + 76,
        1 if available >= 96 => start + 88,
        _ => return,
    };
    let mut buf = [0u8; 8];
    if !read_at(reader, dims_offset, &mut buf) {
        return;
    }
    let width = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) >> 16;
    let height =
        u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]) >> 16;
    if width == 0 || height == 0 {
        return;
    }
    let larger = match (state.width, state.height) {
        (Some(current_w), Some(current_h)) => {
            width as u64 * height as u64
                > current_w as u64 * current_h as u64
        }
        _ => true,
    };
    if larger {
        state.width = Some(width);
        state.height = Some(height);
    }
}

fn parse_stsd<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    state: &mut MetaState,
) {
    if state.codec.is_some() || end.saturating_sub(start) < 16 {
        return;
    }
    let mut buf = [0u8; 16];
    if !read_at(reader, start, &mut buf) {
        return;
    }
    let fourcc = &buf[12..16];
    state.codec = codec_name(fourcc).map(str::to_owned);
}

fn codec_name(fourcc: &[u8]) -> Option<&'static str> {
    match fourcc {
        b"avc1" | b"avc3" => Some("H.264"),
        b"hvc1" | b"hev1" => Some("HEVC (H.265)"),
        b"mp4v" => Some("MPEG-4"),
        b"vp09" => Some("VP9"),
        b"av01" => Some("AV1"),
        b"apch" | b"apcn" | b"apcs" | b"apco" => Some("ProRes"),
        _ => None,
    }
}

fn parse_ispe<R: Read + Seek>(
    reader: &mut R,
    start: u64,
    end: u64,
    state: &mut MetaState,
) {
    if end.saturating_sub(start) < 12 {
        return;
    }
    let mut buf = [0u8; 12];
    if !read_at(reader, start, &mut buf) {
        return;
    }
    let width = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
    let height = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]);
    if width == 0 || height == 0 {
        return;
    }
    let larger = match state.ispe {
        Some((current_w, current_h)) => {
            width as u64 * height as u64
                > current_w as u64 * current_h as u64
        }
        None => true,
    };
    if larger {
        state.ispe = Some((width, height));
    }
}

pub fn inspect_media_file(path: &Path, kind: MediaKind) -> MediaMeta {
    let file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let label = media_label(path, kind);
    let empty = MediaMeta {
        kind_label: label,
        width: None,
        height: None,
        duration_secs: None,
        codec: None,
        file_size,
    };
    if !is_isobmff_extension(path) {
        return empty;
    }
    let Ok(mut file) = File::open(path) else {
        return empty;
    };
    parse_isobmff_meta(&mut file, label, file_size)
}

pub fn inspect_media_bytes(
    bytes: &[u8],
    path: &Path,
    kind: MediaKind,
) -> MediaMeta {
    let label = media_label(path, kind);
    let file_size = bytes.len() as u64;
    if !is_isobmff_extension(path) {
        return MediaMeta {
            kind_label: label,
            width: None,
            height: None,
            duration_secs: None,
            codec: None,
            file_size,
        };
    }
    let mut cursor = std::io::Cursor::new(bytes);
    parse_isobmff_meta(&mut cursor, label, file_size)
}

static NEXT_THUMB_ID: AtomicU64 = AtomicU64::new(0);

struct TempThumbDir {
    path: PathBuf,
}

impl TempThumbDir {
    fn new() -> Option<Self> {
        for _ in 0..8 {
            let id = NEXT_THUMB_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "wyazi-thumb-{}-{id}",
                std::process::id()
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => return Some(Self { path }),
                Err(err)
                    if err.kind() == io::ErrorKind::AlreadyExists =>
                {
                    continue;
                }
                Err(_) => return None,
            }
        }
        None
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempThumbDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn run_command_with_timeout(
    command: &mut Command,
    timeout: Duration,
) -> io::Result<bool> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command.spawn()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(false);
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err);
            }
        }
    }
}

fn absolutize(path: &Path) -> Option<PathBuf> {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return Some(canonical);
    }
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    std::env::current_dir().ok().map(|cwd| cwd.join(path))
}

fn decode_bounded_png(path: &Path) -> Option<DecodedImage> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_THUMB_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_THUMB_BYTES {
        return None;
    }
    let (width, height, orig_width, orig_height, rgba) =
        crate::preview::load_image_bytes(&bytes).ok()?;
    Some(DecodedImage {
        width,
        height,
        orig_width,
        orig_height,
        rgba,
    })
}

#[cfg(target_os = "macos")]
fn find_png(dir: &Path) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok().map(|item| item.path()))
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        })
        .collect();
    candidates.sort();
    candidates.into_iter().next()
}

#[cfg(target_os = "macos")]
fn run_qlmanage(abs_path: &Path, out_dir: &Path, size: u32) -> Option<()> {
    let ok = run_command_with_timeout(
        Command::new("/usr/bin/qlmanage")
            .arg("-t")
            .arg("-s")
            .arg(size.to_string())
            .arg("-o")
            .arg(out_dir)
            .arg(abs_path),
        THUMB_TIMEOUT,
    )
    .ok()?;
    if ok { Some(()) } else { None }
}

#[cfg(target_os = "macos")]
pub fn extract_media_thumbnail(
    path: &Path,
    kind: MediaKind,
) -> Option<DecodedImage> {
    if cfg!(test) {
        let _ = (path, kind);
        return None;
    }
    let abs = absolutize(path)?;
    let tmp = TempThumbDir::new()?;
    match kind {
        MediaKind::Heic => {
            let png = tmp.path().join("thumb.png");
            let ok = run_command_with_timeout(
                Command::new("/usr/bin/sips")
                    .arg("-s")
                    .arg("format")
                    .arg("png")
                    .arg("-Z")
                    .arg(MAX_MEDIA_THUMB_DIM.to_string())
                    .arg(&abs)
                    .arg("--out")
                    .arg(&png),
                THUMB_TIMEOUT,
            )
            .unwrap_or(false);
            if ok
                && png.is_file()
                && let Some(image) = decode_bounded_png(&png)
            {
                return Some(image);
            }
            run_qlmanage(&abs, tmp.path(), MAX_MEDIA_THUMB_DIM)?;
            let png = find_png(tmp.path())?;
            decode_bounded_png(&png)
        }
        MediaKind::Video => {
            run_qlmanage(&abs, tmp.path(), 1200)?;
            let png = find_png(tmp.path())?;
            decode_bounded_png(&png)
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn ffmpeg_command(abs_path: &Path, out_png: &Path, seek: bool) -> Command {
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error", "-y"]);
    if seek {
        command.args(["-ss", "00:00:01"]);
    }
    let scale_filter = format!(
        "scale={MAX_MEDIA_THUMB_DIM}:-1:force_original_aspect_ratio=decrease"
    );
    command
        .arg("-i")
        .arg(abs_path)
        .args(["-frames:v", "1", "-vf"])
        .arg(scale_filter)
        .arg(out_png);
    command
}

#[cfg(not(target_os = "macos"))]
pub fn extract_media_thumbnail(
    path: &Path,
    kind: MediaKind,
) -> Option<DecodedImage> {
    if cfg!(test) {
        let _ = (path, kind);
        return None;
    }
    match kind {
        MediaKind::Heic => None,
        MediaKind::Video => {
            let abs = absolutize(path)?;
            let tmp = TempThumbDir::new()?;
            let png = tmp.path().join("thumb.png");
            let _ = run_command_with_timeout(
                &mut ffmpeg_command(&abs, &png, true),
                THUMB_TIMEOUT,
            );
            if !png.is_file() {
                let _ = run_command_with_timeout(
                    &mut ffmpeg_command(&abs, &png, false),
                    THUMB_TIMEOUT,
                );
            }
            if png.is_file() {
                decode_bounded_png(&png)
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
pub mod test_helpers {
    fn be32(value: u32) -> [u8; 4] {
        value.to_be_bytes()
    }

    pub fn box_bytes(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let size = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(size as usize);
        out.extend_from_slice(&be32(size));
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }

    pub fn mp4_fixture() -> Vec<u8> {
        let mut mvhd_payload = vec![0u8; 24];
        mvhd_payload[0] = 0;
        mvhd_payload[12..16].copy_from_slice(&be32(1000));
        mvhd_payload[16..20].copy_from_slice(&be32(83_000));
        let mvhd = box_bytes(b"mvhd", &mvhd_payload);

        let mut tkhd_payload = vec![0u8; 84];
        tkhd_payload[0] = 0;
        tkhd_payload[76..80].copy_from_slice(&be32(1920 << 16));
        tkhd_payload[80..84].copy_from_slice(&be32(1080 << 16));
        let tkhd = box_bytes(b"tkhd", &tkhd_payload);

        let mut stsd_payload = vec![0u8; 16];
        stsd_payload[4..8].copy_from_slice(&be32(1));
        stsd_payload[8..12].copy_from_slice(&be32(100));
        stsd_payload[12..16].copy_from_slice(b"avc1");
        let stsd = box_bytes(b"stsd", &stsd_payload);
        let stbl = box_bytes(b"stbl", &stsd);
        let minf = box_bytes(b"minf", &stbl);
        let mdia = box_bytes(b"mdia", &minf);
        let mut trak_payload = tkhd;
        trak_payload.extend_from_slice(&mdia);
        let trak = box_bytes(b"trak", &trak_payload);

        let mut moov_payload = mvhd;
        moov_payload.extend_from_slice(&trak);
        let moov = box_bytes(b"moov", &moov_payload);
        let ftyp = box_bytes(b"ftyp", b"isom\x00\x00\x02\x00isom");
        let mut file = ftyp;
        file.extend_from_slice(&moov);
        file
    }

    pub fn heic_fixture() -> Vec<u8> {
        let mut ispe_payload = vec![0u8; 12];
        ispe_payload[4..8].copy_from_slice(&be32(4032));
        ispe_payload[8..12].copy_from_slice(&be32(3024));
        let ispe = box_bytes(b"ispe", &ispe_payload);
        let ipco = box_bytes(b"ipco", &ispe);
        let iprp = box_bytes(b"iprp", &ipco);
        let mut meta_payload = vec![0u8; 4];
        meta_payload.extend_from_slice(&iprp);
        let meta = box_bytes(b"meta", &meta_payload);
        let ftyp = box_bytes(b"ftyp", b"heic\x00\x00\x00\x00mif1heic");
        let mut file = ftyp;
        file.extend_from_slice(&meta);
        file
    }
}

#[cfg(test)]
mod tests {
    use super::test_helpers::{box_bytes, heic_fixture, mp4_fixture};
    use super::*;
    use std::io::Cursor;

    fn be32(value: u32) -> [u8; 4] {
        value.to_be_bytes()
    }

    #[test]
    fn render_svg_bytes_renders_minimal_svg() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="#ff0000"/></svg>"##;
        let (width, height, orig_width, orig_height, rgba) =
            render_svg_bytes(svg, MAX_MEDIA_THUMB_DIM).unwrap();
        assert_eq!((width, height), (200, 100));
        assert_eq!((orig_width, orig_height), (200, 100));
        assert_eq!(rgba.len(), width * height * 4);
        assert!(rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0));
        let center = (50 * width + 100) * 4;
        assert_eq!(rgba[center], 255);
        assert_eq!(rgba[center + 3], 255);
    }

    #[test]
    fn render_svg_bytes_downscales_oversized_svg() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="4000" height="2000"><rect width="4000" height="2000" fill="#00ff00"/></svg>"##;
        let (width, height, orig_width, orig_height, rgba) =
            render_svg_bytes(svg, MAX_MEDIA_THUMB_DIM).unwrap();
        assert!(width <= MAX_MEDIA_THUMB_DIM as usize);
        assert!(height <= MAX_MEDIA_THUMB_DIM as usize);
        assert_eq!((width, height), (1600, 800));
        assert_eq!((orig_width, orig_height), (4000, 2000));
        assert_eq!(rgba.len(), width * height * 4);
    }

    #[test]
    fn render_svg_bytes_rejects_invalid_xml() {
        assert!(render_svg_bytes(b"<svg><rect", 1600).is_err());
        assert!(render_svg_bytes(b"", 1600).is_err());
    }

    #[test]
    fn parse_isobmff_meta_extracts_mp4_video_fields() {
        let file = mp4_fixture();
        let mut reader = Cursor::new(file.as_slice());
        let meta =
            parse_isobmff_meta(&mut reader, "MP4 视频", file.len() as u64);
        assert_eq!(meta.kind_label, "MP4 视频");
        assert_eq!(meta.width, Some(1920));
        assert_eq!(meta.height, Some(1080));
        assert_eq!(meta.duration_secs, Some(83.0));
        assert_eq!(meta.codec.as_deref(), Some("H.264"));
        assert_eq!(meta.file_size, file.len() as u64);
    }

    #[test]
    fn parse_isobmff_meta_extracts_heic_dimensions() {
        let file = heic_fixture();
        let mut reader = Cursor::new(file.as_slice());
        let meta =
            parse_isobmff_meta(&mut reader, "HEIC 图片", file.len() as u64);
        assert_eq!(meta.kind_label, "HEIC 图片");
        assert_eq!(meta.width, Some(4032));
        assert_eq!(meta.height, Some(3024));
        assert_eq!(meta.duration_secs, None);
        assert_eq!(meta.codec, None);
    }

    #[test]
    fn parse_isobmff_meta_handles_corrupt_and_extreme_boxes() {
        let cases: Vec<Vec<u8>> = vec![
            Vec::new(),
            vec![0, 0, 0],
            be32(4).iter().chain(b"moov").copied().collect(),
            be32(0).iter().chain(b"moov").copied().collect(),
            be32(u32::MAX).iter().chain(b"moov").copied().collect(),
            be32(1)
                .iter()
                .chain(b"moov")
                .copied()
                .chain([0u8; 4])
                .collect(),
            be32(1)
                .iter()
                .chain(b"moov")
                .copied()
                .chain(u64::MAX.to_be_bytes())
                .collect(),
        ];
        for case in cases {
            let mut reader = Cursor::new(case.as_slice());
            let meta = parse_isobmff_meta(
                &mut reader,
                "MP4 视频",
                case.len() as u64,
            );
            assert_eq!(meta.kind_label, "MP4 视频");
            assert_eq!(meta.width, None);
            assert_eq!(meta.height, None);
        }
    }

    #[test]
    fn parse_isobmff_meta_accepts_zero_size_and_64bit_sizes() {
        let mut payload = vec![0u8; 20];
        payload[12..16].copy_from_slice(&be32(1000));
        payload[16..20].copy_from_slice(&be32(5000));
        let mut file = Vec::new();
        file.extend_from_slice(&be32(1));
        file.extend_from_slice(b"moov");
        let inner = box_bytes(b"mvhd", &payload);
        file.extend_from_slice(&(16u64 + inner.len() as u64).to_be_bytes());
        file.extend_from_slice(&inner);
        let mut reader = Cursor::new(file.as_slice());
        let meta = parse_isobmff_meta(&mut reader, "MP4 视频", file.len() as u64);
        assert_eq!(meta.duration_secs, Some(5.0));

        let mut zero_file = be32(0).to_vec();
        zero_file.extend_from_slice(b"free");
        zero_file.extend_from_slice(&[0u8; 16]);
        let mut reader = Cursor::new(zero_file.as_slice());
        let meta = parse_isobmff_meta(
            &mut reader,
            "MP4 视频",
            zero_file.len() as u64,
        );
        assert_eq!(meta.width, None);
    }

    #[test]
    fn format_duration_covers_seconds_minutes_hours_zero_and_nan() {
        assert_eq!(format_duration(0.0), "00:00");
        assert_eq!(format_duration(5.0), "00:05");
        assert_eq!(format_duration(83.0), "01:23");
        assert_eq!(format_duration(3725.0), "1:02:05");
        assert_eq!(format_duration(f64::NAN), "00:00");
        assert_eq!(format_duration(-12.0), "00:00");
        assert_eq!(format_duration(f64::INFINITY), "00:00");
    }

    #[test]
    fn media_detection_and_svg_extension_are_case_insensitive() {
        assert!(is_svg(Path::new("icon.SVG")));
        assert!(!is_svg(Path::new("icon.png")));
        assert_eq!(
            detect_media_kind(Path::new("photo.HEIC")),
            Some(MediaKind::Heic)
        );
        assert_eq!(
            detect_media_kind(Path::new("clip.MP4")),
            Some(MediaKind::Video)
        );
        assert_eq!(detect_media_kind(Path::new("notes.txt")), None);
    }
}
