use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use image::ImageDecoder;

use crate::archive;
use crate::fs_util::{self, Entry, Kind};
use crate::markdown::{MarkdownDoc, parse_markdown};
use crate::media::{self, MediaMeta};
use crate::office::{
    self, OfficeDocument, OfficeKind, OfficeSlides, OfficeSpreadsheet,
};
use crate::pdf::{self, PdfPageData};

const MAX_TEXT: u64 = 512 * 1024;
const MAX_IMAGE: u64 = 32 * 1024 * 1024;
const MAX_LINE_LEN: usize = 4096;
const MAX_LINES: usize = 10_000;
pub const MAX_DIR_SCAN: usize = 1000;
pub const MAX_DIR_PREVIEW_ITEMS: usize = 200;
const MAX_IMAGE_DIM: u32 = 1600;
pub const PREVIEW_CACHE_CAPACITY: usize = 24;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirPreviewItem {
    pub name: String,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedImage {
    pub width: usize,
    pub height: usize,
    pub orig_width: u32,
    pub orig_height: u32,
    pub rgba: Vec<u8>,
}

pub enum PreviewData {
    Dir {
        total: usize,
        entries: Vec<DirPreviewItem>,
        truncated: bool,
    },
    Archive {
        format: &'static str,
        total: usize,
        entries: Vec<DirPreviewItem>,
        truncated: bool,
    },
    Text {
        content: String,
        language: &'static str,
        encoding: &'static str,
    },
    Markdown {
        doc: MarkdownDoc,
        raw: String,
        encoding: &'static str,
    },
    Document(OfficeDocument),
    Spreadsheet(OfficeSpreadsheet),
    Slides(OfficeSlides),
    Image {
        width: usize,
        height: usize,
        orig_width: u32,
        orig_height: u32,
        rgba: Vec<u8>,
    },
    Media {
        meta: MediaMeta,
        thumbnail: Option<DecodedImage>,
    },
    Pdf(PdfPageData),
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
        total: usize,
        entries: Vec<DirPreviewItem>,
        truncated: bool,
    },
    Archive {
        format: &'static str,
        total: usize,
        entries: Vec<DirPreviewItem>,
        truncated: bool,
    },
    Text {
        content: String,
        language: &'static str,
        encoding: &'static str,
    },
    Markdown {
        doc: MarkdownDoc,
        raw: String,
        encoding: &'static str,
    },
    Document(OfficeDocument),
    Spreadsheet(OfficeSpreadsheet),
    Slides(OfficeSlides),
    Image {
        texture: egui::TextureHandle,
        orig_width: u32,
        orig_height: u32,
    },
    Media {
        meta: MediaMeta,
        thumbnail: Option<egui::TextureHandle>,
    },
    Pdf {
        page_index: usize,
        total_pages: usize,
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
            PreviewData::Dir {
                total,
                entries,
                truncated,
            } => Preview::Dir {
                total,
                entries,
                truncated,
            },
            PreviewData::Archive {
                format,
                total,
                entries,
                truncated,
            } => Preview::Archive {
                format,
                total,
                entries,
                truncated,
            },
            PreviewData::Text {
                content,
                language,
                encoding,
            } => Preview::Text {
                content,
                language,
                encoding,
            },
            PreviewData::Markdown { doc, raw, encoding } => {
                Preview::Markdown { doc, raw, encoding }
            }
            PreviewData::Document(doc) => Preview::Document(doc),
            PreviewData::Spreadsheet(book) => Preview::Spreadsheet(book),
            PreviewData::Slides(deck) => Preview::Slides(deck),
            PreviewData::Image {
                width,
                height,
                orig_width,
                orig_height,
                rgba,
            } => {
                let color_image =
                    egui::ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                let texture = ctx.load_texture(
                    format!("preview:{}", path.display()),
                    color_image,
                    egui::TextureOptions::LINEAR,
                );
                Preview::Image {
                    texture,
                    orig_width,
                    orig_height,
                }
            }
            PreviewData::Media { meta, thumbnail } => {
                let thumbnail = thumbnail.map(|image| {
                    let color_image = egui::ColorImage::from_rgba_unmultiplied(
                        [image.width, image.height],
                        &image.rgba,
                    );
                    ctx.load_texture(
                        format!("preview-media:{}", path.display()),
                        color_image,
                        egui::TextureOptions::LINEAR,
                    )
                });
                Preview::Media { meta, thumbnail }
            }
            PreviewData::Pdf(pdf) => {
                let color_image = egui::ColorImage::from_rgba_unmultiplied(
                    [pdf.width, pdf.height],
                    &pdf.rgba,
                );
                let texture = ctx.load_texture(
                    format!(
                        "preview-pdf:{}:{}",
                        path.display(),
                        pdf.page_index
                    ),
                    color_image,
                    egui::TextureOptions::LINEAR,
                );
                Preview::Pdf {
                    page_index: pdf.page_index,
                    total_pages: pdf.total_pages,
                    texture,
                }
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
    fn preview(&self, entry: &Entry, show_hidden: bool) -> Option<PreviewData>;

    fn preview_page(
        &self,
        entry: &Entry,
        show_hidden: bool,
        page: usize,
    ) -> Option<PreviewData> {
        let _ = page;
        self.preview(entry, show_hidden)
    }
}

pub struct DirPreviewer;

impl Previewer for DirPreviewer {
    fn preview(&self, entry: &Entry, show_hidden: bool) -> Option<PreviewData> {
        if !entry.is_dir() {
            return None;
        }
        let items = match std::fs::read_dir(&entry.path) {
            Ok(items) => items,
            Err(err) => {
                return Some(PreviewData::Error(format!(
                    "无法读取目录: {err}"
                )));
            }
        };
        let mut total = 0usize;
        let mut entries = Vec::new();
        let mut truncated = false;
        for item in items {
            let Ok(item) = item else { continue };
            let name = item.file_name().to_string_lossy().into_owned();
            let meta = item.metadata().ok();
            if !show_hidden && fs_util::is_hidden(&name, meta.as_ref()) {
                continue;
            }
            if total >= MAX_DIR_SCAN {
                truncated = true;
                break;
            }
            total += 1;
            let kind = classify_kind(&item.path(), meta.as_ref());
            entries.push(DirPreviewItem { name, kind });
        }
        entries.sort_by_cached_key(|item| {
            (item.kind != Kind::Dir, item.name.to_lowercase())
        });
        if entries.len() > MAX_DIR_PREVIEW_ITEMS {
            entries.truncate(MAX_DIR_PREVIEW_ITEMS);
            truncated = true;
        }
        Some(PreviewData::Dir {
            total,
            entries,
            truncated,
        })
    }
}

pub struct ArchivePreviewer;

impl Previewer for ArchivePreviewer {
    fn preview(&self, entry: &Entry, show_hidden: bool) -> Option<PreviewData> {
        if entry.kind != Kind::File {
            return None;
        }
        let kind = archive::detect_archive_kind(&entry.path)?;
        let listed = match archive::list_archive_dir(&entry.path, "", show_hidden) {
            Ok(entries) => entries,
            Err(err) => {
                return Some(PreviewData::Error(format!(
                    "无法读取压缩包: {err}"
                )));
            }
        };
        let mut truncated = listed.len() > MAX_DIR_SCAN;
        let total = listed.len().min(MAX_DIR_SCAN);
        if listed.len() > MAX_DIR_PREVIEW_ITEMS {
            truncated = true;
        }
        let entries = listed
            .into_iter()
            .take(MAX_DIR_PREVIEW_ITEMS)
            .map(|entry| DirPreviewItem {
                name: entry.name,
                kind: entry.kind,
            })
            .collect();
        Some(PreviewData::Archive {
            format: kind.label(),
            total,
            entries,
            truncated,
        })
    }
}

pub fn preview_archive_entry(
    archive_path: &Path,
    entry: &Entry,
    show_hidden: bool,
    page: usize,
) -> PreviewData {
    let inner = entry.path.to_string_lossy().replace('\\', "/");
    if entry.is_dir() {
        return match archive::preview_archive_dir(
            archive_path,
            &inner,
            show_hidden,
        ) {
            Ok(children) => {
                let total = children.len();
                let truncated = total > MAX_DIR_PREVIEW_ITEMS;
                let entries = children
                    .into_iter()
                    .take(MAX_DIR_PREVIEW_ITEMS)
                    .map(|child| DirPreviewItem {
                        name: child.name,
                        kind: child.kind,
                    })
                    .collect();
                PreviewData::Dir {
                    total,
                    entries,
                    truncated,
                }
            }
            Err(err) => PreviewData::Error(format!("无法读取压缩包目录: {err}")),
        };
    }
    if is_image(&entry.path) {
        return match archive::read_archive_file_bounded(
            archive_path,
            &inner,
            MAX_IMAGE,
        ) {
            Ok(archive::BoundedRead::Bytes(bytes)) => match load_image_bytes(&bytes) {
                Ok((width, height, orig_width, orig_height, rgba)) => {
                    PreviewData::Image {
                        width,
                        height,
                        orig_width,
                        orig_height,
                        rgba,
                    }
                }
                Err(err) => PreviewData::Error(format!("图片加载失败: {err}")),
            },
            Ok(archive::BoundedRead::TooLarge(size)) => PreviewData::TooLarge {
                size,
                reason: "文件过大",
            },
            Err(err) => PreviewData::Error(err.to_string()),
        };
    }
    if media::is_svg(&entry.path) {
        return match archive::read_archive_file_bounded(
            archive_path,
            &inner,
            media::MAX_SVG_BYTES,
        ) {
            Ok(archive::BoundedRead::Bytes(bytes)) => load_svg_bytes(&bytes),
            Ok(archive::BoundedRead::TooLarge(size)) => PreviewData::TooLarge {
                size,
                reason: "文件过大",
            },
            Err(err) => PreviewData::Error(err.to_string()),
        };
    }
    if let Some(kind) = media::detect_media_kind(&entry.path) {
        return match archive::read_archive_file_bounded(
            archive_path,
            &inner,
            MAX_IMAGE,
        ) {
            Ok(archive::BoundedRead::Bytes(bytes)) => PreviewData::Media {
                meta: media::inspect_media_bytes(&bytes, &entry.path, kind),
                thumbnail: None,
            },
            Ok(archive::BoundedRead::TooLarge(size)) => PreviewData::TooLarge {
                size,
                reason: "文件过大",
            },
            Err(err) => PreviewData::Error(err.to_string()),
        };
    }
    if is_markdown(&entry.path) {
        return match archive::read_archive_file_bounded(
            archive_path,
            &inner,
            MAX_TEXT,
        ) {
            Ok(archive::BoundedRead::Bytes(bytes)) => {
                preview_markdown_bytes(&bytes, entry.size)
            }
            Ok(archive::BoundedRead::TooLarge(size)) => PreviewData::TooLarge {
                size,
                reason: "文件过大",
            },
            Err(err) => PreviewData::Error(err.to_string()),
        };
    }
    if pdf::is_pdf(&entry.path) {
        return match archive::read_archive_file_bounded(
            archive_path,
            &inner,
            pdf::MAX_PDF_BYTES,
        ) {
            Ok(archive::BoundedRead::Bytes(bytes)) => {
                match pdf::render_pdf_page_bytes(
                    &bytes,
                    page,
                    pdf::MAX_PDF_DIM,
                ) {
                    Ok(data) => PreviewData::Pdf(data),
                    Err(err) => PreviewData::Error(err),
                }
            }
            Ok(archive::BoundedRead::TooLarge(size)) => PreviewData::TooLarge {
                size,
                reason: "文件过大",
            },
            Err(err) => PreviewData::Error(err.to_string()),
        };
    }
    if let Some(kind) = office::detect_office_kind(&entry.path) {
        return match archive::read_archive_file_bounded(
            archive_path,
            &inner,
            office::MAX_OFFICE_FILE,
        ) {
            Ok(archive::BoundedRead::Bytes(bytes)) => {
                load_office_bytes(&entry.path, kind, &bytes)
            }
            Ok(archive::BoundedRead::TooLarge(size)) => PreviewData::TooLarge {
                size,
                reason: "文件过大",
            },
            Err(err) => PreviewData::Error(err.to_string()),
        };
    }
    match archive::read_archive_file_bounded(archive_path, &inner, MAX_TEXT) {
        Ok(archive::BoundedRead::Bytes(bytes)) => {
            preview_text_bytes(&entry.path, &bytes, entry.size)
        }
        Ok(archive::BoundedRead::TooLarge(size)) => PreviewData::TooLarge {
            size,
            reason: "文件过大",
        },
        Err(err) => PreviewData::Error(err.to_string()),
    }
}

fn preview_text_bytes(path: &Path, bytes: &[u8], reported_size: u64) -> PreviewData {
    let size = reported_size.max(bytes.len() as u64);
    let Some((content, encoding)) = decode_text_bytes(bytes) else {
        return PreviewData::Binary { size };
    };
    if exceeds_layout_limits(&content) {
        return PreviewData::TooLarge {
            size: reported_size.max(content.len() as u64),
            reason: "单行过长或行数过多",
        };
    }
    PreviewData::Text {
        content,
        language: language_for(path),
        encoding,
    }
}

fn preview_markdown_bytes(
    bytes: &[u8],
    reported_size: u64,
) -> PreviewData {
    let size = reported_size.max(bytes.len() as u64);
    let Some((raw, encoding)) = decode_text_bytes(bytes) else {
        return PreviewData::Binary { size };
    };
    if exceeds_layout_limits(&raw) {
        return PreviewData::TooLarge {
            size: reported_size.max(raw.len() as u64),
            reason: "单行过长或行数过多",
        };
    }
    let doc = parse_markdown(&raw);
    PreviewData::Markdown { doc, raw, encoding }
}

pub struct MarkdownPreviewer;

impl Previewer for MarkdownPreviewer {
    fn preview(&self, entry: &Entry, _show_hidden: bool) -> Option<PreviewData> {
        if entry.is_dir() || !is_markdown(&entry.path) {
            return None;
        }
        if entry.size > MAX_TEXT {
            return Some(PreviewData::TooLarge {
                size: entry.size,
                reason: "文件过大",
            });
        }
        let file = match std::fs::File::open(&entry.path) {
            Ok(file) => file,
            Err(err) => return Some(PreviewData::Error(err.to_string())),
        };
        let mut bytes = Vec::new();
        if let Err(err) = file.take(MAX_TEXT + 1).read_to_end(&mut bytes) {
            return Some(PreviewData::Error(err.to_string()));
        }
        if bytes.len() as u64 > MAX_TEXT {
            return Some(PreviewData::TooLarge {
                size: entry.size.max(bytes.len() as u64),
                reason: "文件过大",
            });
        }
        Some(preview_markdown_bytes(&bytes, entry.size))
    }
}

pub struct OfficePreviewer;

impl Previewer for OfficePreviewer {
    fn preview(&self, entry: &Entry, _show_hidden: bool) -> Option<PreviewData> {
        if entry.is_dir() {
            return None;
        }
        let kind = office::detect_office_kind(&entry.path)?;
        if entry.size > office::MAX_OFFICE_FILE {
            return Some(PreviewData::TooLarge {
                size: entry.size,
                reason: "文件过大",
            });
        }
        Some(load_office_file(&entry.path, kind, entry.size))
    }
}

fn load_office_file(
    path: &Path,
    kind: OfficeKind,
    reported_size: u64,
) -> PreviewData {
    if kind == OfficeKind::Spreadsheet {
        let actual_size = std::fs::metadata(path)
            .map(|meta| meta.len())
            .unwrap_or(reported_size);
        let size = actual_size.max(reported_size);
        if size > office::MAX_OFFICE_FILE {
            return PreviewData::TooLarge {
                size,
                reason: "文件过大",
            };
        }
        return match office::parse_spreadsheet_path(path) {
            Ok(book) => PreviewData::Spreadsheet(book),
            Err(err) if err.contains("过大") => PreviewData::TooLarge {
                size,
                reason: "文件过大",
            },
            Err(err) => PreviewData::Error(err),
        };
    }
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(err) => return PreviewData::Error(err.to_string()),
    };
    let mut bytes = Vec::new();
    if let Err(err) = file
        .take(office::MAX_OFFICE_FILE + 1)
        .read_to_end(&mut bytes)
    {
        return PreviewData::Error(err.to_string());
    }
    if bytes.len() as u64 > office::MAX_OFFICE_FILE {
        return PreviewData::TooLarge {
            size: reported_size.max(bytes.len() as u64),
            reason: "文件过大",
        };
    }
    load_office_bytes(path, kind, &bytes)
}

fn load_office_bytes(
    path: &Path,
    kind: OfficeKind,
    bytes: &[u8],
) -> PreviewData {
    match kind {
        OfficeKind::Docx => match office::parse_docx(Cursor::new(bytes)) {
            Ok(doc) => PreviewData::Document(doc),
            Err(err) => PreviewData::Error(err),
        },
        OfficeKind::Spreadsheet => {
            let ext = ext(path);
            match office::parse_spreadsheet_bytes(&ext, bytes) {
                Ok(book) => PreviewData::Spreadsheet(book),
                Err(err) => PreviewData::Error(err),
            }
        }
        OfficeKind::Pptx => match office::parse_pptx(Cursor::new(bytes)) {
            Ok(deck) => PreviewData::Slides(deck),
            Err(err) => PreviewData::Error(err),
        },
    }
}

fn is_markdown(path: &Path) -> bool {
    matches!(ext(path).as_str(), "md" | "markdown")
}

fn classify_kind(path: &Path, meta: Option<&std::fs::Metadata>) -> Kind {
    match meta.map(std::fs::Metadata::file_type) {
        Some(ft) if ft.is_symlink() => {
            if std::fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false) {
                Kind::Dir
            } else {
                Kind::Link
            }
        }
        Some(ft) if ft.is_dir() => Kind::Dir,
        _ => Kind::File,
    }
}

pub struct ImagePreviewer;

impl Previewer for ImagePreviewer {
    fn preview(&self, entry: &Entry, _show_hidden: bool) -> Option<PreviewData> {
        if entry.is_dir() || !is_image(&entry.path) {
            return None;
        }
        if entry.size > MAX_IMAGE {
            return Some(PreviewData::TooLarge {
                size: entry.size,
                reason: "文件过大",
            });
        }
        let data = match load_image(&entry.path) {
            Ok((width, height, orig_width, orig_height, rgba)) => {
                PreviewData::Image {
                    width,
                    height,
                    orig_width,
                    orig_height,
                    rgba,
                }
            }
            Err(err) => PreviewData::Error(format!("图片加载失败: {err}")),
        };
        Some(data)
    }
}

fn load_image(
    path: &Path,
) -> Result<(usize, usize, u32, u32, Vec<u8>), String> {
    let reader = image::ImageReader::open(path)
        .map_err(|err| err.to_string())?
        .with_guessed_format()
        .map_err(|err| err.to_string())?;
    let decoder = reader.into_decoder().map_err(|err| err.to_string())?;
    finish_decoded_image(decoder)
}

pub(crate) fn load_image_bytes(
    bytes: &[u8],
) -> Result<(usize, usize, u32, u32, Vec<u8>), String> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| err.to_string())?;
    let decoder = reader.into_decoder().map_err(|err| err.to_string())?;
    finish_decoded_image(decoder)
}

fn finish_decoded_image(
    mut decoder: impl ImageDecoder,
) -> Result<(usize, usize, u32, u32, Vec<u8>), String> {
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(decoder)
        .map_err(|err| err.to_string())?;
    img.apply_orientation(orientation);
    let orig_width = img.width();
    let orig_height = img.height();
    let img = if orig_width > MAX_IMAGE_DIM || orig_height > MAX_IMAGE_DIM {
        img.thumbnail(MAX_IMAGE_DIM, MAX_IMAGE_DIM)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    Ok((
        width as usize,
        height as usize,
        orig_width,
        orig_height,
        rgba.into_raw(),
    ))
}

pub struct SvgPreviewer;

impl Previewer for SvgPreviewer {
    fn preview(&self, entry: &Entry, _show_hidden: bool) -> Option<PreviewData> {
        if entry.is_dir() || !media::is_svg(&entry.path) {
            return None;
        }
        if entry.size > media::MAX_SVG_BYTES {
            return Some(PreviewData::TooLarge {
                size: entry.size,
                reason: "文件过大",
            });
        }
        let file = match std::fs::File::open(&entry.path) {
            Ok(file) => file,
            Err(err) => return Some(PreviewData::Error(err.to_string())),
        };
        let mut bytes = Vec::new();
        if let Err(err) = file
            .take(media::MAX_SVG_BYTES + 1)
            .read_to_end(&mut bytes)
        {
            return Some(PreviewData::Error(err.to_string()));
        }
        if bytes.len() as u64 > media::MAX_SVG_BYTES {
            return Some(PreviewData::TooLarge {
                size: entry.size.max(bytes.len() as u64),
                reason: "文件过大",
            });
        }
        Some(load_svg_bytes(&bytes))
    }
}

fn load_svg_bytes(bytes: &[u8]) -> PreviewData {
    match media::render_svg_bytes(bytes, MAX_IMAGE_DIM) {
        Ok((width, height, orig_width, orig_height, rgba)) => {
            PreviewData::Image {
                width,
                height,
                orig_width,
                orig_height,
                rgba,
            }
        }
        Err(err) => PreviewData::Error(format!("SVG 渲染失败: {err}")),
    }
}

pub struct PdfPreviewer;

impl Previewer for PdfPreviewer {
    fn preview(&self, entry: &Entry, show_hidden: bool) -> Option<PreviewData> {
        self.preview_page(entry, show_hidden, 0)
    }

    fn preview_page(
        &self,
        entry: &Entry,
        _show_hidden: bool,
        page: usize,
    ) -> Option<PreviewData> {
        if entry.is_dir() || !pdf::is_pdf(&entry.path) {
            return None;
        }
        if entry.size > pdf::MAX_PDF_BYTES {
            return Some(PreviewData::TooLarge {
                size: entry.size,
                reason: "文件过大",
            });
        }
        Some(load_pdf_file(&entry.path, page, entry.size))
    }
}

fn load_pdf_file(path: &Path, page: usize, reported_size: u64) -> PreviewData {
    match pdf::render_pdf_page_file(path, page, reported_size) {
        Ok(data) => PreviewData::Pdf(data),
        Err(pdf::PdfLoadError::TooLarge(size)) => PreviewData::TooLarge {
            size,
            reason: "文件过大",
        },
        Err(pdf::PdfLoadError::Error(message)) => PreviewData::Error(message),
    }
}

pub struct MediaPreviewer;

impl Previewer for MediaPreviewer {
    fn preview(&self, entry: &Entry, _show_hidden: bool) -> Option<PreviewData> {
        if entry.is_dir() {
            return None;
        }
        let kind = media::detect_media_kind(&entry.path)?;
        let meta = media::inspect_media_file(&entry.path, kind);
        let thumbnail = media::extract_media_thumbnail(&entry.path, kind);
        Some(PreviewData::Media { meta, thumbnail })
    }
}

pub struct TextPreviewer;

impl Previewer for TextPreviewer {
    fn preview(&self, entry: &Entry, _show_hidden: bool) -> Option<PreviewData> {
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
            Box::new(ArchivePreviewer),
            Box::new(ImagePreviewer),
            Box::new(SvgPreviewer),
            Box::new(MediaPreviewer),
            Box::new(MarkdownPreviewer),
            Box::new(OfficePreviewer),
            Box::new(PdfPreviewer),
            Box::new(TextPreviewer),
        ])
    }

    pub fn new(previewers: Vec<Box<dyn Previewer>>) -> Self {
        Self { previewers }
    }

    #[cfg(test)]
    pub fn preview(&self, entry: &Entry, show_hidden: bool) -> Option<PreviewData> {
        self.preview_page(entry, show_hidden, 0)
    }

    pub fn preview_page(
        &self,
        entry: &Entry,
        show_hidden: bool,
        page: usize,
    ) -> Option<PreviewData> {
        self.previewers
            .iter()
            .find_map(|previewer| previewer.preview_page(entry, show_hidden, page))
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
    preview_text_bytes(path, &bytes, size)
}

fn decode_text_bytes(bytes: &[u8]) -> Option<(String, &'static str)> {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let text = encoding_rs::UTF_16LE
            .decode_without_bom_handling_and_without_replacement(rest)?;
        return Some((text.into_owned(), "UTF-16LE"));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let text = encoding_rs::UTF_16BE
            .decode_without_bom_handling_and_without_replacement(rest)?;
        return Some((text.into_owned(), "UTF-16BE"));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF])
        && let Ok(text) = std::str::from_utf8(rest)
    {
        return Some((text.to_owned(), "UTF-8"));
    }
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return None;
    }
    if let Ok(text) = std::str::from_utf8(bytes)
        && has_safe_control_ratio(text)
    {
        return Some((text.to_owned(), "UTF-8"));
    }
    let text = encoding_rs::GB18030
        .decode_without_bom_handling_and_without_replacement(bytes)?;
    if text.contains('\0') || !has_safe_control_ratio(&text) {
        return None;
    }
    Some((text.into_owned(), "GB18030"))
}

fn has_safe_control_ratio(text: &str) -> bool {
    let total = text.chars().count();
    if total == 0 {
        return true;
    }
    let abnormal = text
        .chars()
        .filter(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\x0c'))
        .count();
    abnormal * 100 < total * 2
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
    pub show_hidden: bool,
    pub archive: Option<PathBuf>,
    pub page: usize,
}

impl PreviewKey {
    pub fn from_entry(entry: &Entry, show_hidden: bool) -> Self {
        Self {
            path: entry.path.clone(),
            size: entry.size,
            modified: entry.modified,
            show_hidden,
            archive: None,
            page: 0,
        }
    }

    pub fn with_archive(mut self, archive: Option<&Path>) -> Self {
        self.archive = archive.map(Path::to_path_buf);
        self
    }

    pub fn with_page(mut self, page: usize) -> Self {
        self.page = page;
        self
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
        self.entries.retain(|(key, _)| {
            key.path.parent() != Some(dir)
                && key.archive.as_deref().and_then(Path::parent) != Some(dir)
        });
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
        match pipeline.preview(&entry, false) {
            Some(PreviewData::Text {
                content,
                language,
                encoding,
            }) => {
                assert_eq!(content, "fn main() {}\n");
                assert_eq!(language, "rs");
                assert_eq!(encoding, "UTF-8");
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
        match pipeline.preview(&entry, false) {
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
        match pipeline.preview(&entry, false) {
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
        match pipeline.preview(&entry, false) {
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
        match pipeline.preview(&dir_entry(&sub), false) {
            Some(PreviewData::Dir {
                total,
                entries,
                truncated,
            }) => {
                assert_eq!(total, 2);
                assert_eq!(entries.len(), 2);
                assert!(!truncated);
            }
            _ => panic!("expected directory preview"),
        }

        let missing = tmp.path().join("missing");
        match pipeline.preview(&dir_entry(&missing), false) {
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
            show_hidden: false,
            archive: None,
            page: 0,
        };
        let key_b = PreviewKey {
            path: PathBuf::from("/tmp/b.txt"),
            size: 1,
            modified: None,
            show_hidden: false,
            archive: None,
            page: 0,
        };
        let key_c = PreviewKey {
            path: PathBuf::from("/tmp/c.txt"),
            size: 1,
            modified: None,
            show_hidden: false,
            archive: None,
            page: 0,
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
            show_hidden: false,
            archive: None,
            page: 0,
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
            show_hidden: false,
            archive: None,
            page: 0,
        };
        let key_b = PreviewKey {
            path: dir.join("b.txt"),
            size: 1,
            modified: None,
            show_hidden: false,
            archive: None,
            page: 0,
        };
        let key_other = PreviewKey {
            path: PathBuf::from("/tmp/other/c.txt"),
            size: 1,
            modified: None,
            show_hidden: false,
            archive: None,
            page: 0,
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

    #[test]
    fn cache_key_distinguishes_show_hidden() {
        let entry = Entry {
            name: "dir".to_owned(),
            path: PathBuf::from("/tmp/dir"),
            kind: Kind::Dir,
            size: 0,
            modified: None,
            hidden: false,
        };
        let hidden_off = PreviewKey::from_entry(&entry, false);
        let hidden_on = PreviewKey::from_entry(&entry, true);
        assert_ne!(hidden_off, hidden_on);
    }

    #[test]
    fn dir_previewer_sorts_dirs_first_and_respects_hidden() {
        let tmp = TempDir::new();
        fs::create_dir_all(tmp.path().join("zeta_dir")).unwrap();
        fs::create_dir_all(tmp.path().join("alpha_dir")).unwrap();
        fs::write(tmp.path().join("b.txt"), b"b").unwrap();
        fs::write(tmp.path().join("A.txt"), b"a").unwrap();
        fs::write(tmp.path().join(".secret"), b"s").unwrap();
        let previewer = DirPreviewer;
        let entry = dir_entry(tmp.path());

        match previewer.preview(&entry, false) {
            Some(PreviewData::Dir {
                total,
                entries,
                truncated,
            }) => {
                assert_eq!(total, 4);
                assert!(!truncated);
                let names: Vec<&str> =
                    entries.iter().map(|item| item.name.as_str()).collect();
                assert_eq!(
                    names,
                    vec!["alpha_dir", "zeta_dir", "A.txt", "b.txt"]
                );
                assert_eq!(entries[0].kind, Kind::Dir);
                assert_eq!(entries[2].kind, Kind::File);
            }
            _ => panic!("expected directory preview"),
        }

        match previewer.preview(&entry, true) {
            Some(PreviewData::Dir { total, entries, .. }) => {
                assert_eq!(total, 5);
                assert!(
                    entries.iter().any(|item| item.name == ".secret"),
                    "hidden entry should be listed when show_hidden is true"
                );
            }
            _ => panic!("expected directory preview"),
        }
    }

    #[test]
    fn dir_previewer_marks_truncated_beyond_preview_limit() {
        let tmp = TempDir::new();
        for i in 0..(MAX_DIR_PREVIEW_ITEMS + 5) {
            fs::write(tmp.path().join(format!("f{i:03}.txt")), b"x").unwrap();
        }
        let previewer = DirPreviewer;
        match previewer.preview(&dir_entry(tmp.path()), false) {
            Some(PreviewData::Dir {
                total,
                entries,
                truncated,
            }) => {
                assert_eq!(total, MAX_DIR_PREVIEW_ITEMS + 5);
                assert_eq!(entries.len(), MAX_DIR_PREVIEW_ITEMS);
                assert!(truncated);
            }
            _ => panic!("expected directory preview"),
        }
    }

    #[test]
    fn dir_previewer_stops_scanning_at_scan_limit() {
        let tmp = TempDir::new();
        for i in 0..(MAX_DIR_SCAN + 3) {
            fs::write(tmp.path().join(format!("f{i:04}.txt")), b"x").unwrap();
        }
        let previewer = DirPreviewer;
        match previewer.preview(&dir_entry(tmp.path()), false) {
            Some(PreviewData::Dir {
                total,
                entries,
                truncated,
            }) => {
                assert_eq!(total, MAX_DIR_SCAN);
                assert_eq!(entries.len(), MAX_DIR_PREVIEW_ITEMS);
                assert!(truncated);
            }
            _ => panic!("expected directory preview"),
        }
    }

    #[test]
    fn decode_text_bytes_detects_utf8_bom_and_binary() {
        let (text, encoding) = decode_text_bytes(b"hello").unwrap();
        assert_eq!(text, "hello");
        assert_eq!(encoding, "UTF-8");

        let (text, encoding) =
            decode_text_bytes(b"\xEF\xBB\xBFhello").unwrap();
        assert_eq!(text, "hello");
        assert_eq!(encoding, "UTF-8");

        assert!(decode_text_bytes(&[0, 1, 2, 3]).is_none());
        assert!(decode_text_bytes(&[0x01, 0x02, 0x03]).is_none());
    }

    #[test]
    fn decode_text_bytes_detects_gbk_chinese() {
        let bytes = [0xC4, 0xE3, 0xBA, 0xC3];
        let (text, encoding) = decode_text_bytes(&bytes).unwrap();
        assert_eq!(text, "你好");
        assert_eq!(encoding, "GB18030");
    }

    #[test]
    fn decode_text_bytes_detects_utf16_bom_chinese() {
        let le = [0xFF, 0xFE, 0x60, 0x4F, 0x7D, 0x59];
        let (text, encoding) = decode_text_bytes(&le).unwrap();
        assert_eq!(text, "你好");
        assert_eq!(encoding, "UTF-16LE");

        let be = [0xFE, 0xFF, 0x4F, 0x60, 0x59, 0x7D];
        let (text, encoding) = decode_text_bytes(&be).unwrap();
        assert_eq!(text, "你好");
        assert_eq!(encoding, "UTF-16BE");
    }

    #[test]
    fn image_previewer_downscales_large_image_and_records_original_size() {
        let tmp = TempDir::new();
        let path = tmp.path().join("big.png");
        let img = image::RgbaImage::from_pixel(
            2000,
            1000,
            image::Rgba([10, 20, 30, 255]),
        );
        img.save(&path).unwrap();
        let previewer = ImagePreviewer;
        match previewer.preview(&file_entry(&path), false) {
            Some(PreviewData::Image {
                width,
                height,
                orig_width,
                orig_height,
                rgba,
            }) => {
                assert_eq!(orig_width, 2000);
                assert_eq!(orig_height, 1000);
                assert!(width <= MAX_IMAGE_DIM as usize);
                assert!(height <= MAX_IMAGE_DIM as usize);
                assert_eq!(rgba.len(), width * height * 4);
            }
            _ => panic!("expected image preview"),
        }
    }

    fn inner_entry(name: &str, inner: &str, kind: Kind) -> Entry {
        Entry {
            name: name.to_owned(),
            path: PathBuf::from(inner),
            kind,
            size: 0,
            modified: None,
            hidden: false,
        }
    }

    #[test]
    fn archive_previewer_previews_zip_and_tar_gz() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("bundle.zip");
        crate::archive::test_helpers::write_zip(
            &zip_path,
            &[("a.txt", b"a"), ("dir/b.txt", b"b")],
        );
        let pipeline = PreviewPipeline::default_pipeline();
        match pipeline.preview(&file_entry(&zip_path), false) {
            Some(PreviewData::Archive {
                format,
                total,
                entries,
                truncated,
            }) => {
                assert_eq!(format, "ZIP");
                assert_eq!(total, 2);
                assert!(!truncated);
                let names: Vec<&str> =
                    entries.iter().map(|item| item.name.as_str()).collect();
                assert_eq!(names, vec!["dir", "a.txt"]);
                assert_eq!(entries[0].kind, Kind::Dir);
            }
            _ => panic!("expected archive preview"),
        }

        let tgz_path = tmp.path().join("bundle.tar.gz");
        crate::archive::test_helpers::write_tar_gz(
            &tgz_path,
            &[("top.txt", b"t"), ("sub/x.txt", b"x")],
        );
        match pipeline.preview(&file_entry(&tgz_path), false) {
            Some(PreviewData::Archive {
                format,
                total,
                entries,
                truncated,
            }) => {
                assert_eq!(format, "TAR.GZ");
                assert_eq!(total, 2);
                assert!(!truncated);
                let names: Vec<&str> =
                    entries.iter().map(|item| item.name.as_str()).collect();
                assert_eq!(names, vec!["sub", "top.txt"]);
            }
            _ => panic!("expected tar.gz archive preview"),
        }
    }

    #[test]
    fn preview_archive_entry_reads_dirs_utf8_gbk_and_binary() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("texts.zip");
        crate::archive::test_helpers::write_zip(
            &zip_path,
            &[
                ("dir/note.txt", "你好 UTF-8".as_bytes()),
                ("dir/gbk.txt", &[0xC4, 0xE3, 0xBA, 0xC3]),
                ("dir/bin.dat", &[0u8, 1, 2, 3]),
            ],
        );
        match preview_archive_entry(
            &zip_path,
            &inner_entry("dir", "dir", Kind::Dir),
            false,
            0,
        ) {
            PreviewData::Dir {
                total,
                entries,
                truncated,
            } => {
                assert_eq!(total, 3);
                assert!(!truncated);
                let names: Vec<&str> =
                    entries.iter().map(|item| item.name.as_str()).collect();
                assert_eq!(names, vec!["bin.dat", "gbk.txt", "note.txt"]);
            }
            _ => panic!("expected inner dir preview"),
        }
        match preview_archive_entry(
            &zip_path,
            &inner_entry("note.txt", "dir/note.txt", Kind::File),
            false,
            0,
        ) {
            PreviewData::Text {
                content,
                language,
                encoding,
            } => {
                assert_eq!(content, "你好 UTF-8");
                assert_eq!(language, "txt");
                assert_eq!(encoding, "UTF-8");
            }
            _ => panic!("expected utf-8 text preview"),
        }
        match preview_archive_entry(
            &zip_path,
            &inner_entry("gbk.txt", "dir/gbk.txt", Kind::File),
            false,
            0,
        ) {
            PreviewData::Text {
                content, encoding, ..
            } => {
                assert_eq!(content, "你好");
                assert_eq!(encoding, "GB18030");
            }
            _ => panic!("expected gbk text preview"),
        }
        match preview_archive_entry(
            &zip_path,
            &inner_entry("bin.dat", "dir/bin.dat", Kind::File),
            false,
            0,
        ) {
            PreviewData::Binary { size } => assert_eq!(size, 4),
            _ => panic!("expected binary preview"),
        }
    }

    #[test]
    fn pipeline_previews_markdown_and_gbk_markdown() {
        let tmp = TempDir::new();
        let utf8_path = tmp.path().join("notes.md");
        fs::write(&utf8_path, "# 标题\n\n正文 **加粗**\n").unwrap();
        let pipeline = PreviewPipeline::default_pipeline();
        match pipeline.preview(&file_entry(&utf8_path), false) {
            Some(PreviewData::Markdown { doc, raw, encoding }) => {
                assert_eq!(encoding, "UTF-8");
                assert!(raw.contains("正文"));
                assert_eq!(
                    doc.blocks[0],
                    crate::markdown::MarkdownBlock::Heading {
                        level: 1,
                        spans: vec![crate::markdown::InlineSpan::Text(
                            "标题".to_owned()
                        )],
                    }
                );
                assert!(matches!(
                    &doc.blocks[1],
                    crate::markdown::MarkdownBlock::Paragraph(spans)
                        if spans.contains(&crate::markdown::InlineSpan::Strong(
                            "加粗".to_owned()
                        ))
                ));
            }
            _ => panic!("expected utf-8 markdown preview"),
        }

        let gbk_path = tmp.path().join("legacy.MARKDOWN");
        let (encoded, _, had_errors) =
            encoding_rs::GBK.encode("# 标题\n\n正文 **加粗**\n");
        assert!(!had_errors);
        fs::write(&gbk_path, encoded.as_ref()).unwrap();
        match pipeline.preview(&file_entry(&gbk_path), false) {
            Some(PreviewData::Markdown { doc, raw, encoding }) => {
                assert_eq!(encoding, "GB18030");
                assert_eq!(raw, "# 标题\n\n正文 **加粗**\n");
                assert_eq!(doc.blocks.len(), 2);
            }
            _ => panic!("expected gbk markdown preview"),
        }
    }

    #[test]
    fn pipeline_previews_office_documents() {
        let tmp = TempDir::new();
        let pipeline = PreviewPipeline::default_pipeline();

        let docx_path = tmp.path().join("report.docx");
        fs::write(&docx_path, crate::office::test_helpers::docx_fixture())
            .unwrap();
        match pipeline.preview(&file_entry(&docx_path), false) {
            Some(PreviewData::Document(doc)) => {
                assert!(!doc.truncated);
                assert_eq!(doc.blocks.len(), 3);
            }
            _ => panic!("expected document preview"),
        }

        let pptx_path = tmp.path().join("deck.pptx");
        fs::write(&pptx_path, crate::office::test_helpers::pptx_fixture())
            .unwrap();
        match pipeline.preview(&file_entry(&pptx_path), false) {
            Some(PreviewData::Slides(deck)) => {
                assert_eq!(deck.total_slides, 3);
                let numbers: Vec<usize> =
                    deck.slides.iter().map(|slide| slide.number).collect();
                assert_eq!(numbers, vec![1, 2, 10]);
            }
            _ => panic!("expected slides preview"),
        }

        let xlsx_path = tmp.path().join("book.xlsx");
        fs::write(&xlsx_path, crate::office::test_helpers::xlsx_fixture())
            .unwrap();
        match pipeline.preview(&file_entry(&xlsx_path), false) {
            Some(PreviewData::Spreadsheet(book)) => {
                assert_eq!(book.sheets.len(), 2);
                assert_eq!(book.sheets[0].name, "Data");
                assert_eq!(book.sheets[0].rows[1][1], "42");
            }
            _ => panic!("expected spreadsheet preview"),
        }
    }

    #[test]
    fn office_previewer_reports_too_large_without_reading() {
        let tmp = TempDir::new();
        let entry = Entry {
            name: "huge.docx".to_owned(),
            path: tmp.path().join("huge.docx"),
            kind: Kind::File,
            size: office::MAX_OFFICE_FILE + 1,
            modified: None,
            hidden: false,
        };
        match OfficePreviewer.preview(&entry, false) {
            Some(PreviewData::TooLarge { size, reason }) => {
                assert_eq!(size, office::MAX_OFFICE_FILE + 1);
                assert_eq!(reason, "文件过大");
            }
            _ => panic!("expected too-large office preview"),
        }
    }

    #[test]
    fn preview_archive_entry_previews_markdown_and_office() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("bundle.zip");
        let docx = crate::office::test_helpers::docx_fixture();
        let pptx = crate::office::test_helpers::pptx_fixture();
        let xlsx = crate::office::test_helpers::xlsx_fixture();
        crate::archive::test_helpers::write_zip(
            &zip_path,
            &[
                ("docs/readme.md", b"# Hi\n\n**bold**"),
                ("docs/report.docx", docx.as_slice()),
                ("docs/deck.pptx", pptx.as_slice()),
                ("docs/book.xlsx", xlsx.as_slice()),
            ],
        );
        match preview_archive_entry(
            &zip_path,
            &inner_entry("readme.md", "docs/readme.md", Kind::File),
            false,
            0,
        ) {
            PreviewData::Markdown { doc, raw, encoding } => {
                assert_eq!(encoding, "UTF-8");
                assert_eq!(raw, "# Hi\n\n**bold**");
                assert_eq!(
                    doc.blocks[0],
                    crate::markdown::MarkdownBlock::Heading {
                        level: 1,
                        spans: vec![crate::markdown::InlineSpan::Text(
                            "Hi".to_owned()
                        )],
                    }
                );
            }
            _ => panic!("expected archive markdown preview"),
        }
        match preview_archive_entry(
            &zip_path,
            &inner_entry("report.docx", "docs/report.docx", Kind::File),
            false,
            0,
        ) {
            PreviewData::Document(doc) => assert_eq!(doc.blocks.len(), 3),
            _ => panic!("expected archive docx preview"),
        }
        match preview_archive_entry(
            &zip_path,
            &inner_entry("deck.pptx", "docs/deck.pptx", Kind::File),
            false,
            0,
        ) {
            PreviewData::Slides(deck) => assert_eq!(deck.total_slides, 3),
            _ => panic!("expected archive pptx preview"),
        }
        match preview_archive_entry(
            &zip_path,
            &inner_entry("book.xlsx", "docs/book.xlsx", Kind::File),
            false,
            0,
        ) {
            PreviewData::Spreadsheet(book) => {
                assert_eq!(book.sheets.len(), 2)
            }
            _ => panic!("expected archive xlsx preview"),
        }
    }

    #[test]
    fn pipeline_previews_svg_mp4_and_heic() {
        let tmp = TempDir::new();
        let pipeline = PreviewPipeline::default_pipeline();

        let svg_path = tmp.path().join("icon.svg");
        fs::write(
            &svg_path,
            br##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="32"><rect width="64" height="32" fill="#0000ff"/></svg>"##,
        )
        .unwrap();
        match pipeline.preview(&file_entry(&svg_path), false) {
            Some(PreviewData::Image {
                width,
                height,
                orig_width,
                orig_height,
                rgba,
            }) => {
                assert_eq!((width, height), (64, 32));
                assert_eq!((orig_width, orig_height), (64, 32));
                assert_eq!(rgba.len(), width * height * 4);
                assert!(rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0));
            }
            _ => panic!("expected svg image preview"),
        }

        let mp4_path = tmp.path().join("clip.mp4");
        fs::write(&mp4_path, crate::media::test_helpers::mp4_fixture())
            .unwrap();
        match pipeline.preview(&file_entry(&mp4_path), false) {
            Some(PreviewData::Media { meta, .. }) => {
                assert_eq!(meta.kind_label, "MP4 视频");
                assert_eq!(meta.width, Some(1920));
                assert_eq!(meta.height, Some(1080));
                assert_eq!(meta.duration_secs, Some(83.0));
                assert_eq!(meta.codec.as_deref(), Some("H.264"));
            }
            _ => panic!("expected mp4 media preview"),
        }

        let heic_path = tmp.path().join("photo.heic");
        fs::write(&heic_path, crate::media::test_helpers::heic_fixture())
            .unwrap();
        match pipeline.preview(&file_entry(&heic_path), false) {
            Some(PreviewData::Media { meta, thumbnail }) => {
                assert_eq!(meta.kind_label, "HEIC 图片");
                assert_eq!(meta.width, Some(4032));
                assert_eq!(meta.height, Some(3024));
                let _ = thumbnail;
            }
            _ => panic!("expected heic media preview"),
        }
    }

    #[test]
    fn svg_previewer_rejects_oversized_file() {
        let tmp = TempDir::new();
        let path = tmp.path().join("huge.svg");
        let mut entry = file_entry(&path);
        entry.size = media::MAX_SVG_BYTES + 1;
        match SvgPreviewer.preview(&entry, false) {
            Some(PreviewData::TooLarge { size, reason }) => {
                assert_eq!(size, media::MAX_SVG_BYTES + 1);
                assert_eq!(reason, "文件过大");
            }
            _ => panic!("expected too-large svg preview"),
        }
    }

    #[test]
    fn preview_archive_entry_previews_svg_inside_zip() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("images.zip");
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"><rect width="80" height="40" fill="#ff0000"/></svg>"##;
        crate::archive::test_helpers::write_zip(
            &zip_path,
            &[("art/icon.svg", svg.as_slice())],
        );
        match preview_archive_entry(
            &zip_path,
            &inner_entry("icon.svg", "art/icon.svg", Kind::File),
            false,
            0,
        ) {
            PreviewData::Image {
                width,
                height,
                orig_width,
                orig_height,
                ..
            } => {
                assert_eq!((width, height), (80, 40));
                assert_eq!((orig_width, orig_height), (80, 40));
            }
            _ => panic!("expected archive svg image preview"),
        }
    }

    #[test]
    fn pipeline_routes_pdf_to_pdf_preview() {
        let tmp = TempDir::new();
        let path = tmp.path().join("report.pdf");
        fs::write(&path, crate::pdf::test_helpers::sample_pdf()).unwrap();
        let pipeline = PreviewPipeline::default_pipeline();
        match pipeline.preview(&file_entry(&path), false) {
            Some(PreviewData::Pdf(page)) => {
                assert_eq!(page.page_index, 0);
                assert_eq!(page.total_pages, 2);
                assert!(page.width > 0 && page.height > 0);
                assert_eq!(page.rgba.len(), page.width * page.height * 4);
            }
            _ => panic!("expected pdf preview"),
        }
        match pipeline.preview_page(&file_entry(&path), false, 1) {
            Some(PreviewData::Pdf(page)) => {
                assert_eq!(page.page_index, 1);
                assert_eq!(page.total_pages, 2);
            }
            _ => panic!("expected second pdf page preview"),
        }
    }

    #[test]
    fn pdf_previewer_reports_too_large_without_reading() {
        let tmp = TempDir::new();
        let entry = Entry {
            name: "huge.pdf".to_owned(),
            path: tmp.path().join("huge.pdf"),
            kind: Kind::File,
            size: pdf::MAX_PDF_BYTES + 1,
            modified: None,
            hidden: false,
        };
        match PdfPreviewer.preview(&entry, false) {
            Some(PreviewData::TooLarge { size, reason }) => {
                assert_eq!(size, pdf::MAX_PDF_BYTES + 1);
                assert_eq!(reason, "文件过大");
            }
            _ => panic!("expected too-large pdf preview"),
        }
    }

    #[test]
    fn preview_archive_entry_previews_pdf_inside_zip() {
        let tmp = TempDir::new();
        let zip_path = tmp.path().join("docs.zip");
        let pdf = crate::pdf::test_helpers::sample_pdf();
        crate::archive::test_helpers::write_zip(
            &zip_path,
            &[("docs/report.pdf", pdf.as_slice())],
        );
        match preview_archive_entry(
            &zip_path,
            &inner_entry("report.pdf", "docs/report.pdf", Kind::File),
            false,
            1,
        ) {
            PreviewData::Pdf(page) => {
                assert_eq!(page.page_index, 1);
                assert_eq!(page.total_pages, 2);
                assert!(page.width > 0 && page.height > 0);
            }
            _ => panic!("expected archive pdf preview"),
        }
    }

    #[test]
    fn cache_key_distinguishes_pdf_pages() {
        let entry = Entry {
            name: "report.pdf".to_owned(),
            path: PathBuf::from("/tmp/report.pdf"),
            kind: Kind::File,
            size: 100,
            modified: None,
            hidden: false,
        };
        let page0 = PreviewKey::from_entry(&entry, false).with_page(0);
        let page1 = PreviewKey::from_entry(&entry, false).with_page(1);
        assert_ne!(page0, page1);

        let mut cache = PreviewCache::new(4);
        cache.insert(page0.clone(), Preview::Binary { size: 1 });
        assert!(cache.get(&page1).is_none());
        cache.insert(page1.clone(), Preview::Binary { size: 2 });
        assert!(cache.get(&page0).is_some());
        match cache.get(&page1) {
            Some(Preview::Binary { size }) => assert_eq!(size, 2),
            _ => panic!("expected cached page 1 preview"),
        }
    }
}
