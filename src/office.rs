use std::io::{Cursor, Read, Seek};
use std::path::Path;

use calamine::{Data, Ods, Reader, Sheets, Xls, Xlsx, open_workbook_auto_from_rs};
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use quick_xml::events::BytesStart;
use zip::ZipArchive;

pub const MAX_OFFICE_FILE: u64 = 32 * 1024 * 1024;
pub const MAX_OFFICE_XML_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_DOCX_BLOCKS: usize = 1000;
pub const MAX_DOCX_CHARS: usize = 200_000;
pub const MAX_DOCX_TABLE_ROWS: usize = 200;
pub const MAX_DOCX_TABLE_COLS: usize = 30;
pub const MAX_SHEETS: usize = 12;
pub const MAX_SHEET_ROWS: usize = 200;
pub const MAX_SHEET_COLS: usize = 30;
pub const MAX_SLIDES: usize = 100;
pub const MAX_SLIDE_CHARS: usize = 200_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficeKind {
    Docx,
    Spreadsheet,
    Pptx,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocBlock {
    Heading { level: u8, text: String },
    Paragraph(String),
    Table(Vec<Vec<String>>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficeDocument {
    pub blocks: Vec<DocBlock>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetData {
    pub name: String,
    pub total_rows: usize,
    pub total_cols: usize,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficeSpreadsheet {
    pub sheets: Vec<SheetData>,
    pub truncated_sheets: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlideData {
    pub number: usize,
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficeSlides {
    pub slides: Vec<SlideData>,
    pub total_slides: usize,
    pub truncated: bool,
}

pub fn detect_office_kind(path: &Path) -> Option<OfficeKind> {
    let ext = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase())?;
    match ext.as_str() {
        "docx" => Some(OfficeKind::Docx),
        "xlsx" | "xls" | "ods" => Some(OfficeKind::Spreadsheet),
        "pptx" => Some(OfficeKind::Pptx),
        _ => None,
    }
}

fn read_bounded<R: Read>(
    reader: R,
    limit: u64,
    too_large_message: &str,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("读取 Office 内容失败: {err}"))?;
    if bytes.len() as u64 > limit {
        return Err(too_large_message.to_owned());
    }
    Ok(bytes)
}

pub fn parse_docx<R: Read + Seek>(reader: R) -> Result<OfficeDocument, String> {
    let mut archive = ZipArchive::new(reader)
        .map_err(|err| format!("无法打开 DOCX 文件: {err}"))?;
    let entry = archive
        .by_name("word/document.xml")
        .map_err(|err| format!("无法读取 DOCX 正文: {err}"))?;
    let xml = read_bounded(
        entry,
        MAX_OFFICE_XML_BYTES,
        "DOCX 内容过大，跳过预览",
    )?;
    parse_docx_xml(&xml)
}

fn parse_docx_xml(xml: &[u8]) -> Result<OfficeDocument, String> {
    let mut reader = XmlReader::from_reader(xml);
    let mut buf = Vec::new();
    let mut builder = DocxBuilder::new();
    loop {
        buf.clear();
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                builder.start_element(&reader, &e);
            }
            Ok(Event::Empty(e)) => {
                builder.empty_element(&reader, &e);
            }
            Ok(Event::End(e)) => {
                builder.end_element(e.local_name().as_ref());
            }
            Ok(Event::Text(text)) => {
                let decoded = text
                    .unescape()
                    .map_err(|err| format!("解析 DOCX 失败: {err}"))?;
                builder.push_text(&decoded);
            }
            Ok(Event::CData(data)) => {
                let decoded = data
                    .decode()
                    .map_err(|err| format!("解析 DOCX 失败: {err}"))?;
                builder.push_text(&decoded);
            }
            Ok(_) => {}
            Err(err) => return Err(format!("解析 DOCX 失败: {err}")),
        }
        if builder.truncated {
            break;
        }
    }
    Ok(builder.finish())
}

struct DocxTable {
    rows: Vec<Vec<String>>,
    current_row: Vec<String>,
}

struct DocxBuilder {
    blocks: Vec<DocBlock>,
    truncated: bool,
    total_chars: usize,
    paragraph: String,
    paragraph_style: Option<String>,
    in_paragraph: bool,
    in_text_run: bool,
    table: Option<DocxTable>,
    table_depth: usize,
    cell: Option<String>,
}

impl DocxBuilder {
    fn new() -> Self {
        Self {
            blocks: Vec::new(),
            truncated: false,
            total_chars: 0,
            paragraph: String::new(),
            paragraph_style: None,
            in_paragraph: false,
            in_text_run: false,
            table: None,
            table_depth: 0,
            cell: None,
        }
    }

    fn finish(self) -> OfficeDocument {
        OfficeDocument {
            blocks: self.blocks,
            truncated: self.truncated,
        }
    }

    fn push_block(&mut self, block: DocBlock) {
        if self.blocks.len() >= MAX_DOCX_BLOCKS {
            self.truncated = true;
            return;
        }
        let chars = doc_block_chars(&block);
        if self.total_chars.saturating_add(chars) > MAX_DOCX_CHARS {
            self.truncated = true;
            return;
        }
        self.total_chars += chars;
        self.blocks.push(block);
    }

    fn push_text(&mut self, text: &str) {
        if self.in_text_run && self.in_paragraph {
            self.paragraph.push_str(text);
        }
    }

    fn start_element(
        &mut self,
        reader: &XmlReader<&[u8]>,
        element: &BytesStart<'_>,
    ) {
        match element.local_name().as_ref() {
            b"p" => {
                self.paragraph.clear();
                self.paragraph_style = None;
                self.in_paragraph = true;
            }
            b"pStyle" => {
                self.paragraph_style = attr_value(reader, element, b"val");
            }
            b"t" => {
                self.in_text_run = true;
            }
            b"tbl" => {
                self.table_depth += 1;
                if self.table_depth == 1 {
                    self.table = Some(DocxTable {
                        rows: Vec::new(),
                        current_row: Vec::new(),
                    });
                }
            }
            b"tr" if self.table_depth == 1 => {
                if let Some(table) = self.table.as_mut() {
                    table.current_row.clear();
                }
            }
            b"tc" if self.table_depth == 1 => {
                self.cell = Some(String::new());
            }
            _ => {}
        }
    }

    fn empty_element(
        &mut self,
        reader: &XmlReader<&[u8]>,
        element: &BytesStart<'_>,
    ) {
        match element.local_name().as_ref() {
            b"pStyle" => {
                self.paragraph_style = attr_value(reader, element, b"val");
            }
            b"tab" => {
                if self.in_paragraph {
                    self.paragraph.push('\t');
                }
            }
            b"br" if self.in_paragraph => {
                self.paragraph.push('\n');
            }
            _ => {}
        }
    }

    fn end_element(&mut self, name: &[u8]) {
        match name {
            b"t" => {
                self.in_text_run = false;
            }
            b"p" => {
                self.in_paragraph = false;
                let text = self.paragraph.trim().to_owned();
                self.paragraph.clear();
                if let Some(cell) = self.cell.as_mut() {
                    if !text.is_empty() {
                        if !cell.is_empty() {
                            cell.push('\n');
                        }
                        cell.push_str(&text);
                    }
                } else if !text.is_empty() {
                    let block = match self
                        .paragraph_style
                        .as_deref()
                        .and_then(heading_level_from_style)
                    {
                        Some(level) => DocBlock::Heading { level, text },
                        None => DocBlock::Paragraph(text),
                    };
                    self.push_block(block);
                }
                self.paragraph_style = None;
            }
            b"tc" if self.table_depth == 1 => {
                let cell = self
                    .cell
                    .take()
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                if let Some(table) = self.table.as_mut()
                    && table.current_row.len() < MAX_DOCX_TABLE_COLS
                {
                    table.current_row.push(cell);
                }
            }
            b"tr" if self.table_depth == 1 => {
                if let Some(table) = self.table.as_mut() {
                    let row = std::mem::take(&mut table.current_row);
                    if !row.is_empty() && table.rows.len() < MAX_DOCX_TABLE_ROWS {
                        table.rows.push(row);
                    }
                }
            }
            b"tbl" => {
                if self.table_depth == 1
                    && let Some(table) = self.table.take()
                    && !table.rows.is_empty()
                {
                    self.push_block(DocBlock::Table(table.rows));
                }
                self.table_depth = self.table_depth.saturating_sub(1);
            }
            _ => {}
        }
    }
}

fn doc_block_chars(block: &DocBlock) -> usize {
    match block {
        DocBlock::Heading { text, .. } | DocBlock::Paragraph(text) => {
            text.chars().count()
        }
        DocBlock::Table(rows) => rows
            .iter()
            .flatten()
            .map(|cell| cell.chars().count())
            .sum(),
    }
}

fn heading_level_from_style(style: &str) -> Option<u8> {
    let lower = style.trim().to_ascii_lowercase();
    if lower == "title" {
        return Some(1);
    }
    for prefix in ["heading", "标题"] {
        let Some(rest) = lower.strip_prefix(prefix) else {
            continue;
        };
        let Ok(level) = rest.trim().parse::<u8>() else {
            continue;
        };
        if (1..=6).contains(&level) {
            return Some(level);
        }
    }
    None
}

fn attr_value(
    reader: &XmlReader<&[u8]>,
    element: &BytesStart<'_>,
    name: &[u8],
) -> Option<String> {
    for attr in element.attributes().with_checks(false) {
        let Ok(attr) = attr else {
            continue;
        };
        if attr.key.local_name().as_ref() == name {
            let value = attr
                .decode_and_unescape_value(reader.decoder())
                .ok()?;
            return Some(value.into_owned());
        }
    }
    None
}

pub fn parse_spreadsheet_path(
    path: &Path,
) -> Result<OfficeSpreadsheet, String> {
    let file = std::fs::File::open(path)
        .map_err(|err| format!("无法打开表格文件: {err}"))?;
    let bytes = read_bounded(
        file,
        MAX_OFFICE_FILE,
        "表格文件过大，跳过预览",
    )?;
    let ext = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    parse_spreadsheet_bytes(&ext, &bytes)
}

pub fn parse_spreadsheet_bytes(
    ext: &str,
    bytes: &[u8],
) -> Result<OfficeSpreadsheet, String> {
    let cursor = Cursor::new(bytes);
    let normalized = ext.trim_start_matches('.').to_ascii_lowercase();
    let workbook = match normalized.as_str() {
        "xlsx" | "xlsm" => {
            calamine::open_workbook_from_rs::<Xlsx<_>, _>(cursor)
                .map(Sheets::Xlsx)
                .map_err(|err| format!("无法读取 XLSX 文件: {err}"))
        }
        "xls" => calamine::open_workbook_from_rs::<Xls<_>, _>(cursor)
            .map(Sheets::Xls)
            .map_err(|err| format!("无法读取 XLS 文件: {err}")),
        "ods" => calamine::open_workbook_from_rs::<Ods<_>, _>(cursor)
            .map(Sheets::Ods)
            .map_err(|err| format!("无法读取 ODS 文件: {err}")),
        _ => open_workbook_auto_from_rs(cursor)
            .map_err(|err| format!("无法读取表格文件: {err}")),
    }?;
    extract_sheets(workbook)
}

fn extract_sheets<RS: Read + Seek>(
    mut workbook: Sheets<RS>,
) -> Result<OfficeSpreadsheet, String> {
    let names = workbook.sheet_names();
    let truncated_sheets = names.len() > MAX_SHEETS;
    let mut sheets = Vec::new();
    for name in names.into_iter().take(MAX_SHEETS) {
        let range = workbook
            .worksheet_range(&name)
            .map_err(|err| format!("无法读取工作表 {name}: {err}"))?;
        let total_rows = range.height();
        let total_cols = range.width();
        let rows = range
            .rows()
            .take(MAX_SHEET_ROWS)
            .map(|row| {
                row.iter()
                    .take(MAX_SHEET_COLS)
                    .map(format_cell)
                    .collect()
            })
            .collect();
        let truncated =
            total_rows > MAX_SHEET_ROWS || total_cols > MAX_SHEET_COLS;
        sheets.push(SheetData {
            name,
            total_rows,
            total_cols,
            rows,
            truncated,
        });
    }
    Ok(OfficeSpreadsheet {
        sheets,
        truncated_sheets,
    })
}

fn format_cell(data: &Data) -> String {
    match data {
        Data::Int(value) => value.to_string(),
        Data::Float(value) => format_float(*value),
        Data::String(value) => value.clone(),
        Data::Bool(value) => {
            if *value {
                "TRUE".to_owned()
            } else {
                "FALSE".to_owned()
            }
        }
        Data::DateTime(value) => value.to_string(),
        Data::DateTimeIso(value) | Data::DurationIso(value) => value.clone(),
        Data::Error(value) => value.to_string(),
        Data::Empty => String::new(),
    }
}

fn format_float(value: f64) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    if value.fract() == 0.0 {
        if value.abs() < 1e15 {
            return format!("{value:.0}");
        }
        return format!("{value}");
    }
    if value.abs() >= 1e15 {
        return format!("{value}");
    }
    let formatted = format!("{value:.10}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub fn parse_pptx<R: Read + Seek>(reader: R) -> Result<OfficeSlides, String> {
    let mut archive = ZipArchive::new(reader)
        .map_err(|err| format!("无法打开 PPTX 文件: {err}"))?;
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let Some(name) = archive.name_for_index(index) else {
            continue;
        };
        if let Some(number) = parse_slide_number(name) {
            entries.push((index, number));
        }
    }
    entries.sort_by_key(|&(_, number)| number);
    let total_slides = entries.len();
    let mut truncated = total_slides > MAX_SLIDES;
    let mut slides = Vec::new();
    let mut total_chars = 0usize;
    let mut hit_char_limit = false;
    for &(index, number) in entries.iter().take(MAX_SLIDES) {
        if total_chars >= MAX_SLIDE_CHARS {
            truncated = true;
            break;
        }
        let entry = archive.by_index(index).map_err(|err| {
            format!("无法读取 PPTX 第 {number} 页: {err}")
        })?;
        let xml = read_bounded(
            entry,
            MAX_OFFICE_XML_BYTES,
            "PPTX 内容过大，跳过预览",
        )?;
        let lines = parse_slide_xml(&xml)?;
        let mut kept = Vec::new();
        for line in lines {
            let chars = line.chars().count();
            if total_chars.saturating_add(chars) > MAX_SLIDE_CHARS {
                truncated = true;
                hit_char_limit = true;
                break;
            }
            total_chars += chars;
            kept.push(line);
        }
        slides.push(SlideData {
            number,
            lines: kept,
        });
        if hit_char_limit {
            break;
        }
    }
    Ok(OfficeSlides {
        slides,
        total_slides,
        truncated,
    })
}

fn parse_slide_number(name: &str) -> Option<usize> {
    let rest = name.strip_prefix("ppt/slides/slide")?;
    let digits = rest.strip_suffix(".xml")?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse::<usize>().ok()
}

fn parse_slide_xml(xml: &[u8]) -> Result<Vec<String>, String> {
    let mut reader = XmlReader::from_reader(xml);
    let mut buf = Vec::new();
    let mut lines = Vec::new();
    let mut paragraph = String::new();
    let mut in_paragraph = false;
    let mut in_text = false;
    loop {
        buf.clear();
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                b"p" => {
                    paragraph.clear();
                    in_paragraph = true;
                }
                b"t" => {
                    in_text = true;
                }
                b"br" if in_paragraph => {
                    paragraph.push('\n');
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if e.local_name().as_ref() == b"br" && in_paragraph {
                    paragraph.push('\n');
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"p" => {
                    in_paragraph = false;
                    let line = paragraph.trim().to_owned();
                    paragraph.clear();
                    if !line.is_empty() {
                        lines.push(line);
                    }
                }
                b"t" => {
                    in_text = false;
                }
                _ => {}
            },
            Ok(Event::Text(text)) => {
                if in_paragraph && in_text {
                    let decoded = text
                        .unescape()
                        .map_err(|err| format!("解析 PPTX 失败: {err}"))?;
                    paragraph.push_str(&decoded);
                }
            }
            Ok(Event::CData(data)) => {
                if in_paragraph && in_text {
                    let decoded = data
                        .decode()
                        .map_err(|err| format!("解析 PPTX 失败: {err}"))?;
                    paragraph.push_str(&decoded);
                }
            }
            Ok(_) => {}
            Err(err) => return Err(format!("解析 PPTX 失败: {err}")),
        }
    }
    Ok(lines)
}

#[cfg(test)]
pub(crate) mod test_helpers {
    use super::*;
    use std::io::Write;
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    pub(crate) fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        for (name, data) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    pub(crate) fn docx_fixture() -> Vec<u8> {
        let document = concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
            r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>标题一</w:t></w:r></w:p>"#,
            r#"<w:p><w:r><w:t>Hello </w:t></w:r><w:r><w:t>世界</w:t></w:r></w:p>"#,
            r#"<w:tbl>"#,
            r#"<w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr>"#,
            r#"<w:tr><w:tc><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B2</w:t></w:r></w:p></w:tc></w:tr>"#,
            r#"</w:tbl>"#,
            r#"</w:body></w:document>"#,
        );
        zip_bytes(&[("word/document.xml", document.as_bytes())])
    }

    pub(crate) fn slide_xml(lines: &[&str]) -> String {
        let mut paragraphs = String::new();
        for line in lines {
            paragraphs.push_str(&format!(
                r#"<a:p><a:r><a:t>{line}</a:t></a:r></a:p>"#
            ));
        }
        format!(
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
                r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" "#,
                r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">"#,
                r#"<p:cSld><p:spTree><p:sp><p:txBody>{paragraphs}</p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#,
            ),
            paragraphs = paragraphs
        )
    }

    pub(crate) fn pptx_fixture() -> Vec<u8> {
        let slide1 = slide_xml(&["First slide", "Bullet one"]);
        let slide2 = slide_xml(&["Second slide"]);
        let slide10 = slide_xml(&["Tenth slide"]);
        zip_bytes(&[
            ("ppt/slides/slide10.xml", slide10.as_bytes()),
            ("ppt/slides/slide2.xml", slide2.as_bytes()),
            ("ppt/slides/slide1.xml", slide1.as_bytes()),
            ("ppt/slides/_rels/slide1.xml.rels", b"<Relationships/>"),
        ])
    }

    pub(crate) fn xlsx_fixture() -> Vec<u8> {
        let content_types = concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
            r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
            r#"<Default Extension="xml" ContentType="application/xml"/>"#,
            r#"<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>"#,
            r#"<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#,
            r#"<Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#,
            r#"</Types>"#,
        );
        let root_rels = concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
            r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>"#,
            r#"</Relationships>"#,
        );
        let workbook = concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
            r#"<sheets>"#,
            r#"<sheet name="Data" sheetId="1" r:id="rId1"/>"#,
            r#"<sheet name="Extra" sheetId="2" r:id="rId2"/>"#,
            r#"</sheets></workbook>"#,
        );
        let workbook_rels = concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
            r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>"#,
            r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>"#,
            r#"</Relationships>"#,
        );
        let sheet1 = concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
            r#"<row r="1"><c r="A1" t="inlineStr"><is><t>Name</t></is></c><c r="B1" t="inlineStr"><is><t>Value</t></is></c></row>"#,
            r#"<row r="2"><c r="A2" t="inlineStr"><is><t>Alpha</t></is></c><c r="B2"><v>42</v></c></row>"#,
            r#"<row r="3"><c r="A3" t="inlineStr"><is><t>Beta</t></is></c><c r="B3"><v>3.14</v></c></row>"#,
            r#"</sheetData></worksheet>"#,
        );
        let sheet2 = concat!(
            r#"<?xml version="1.0" encoding="UTF-8"?>"#,
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
            r#"<row r="1"><c r="A1" t="inlineStr"><is><t>Only</t></is></c></row>"#,
            r#"</sheetData></worksheet>"#,
        );
        zip_bytes(&[
            ("[Content_Types].xml", content_types.as_bytes()),
            ("_rels/.rels", root_rels.as_bytes()),
            ("xl/workbook.xml", workbook.as_bytes()),
            ("xl/_rels/workbook.xml.rels", workbook_rels.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet1.as_bytes()),
            ("xl/worksheets/sheet2.xml", sheet2.as_bytes()),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::test_helpers::{
        docx_fixture, pptx_fixture, slide_xml, xlsx_fixture, zip_bytes,
    };
    use super::*;

    #[test]
    fn detects_office_kinds_case_insensitively() {
        assert_eq!(
            detect_office_kind(Path::new("/tmp/A.DOCX")),
            Some(OfficeKind::Docx)
        );
        assert_eq!(
            detect_office_kind(Path::new("book.xlsx")),
            Some(OfficeKind::Spreadsheet)
        );
        assert_eq!(
            detect_office_kind(Path::new("book.XLS")),
            Some(OfficeKind::Spreadsheet)
        );
        assert_eq!(
            detect_office_kind(Path::new("book.ods")),
            Some(OfficeKind::Spreadsheet)
        );
        assert_eq!(
            detect_office_kind(Path::new("deck.PPTX")),
            Some(OfficeKind::Pptx)
        );
        assert_eq!(detect_office_kind(Path::new("notes.md")), None);
    }

    #[test]
    fn parses_docx_headings_paragraphs_cjk_and_tables() {
        let bytes = docx_fixture();
        let doc = parse_docx(Cursor::new(bytes)).unwrap();
        assert!(!doc.truncated);
        assert_eq!(
            doc.blocks,
            vec![
                DocBlock::Heading {
                    level: 1,
                    text: "标题一".to_owned(),
                },
                DocBlock::Paragraph("Hello 世界".to_owned()),
                DocBlock::Table(vec![
                    vec!["A1".to_owned(), "B1".to_owned()],
                    vec!["A2".to_owned(), "B2".to_owned()],
                ]),
            ]
        );
    }

    #[test]
    fn docx_heading_styles_support_chinese_and_title() {
        assert_eq!(heading_level_from_style("Heading2"), Some(2));
        assert_eq!(heading_level_from_style("heading 3"), Some(3));
        assert_eq!(heading_level_from_style("标题 4"), Some(4));
        assert_eq!(heading_level_from_style("标题6"), Some(6));
        assert_eq!(heading_level_from_style("Title"), Some(1));
        assert_eq!(heading_level_from_style("Normal"), None);
    }

    #[test]
    fn docx_parses_tabs_breaks_and_multi_paragraph_cells() {
        let document = concat!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
            r#"<w:p><w:r><w:t>a</w:t><w:tab/><w:t>b</w:t><w:br/><w:t>c</w:t></w:r></w:p>"#,
            r#"<w:tbl><w:tr><w:tc>"#,
            r#"<w:p><w:r><w:t>first</w:t></w:r></w:p>"#,
            r#"<w:p><w:r><w:t>second</w:t></w:r></w:p>"#,
            r#"</w:tc></w:tr></w:tbl>"#,
            r#"</w:body></w:document>"#,
        );
        let bytes =
            zip_bytes(&[("word/document.xml", document.as_bytes())]);
        let doc = parse_docx(Cursor::new(bytes)).unwrap();
        assert_eq!(
            doc.blocks,
            vec![
                DocBlock::Paragraph("a\tb\nc".to_owned()),
                DocBlock::Table(vec![vec!["first\nsecond".to_owned()]]),
            ]
        );
    }

    #[test]
    fn parses_pptx_slides_sorted_numerically() {
        let bytes = pptx_fixture();
        let deck = parse_pptx(Cursor::new(bytes)).unwrap();
        assert!(!deck.truncated);
        assert_eq!(deck.total_slides, 3);
        let numbers: Vec<usize> =
            deck.slides.iter().map(|slide| slide.number).collect();
        assert_eq!(numbers, vec![1, 2, 10]);
        assert_eq!(
            deck.slides[0].lines,
            vec!["First slide".to_owned(), "Bullet one".to_owned()]
        );
        assert_eq!(deck.slides[1].lines, vec!["Second slide".to_owned()]);
        assert_eq!(deck.slides[2].lines, vec!["Tenth slide".to_owned()]);
    }

    #[test]
    fn pptx_slide_breaks_and_empty_paragraphs_are_handled() {
        let xml = concat!(
            r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree><p:sp><p:txBody>"#,
            r#"<a:p><a:r><a:t>one</a:t></a:r><a:br/><a:r><a:t>two</a:t></a:r></a:p>"#,
            r#"<a:p><a:r><a:t>   </a:t></a:r></a:p>"#,
            r#"<a:p><a:r><a:t>three</a:t></a:r></a:p>"#,
            r#"</p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#,
        );
        assert_eq!(
            parse_slide_xml(xml.as_bytes()).unwrap(),
            vec!["one\ntwo".to_owned(), "three".to_owned()]
        );
    }

    #[test]
    fn parses_xlsx_multiple_sheets_counts_and_cell_formatting() {
        let bytes = xlsx_fixture();
        let book = parse_spreadsheet_bytes("xlsx", &bytes).unwrap();
        assert!(!book.truncated_sheets);
        assert_eq!(book.sheets.len(), 2);
        let data = &book.sheets[0];
        assert_eq!(data.name, "Data");
        assert_eq!(data.total_rows, 3);
        assert_eq!(data.total_cols, 2);
        assert!(!data.truncated);
        assert_eq!(
            data.rows,
            vec![
                vec!["Name".to_owned(), "Value".to_owned()],
                vec!["Alpha".to_owned(), "42".to_owned()],
                vec!["Beta".to_owned(), "3.14".to_owned()],
            ]
        );
        let extra = &book.sheets[1];
        assert_eq!(extra.name, "Extra");
        assert_eq!(extra.total_rows, 1);
        assert_eq!(extra.total_cols, 1);
        assert_eq!(extra.rows, vec![vec!["Only".to_owned()]]);
    }

    #[test]
    fn formats_cells_cleanly() {
        assert_eq!(format_float(42.0), "42");
        assert_eq!(format_float(-7.0), "-7");
        assert_eq!(format_float(2.75), "2.75");
        assert_eq!(format_cell(&Data::Int(9)), "9");
        assert_eq!(format_cell(&Data::Float(2.5)), "2.5");
        assert_eq!(format_cell(&Data::String("hi".to_owned())), "hi");
        assert_eq!(format_cell(&Data::Bool(true)), "TRUE");
        assert_eq!(format_cell(&Data::Bool(false)), "FALSE");
        assert_eq!(
            format_cell(&Data::DateTimeIso("2024-01-02".to_owned())),
            "2024-01-02"
        );
        assert_eq!(
            format_cell(&Data::DurationIso("PT1H".to_owned())),
            "PT1H"
        );
        assert_eq!(
            format_cell(&Data::Error(calamine::CellErrorType::Div0)),
            "#DIV/0!"
        );
        assert_eq!(format_cell(&Data::Empty), "");
    }

    #[test]
    fn corrupt_bytes_return_errors_without_panicking() {
        assert!(parse_docx(Cursor::new(b"not a zip".to_vec())).is_err());
        assert!(parse_pptx(Cursor::new(b"not a zip".to_vec())).is_err());
        assert!(parse_spreadsheet_bytes("xlsx", b"not a zip").is_err());
        assert!(parse_spreadsheet_bytes("ods", b"not a zip").is_err());

        let empty_zip = zip_bytes(&[]);
        let err = parse_docx(Cursor::new(empty_zip)).unwrap_err();
        assert!(err.contains("DOCX"));
    }

    #[test]
    fn oversized_docx_xml_is_rejected_by_bounded_read() {
        let mut document = String::from(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>"#,
        );
        document.push_str(&"a".repeat(MAX_OFFICE_XML_BYTES as usize + 1024));
        document.push_str(r#"</w:t></w:r></w:p></w:body></w:document>"#);
        let bytes =
            zip_bytes(&[("word/document.xml", document.as_bytes())]);
        let err = parse_docx(Cursor::new(bytes)).unwrap_err();
        assert!(err.contains("DOCX 内容过大"));
    }

    #[test]
    fn oversized_pptx_xml_is_rejected_by_bounded_read() {
        let mut xml = String::from(
            r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>"#,
        );
        xml.push_str(&"b".repeat(MAX_OFFICE_XML_BYTES as usize + 1024));
        xml.push_str("</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>");
        let bytes = zip_bytes(&[("ppt/slides/slide1.xml", xml.as_bytes())]);
        let err = parse_pptx(Cursor::new(bytes)).unwrap_err();
        assert!(err.contains("PPTX 内容过大"));
    }

    #[test]
    fn docx_truncates_at_block_limit() {
        let mut document = String::from(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
        );
        for i in 0..(MAX_DOCX_BLOCKS + 5) {
            document.push_str(&format!(
                r#"<w:p><w:r><w:t>line {i}</w:t></w:r></w:p>"#
            ));
        }
        document.push_str("</w:body></w:document>");
        let bytes =
            zip_bytes(&[("word/document.xml", document.as_bytes())]);
        let doc = parse_docx(Cursor::new(bytes)).unwrap();
        assert!(doc.truncated);
        assert_eq!(doc.blocks.len(), MAX_DOCX_BLOCKS);
    }

    #[test]
    fn pptx_truncates_at_slide_limit() {
        let mut entries = Vec::new();
        let names: Vec<String> =
            (1..=MAX_SLIDES + 3).map(|i| format!("ppt/slides/slide{i}.xml")).collect();
        let xml = slide_xml(&["slide"]);
        for name in &names {
            entries.push((name.as_str(), xml.as_bytes()));
        }
        let bytes = zip_bytes(&entries);
        let deck = parse_pptx(Cursor::new(bytes)).unwrap();
        assert!(deck.truncated);
        assert_eq!(deck.total_slides, MAX_SLIDES + 3);
        assert_eq!(deck.slides.len(), MAX_SLIDES);
    }

    #[test]
    fn spreadsheet_truncates_rows_cols_and_sheets() {
        let mut sheet_names = String::new();
        let mut rels = String::new();
        let mut files: Vec<(String, String)> = Vec::new();
        for index in 1..=MAX_SHEETS + 2 {
            sheet_names.push_str(&format!(
                r#"<sheet name="S{index}" sheetId="{index}" r:id="rId{index}"/>"#
            ));
            rels.push_str(&format!(
                r#"<Relationship Id="rId{index}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{index}.xml"/>"#
            ));
            let mut rows = String::new();
            for row in 1..=MAX_SHEET_ROWS + 2 {
                let mut cells = String::new();
                for col in 1..=MAX_SHEET_COLS + 2 {
                    cells.push_str(&format!(
                        r#"<c r="{col_letter}{row}"><v>{row}</v></c>"#,
                        col_letter = column_letter(col),
                    ));
                }
                rows.push_str(&format!(
                    r#"<row r="{row}">{cells}</row>"#
                ));
            }
            let sheet = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{rows}</sheetData></worksheet>"#
            );
            files.push((format!("xl/worksheets/sheet{index}.xml"), sheet));
        }
        let workbook = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{sheet_names}</sheets></workbook>"#
        );
        let workbook_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#
        );
        let mut entries: Vec<(&str, &[u8])> = vec![
            ("xl/workbook.xml", workbook.as_bytes()),
            ("xl/_rels/workbook.xml.rels", workbook_rels.as_bytes()),
        ];
        for (name, content) in &files {
            entries.push((name.as_str(), content.as_bytes()));
        }
        let bytes = zip_bytes(&entries);
        let book = parse_spreadsheet_bytes("xlsx", &bytes).unwrap();
        assert!(book.truncated_sheets);
        assert_eq!(book.sheets.len(), MAX_SHEETS);
        let sheet = &book.sheets[0];
        assert!(sheet.truncated);
        assert_eq!(sheet.total_rows, MAX_SHEET_ROWS + 2);
        assert_eq!(sheet.total_cols, MAX_SHEET_COLS + 2);
        assert_eq!(sheet.rows.len(), MAX_SHEET_ROWS);
        assert_eq!(sheet.rows[0].len(), MAX_SHEET_COLS);
    }

    fn column_letter(mut column: usize) -> String {
        let mut letters = String::new();
        while column > 0 {
            let rem = (column - 1) % 26;
            letters.insert(0, (b'A' + rem as u8) as char);
            column = (column - 1) / 26;
        }
        letters
    }
}
