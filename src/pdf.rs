use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_interpret::font::{FontData, FontQuery};
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::peniko::ImageAlphaType;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};

use crate::fs_util;

pub const MAX_PDF_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_PDF_DIM: u32 = 1600;
pub const PDF_PREVIEW_ERROR: &str =
    "PDF 无法预览（可能已加密或格式不受支持），按 l 使用系统默认应用打开";
const TARGET_SCALE: f32 = 2.0;

#[derive(Clone, Debug, PartialEq)]
pub struct PdfPageData {
    pub page_index: usize,
    pub total_pages: usize,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PdfLoadError {
    TooLarge(u64),
    Error(String),
}

pub fn is_pdf(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

pub fn render_pdf_page_bytes(
    bytes: &[u8],
    page_index: usize,
    max_dim: u32,
) -> Result<PdfPageData, String> {
    let max_dim = max_dim.max(1);
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        render_pdf_page_inner(bytes, page_index, max_dim)
    })) {
        Ok(result) => result,
        Err(_) => Err(PDF_PREVIEW_ERROR.to_owned()),
    }
}

fn render_pdf_page_inner(
    bytes: &[u8],
    page_index: usize,
    max_dim: u32,
) -> Result<PdfPageData, String> {
    let pdf = Pdf::new(Arc::new(bytes.to_vec()))
        .map_err(|_| PDF_PREVIEW_ERROR.to_owned())?;
    let pages = pdf.pages();
    let total_pages = pages.len();
    if total_pages == 0 {
        return Err("PDF 不包含任何页面".to_owned());
    }
    let page_index = page_index.min(total_pages - 1);
    let page = &pages[page_index];
    let (page_w, page_h) = page.render_dimensions();
    let scale = page_scale(page_w, page_h, max_dim as f32)?;
    let cache = RenderCache::new();
    let interpreter_settings = interpreter_settings();
    let render_settings = RenderSettings::default();
    let pixmap_settings = PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: WHITE,
    };
    let pixmap = render(
        page,
        &cache,
        &interpreter_settings,
        &render_settings,
        &pixmap_settings,
    );
    let width = pixmap.width() as usize;
    let height = pixmap.height() as usize;
    if width == 0 || height == 0 {
        return Err(PDF_PREVIEW_ERROR.to_owned());
    }
    let rgba = pixmap.take_rgba8(ImageAlphaType::Alpha);
    if rgba.len() != width * height * 4 {
        return Err(PDF_PREVIEW_ERROR.to_owned());
    }
    Ok(PdfPageData {
        page_index,
        total_pages,
        width,
        height,
        rgba,
    })
}

fn page_scale(page_w: f32, page_h: f32, max_dim: f32) -> Result<f32, String> {
    if !page_w.is_finite()
        || !page_h.is_finite()
        || page_w <= 0.0
        || page_h <= 0.0
    {
        return Err(PDF_PREVIEW_ERROR.to_owned());
    }
    let max_side = page_w.max(page_h);
    let min_side = page_w.min(page_h);
    // Extreme aspect ratios cannot keep both sides at >= 1px within max_dim.
    if max_side / min_side > max_dim {
        return Err(PDF_PREVIEW_ERROR.to_owned());
    }
    let fit_scale = max_dim / max_side;
    let min_scale = 1.0 / min_side;
    Ok(TARGET_SCALE.min(fit_scale).max(min_scale))
}

fn interpreter_settings() -> InterpreterSettings {
    InterpreterSettings {
        font_resolver: Arc::new(|query| match query {
            FontQuery::Standard(font) => Some(font.get_font_data()),
            FontQuery::Fallback(fallback) => {
                if fallback.character_collection.is_some()
                    && let Some(data) = system_cjk_font()
                {
                    return Some((data, 0));
                }
                Some(fallback.pick_standard_font().get_font_data())
            }
        }),
        ..Default::default()
    }
}

static SYSTEM_CJK_FONT: OnceLock<Option<FontData>> = OnceLock::new();

fn system_cjk_font() -> Option<FontData> {
    SYSTEM_CJK_FONT
        .get_or_init(|| {
            for path in fs_util::cjk_font_candidates() {
                if let Ok(bytes) = std::fs::read(&path) {
                    let data: FontData = Arc::new(bytes);
                    return Some(data);
                }
            }
            None
        })
        .clone()
}

pub fn render_pdf_page_file(
    path: &Path,
    page_index: usize,
    reported_size: u64,
) -> Result<PdfPageData, PdfLoadError> {
    if reported_size > MAX_PDF_BYTES {
        return Err(PdfLoadError::TooLarge(reported_size));
    }
    let file = File::open(path)
        .map_err(|err| PdfLoadError::Error(err.to_string()))?;
    let mut bytes = Vec::new();
    file.take(MAX_PDF_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| PdfLoadError::Error(err.to_string()))?;
    if bytes.len() as u64 > MAX_PDF_BYTES {
        return Err(PdfLoadError::TooLarge(
            reported_size.max(bytes.len() as u64),
        ));
    }
    render_pdf_page_bytes(&bytes, page_index, MAX_PDF_DIM)
        .map_err(PdfLoadError::Error)
}

#[cfg(test)]
pub(crate) mod test_helpers {
    pub fn sample_pdf() -> Vec<u8> {
        pdf_with_pages(&[(200.0, 300.0), (200.0, 300.0)])
    }

    pub fn pdf_with_pages(sizes: &[(f32, f32)]) -> Vec<u8> {
        let page_count = sizes.len();
        let first_page_id = 3usize;
        let first_content_id = first_page_id + page_count;
        let total_objects = 2 + page_count * 2;

        let mut kids = String::new();
        for i in 0..page_count {
            kids.push_str(&format!("{} 0 R ", first_page_id + i));
        }
        let bodies: Vec<String> = (0..=total_objects)
            .map(|id| {
                if id == 1 {
                    "<< /Type /Catalog /Pages 2 0 R >>".to_owned()
                } else if id == 2 {
                    format!(
                        "<< /Type /Pages /Kids [{}] /Count {page_count} >>",
                        kids.trim_end()
                    )
                } else if id >= first_page_id
                    && id < first_page_id + page_count
                {
                    let index = id - first_page_id;
                    let (w, h) = sizes[index];
                    format!(
                        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Resources << >> /Contents {} 0 R >>",
                        first_content_id + index
                    )
                } else {
                    let content = "0.2 0.4 0.8 rg 10 10 40 40 re f\n".to_owned();
                    format!(
                        "<< /Length {} >>\nstream\n{}\nendstream",
                        content.len(),
                        content
                    )
                }
            })
            .collect();

        let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = vec![0usize; total_objects + 1];
        for id in 1..=total_objects {
            offsets[id] = out.len();
            out.extend_from_slice(
                format!("{id} 0 obj\n{}\nendobj\n", bodies[id]).as_bytes(),
            );
        }
        let xref_offset = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n", total_objects + 1).as_bytes(),
        );
        out.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets.iter().skip(1) {
            out.extend_from_slice(
                format!("{offset:010} 00000 n \n").as_bytes(),
            );
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                total_objects + 1
            )
            .as_bytes(),
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::test_helpers::{pdf_with_pages, sample_pdf};
    use super::*;

    #[test]
    fn is_pdf_matches_extension_case_insensitively() {
        assert!(is_pdf(Path::new("/tmp/report.pdf")));
        assert!(is_pdf(Path::new("/tmp/REPORT.PDF")));
        assert!(is_pdf(Path::new("mixed.Pdf")));
        assert!(!is_pdf(Path::new("/tmp/report.txt")));
        assert!(!is_pdf(Path::new("/tmp/pdf")));
        assert!(!is_pdf(Path::new("/tmp/report.pdf.bak")));
    }

    #[test]
    fn render_pdf_page_bytes_renders_pages_and_clamps_out_of_range() {
        let pdf = sample_pdf();
        let page0 =
            render_pdf_page_bytes(&pdf, 0, MAX_PDF_DIM).expect("page 0 renders");
        assert_eq!(page0.page_index, 0);
        assert_eq!(page0.total_pages, 2);
        assert!(page0.width > 0);
        assert!(page0.height > 0);
        assert_eq!(page0.width, 400);
        assert_eq!(page0.height, 600);
        assert_eq!(page0.rgba.len(), page0.width * page0.height * 4);
        assert!(page0.rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255));

        let page1 =
            render_pdf_page_bytes(&pdf, 1, MAX_PDF_DIM).expect("page 1 renders");
        assert_eq!(page1.page_index, 1);
        assert_eq!(page1.total_pages, 2);

        let clamped = render_pdf_page_bytes(&pdf, 99, MAX_PDF_DIM)
            .expect("out-of-range page clamps");
        assert_eq!(clamped.page_index, 1);
        assert_eq!(clamped.total_pages, 2);
    }

    #[test]
    fn render_pdf_page_bytes_rejects_corrupt_bytes() {
        let result = render_pdf_page_bytes(b"not a pdf at all", 0, MAX_PDF_DIM);
        assert!(result.is_err());

        let result = render_pdf_page_bytes(&[], 0, MAX_PDF_DIM);
        assert!(result.is_err());
    }

    #[test]
    fn render_pdf_page_bytes_scales_oversized_pages_down() {
        let pdf = pdf_with_pages(&[(10000.0, 5000.0)]);
        let page =
            render_pdf_page_bytes(&pdf, 0, MAX_PDF_DIM).expect("huge page renders");
        assert!(page.width <= MAX_PDF_DIM as usize);
        assert!(page.height <= MAX_PDF_DIM as usize);
        assert_eq!(page.width, MAX_PDF_DIM as usize);
        assert_eq!(page.height, 800);
        assert_eq!(page.rgba.len(), page.width * page.height * 4);
    }

    #[test]
    fn render_pdf_page_file_reports_oversized_without_reading() {
        let result = render_pdf_page_file(
            Path::new("/nonexistent/huge.pdf"),
            0,
            MAX_PDF_BYTES + 1,
        );
        assert_eq!(
            result,
            Err(PdfLoadError::TooLarge(MAX_PDF_BYTES + 1))
        );
    }
}
