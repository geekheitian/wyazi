use pulldown_cmark::{
    CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

pub const MAX_MD_BLOCKS: usize = 2000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineSpan {
    Text(String),
    Strong(String),
    Emphasis(String),
    Strikethrough(String),
    Code(String),
    Link { text: String, url: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkdownBlock {
    Heading { level: u8, spans: Vec<InlineSpan> },
    Paragraph(Vec<InlineSpan>),
    Quote(Vec<InlineSpan>),
    CodeBlock { language: String, code: String },
    ListItem {
        ordered: bool,
        index: u64,
        depth: usize,
        checked: Option<bool>,
        spans: Vec<InlineSpan>,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Rule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownDoc {
    pub blocks: Vec<MarkdownBlock>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InlineStyle {
    Strong,
    Emphasis,
    Strikethrough,
}

struct LinkFrame {
    url: String,
    text: String,
}

struct ListContext {
    ordered: bool,
    next_index: u64,
}

struct ItemFrame {
    ordered: bool,
    index: u64,
    depth: usize,
    checked: Option<bool>,
    spans: Vec<InlineSpan>,
    children: Vec<MarkdownBlock>,
}

#[derive(Default)]
struct TableBuilder {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    current_row: Vec<String>,
    current_cell: String,
    in_header: bool,
}

pub fn parse_markdown(source: &str) -> MarkdownDoc {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS;
    let mut parser = MarkdownBuilder::new();
    for event in Parser::new_ext(source, options) {
        parser.handle_event(event);
        if parser.truncated {
            break;
        }
    }
    MarkdownDoc {
        blocks: parser.blocks,
        truncated: parser.truncated,
    }
}

struct MarkdownBuilder {
    blocks: Vec<MarkdownBlock>,
    truncated: bool,
    inline: Vec<InlineSpan>,
    text_buf: String,
    styles: Vec<InlineStyle>,
    links: Vec<LinkFrame>,
    heading_level: Option<u8>,
    quote_depth: usize,
    lists: Vec<ListContext>,
    items: Vec<ItemFrame>,
    code_block: Option<(String, String)>,
    table: Option<TableBuilder>,
    in_cell: bool,
}

impl MarkdownBuilder {
    fn new() -> Self {
        Self {
            blocks: Vec::new(),
            truncated: false,
            inline: Vec::new(),
            text_buf: String::new(),
            styles: Vec::new(),
            links: Vec::new(),
            heading_level: None,
            quote_depth: 0,
            lists: Vec::new(),
            items: Vec::new(),
            code_block: None,
            table: None,
            in_cell: false,
        }
    }

    fn emit(&mut self, block: MarkdownBlock) {
        if self.blocks.len() >= MAX_MD_BLOCKS {
            self.truncated = true;
            return;
        }
        self.blocks.push(block);
    }

    fn emit_or_nest(&mut self, block: MarkdownBlock) {
        if let Some(parent) = self.items.last_mut() {
            parent.children.push(block);
        } else {
            self.emit(block);
        }
    }

    fn sink(&mut self) -> &mut Vec<InlineSpan> {
        if let Some(item) = self.items.last_mut() {
            &mut item.spans
        } else {
            &mut self.inline
        }
    }

    fn push_span(&mut self, span: InlineSpan) {
        self.sink().push(span);
    }

    fn append_text(&mut self, text: &str) {
        if let Some(link) = self.links.last_mut() {
            link.text.push_str(text);
        } else {
            self.text_buf.push_str(text);
        }
    }

    fn flush_text(&mut self) {
        if self.text_buf.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.text_buf);
        if let Some(link) = self.links.last_mut() {
            link.text.push_str(&text);
            return;
        }
        let span = match self.styles.last().copied() {
            None => InlineSpan::Text(text),
            Some(InlineStyle::Strong) => InlineSpan::Strong(text),
            Some(InlineStyle::Emphasis) => InlineSpan::Emphasis(text),
            Some(InlineStyle::Strikethrough) => {
                InlineSpan::Strikethrough(text)
            }
        };
        self.push_span(span);
    }

    fn flush_inline_code(&mut self, code: &str) {
        self.flush_text();
        if let Some(link) = self.links.last_mut() {
            link.text.push_str(code);
            return;
        }
        self.push_span(InlineSpan::Code(code.to_owned()));
    }

    fn ensure_separator(&mut self) {
        let needs_separator = self
            .sink()
            .last()
            .is_some_and(|span| !span_ends_with_newline(span));
        if needs_separator {
            self.push_span(InlineSpan::Text("\n".to_owned()));
        }
    }

    fn handle_event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start_tag(tag),
            Event::End(tag) => self.end_tag(tag),
            Event::Text(text) => self.push_raw_text(&text),
            Event::Code(code) => {
                if let Some(table) = self.table.as_mut() {
                    if self.in_cell {
                        table.current_cell.push_str(&code);
                    }
                    return;
                }
                if let Some((_, code_text)) = self.code_block.as_mut() {
                    code_text.push_str(&code);
                    return;
                }
                self.flush_inline_code(&code);
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                self.push_raw_text(&html);
            }
            Event::SoftBreak | Event::HardBreak => {
                self.push_raw_text("\n");
            }
            Event::Rule => {
                self.flush_text();
                self.emit_or_nest(MarkdownBlock::Rule);
            }
            Event::TaskListMarker(checked) => {
                if let Some(item) = self.items.last_mut() {
                    item.checked = Some(checked);
                }
            }
            Event::FootnoteReference(_) => {}
            _ => {}
        }
    }

    fn push_raw_text(&mut self, text: &str) {
        if let Some(table) = self.table.as_mut() {
            if self.in_cell {
                table.current_cell.push_str(text);
            }
            return;
        }
        if let Some((_, code_text)) = self.code_block.as_mut() {
            code_text.push_str(text);
            return;
        }
        self.append_text(text);
    }

    fn start_tag(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                if !self.items.is_empty() || self.quote_depth > 0 {
                    self.ensure_separator();
                }
            }
            Tag::Heading { level, .. } => {
                self.heading_level = Some(heading_level_to_u8(level));
            }
            Tag::BlockQuote(_) => {
                self.quote_depth += 1;
            }
            Tag::CodeBlock(kind) => {
                let language = match kind {
                    CodeBlockKind::Indented => String::new(),
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .unwrap_or_default()
                        .to_owned(),
                };
                self.code_block = Some((language, String::new()));
            }
            Tag::List(start) => {
                self.flush_text();
                let context = match start {
                    Some(first) => ListContext {
                        ordered: true,
                        next_index: first,
                    },
                    None => ListContext {
                        ordered: false,
                        next_index: 1,
                    },
                };
                self.lists.push(context);
            }
            Tag::Item => {
                self.flush_text();
                let depth = self.lists.len().saturating_sub(1);
                let (ordered, index) = match self.lists.last_mut() {
                    Some(list) => {
                        let index = list.next_index;
                        if list.ordered {
                            list.next_index = list.next_index.saturating_add(1);
                        }
                        (list.ordered, index)
                    }
                    None => (false, 1),
                };
                self.items.push(ItemFrame {
                    ordered,
                    index,
                    depth,
                    checked: None,
                    spans: Vec::new(),
                    children: Vec::new(),
                });
            }
            Tag::Table(_) => {
                self.table = Some(TableBuilder::default());
            }
            Tag::TableHead => {
                if let Some(table) = self.table.as_mut() {
                    table.in_header = true;
                }
            }
            Tag::TableRow => {
                if let Some(table) = self.table.as_mut() {
                    table.current_row.clear();
                }
            }
            Tag::TableCell => {
                self.in_cell = true;
                if let Some(table) = self.table.as_mut() {
                    table.current_cell.clear();
                }
            }
            Tag::Strong => {
                self.flush_text();
                self.styles.push(InlineStyle::Strong);
            }
            Tag::Emphasis => {
                self.flush_text();
                self.styles.push(InlineStyle::Emphasis);
            }
            Tag::Strikethrough => {
                self.flush_text();
                self.styles.push(InlineStyle::Strikethrough);
            }
            Tag::Link { dest_url, .. } => {
                self.flush_text();
                self.links.push(LinkFrame {
                    url: dest_url.into_string(),
                    text: String::new(),
                });
            }
            Tag::Image { .. } => {
                self.flush_text();
            }
            _ => {}
        }
    }

    fn end_tag(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                self.flush_text();
                if self.items.is_empty()
                    && self.quote_depth == 0
                    && self.table.is_none()
                {
                    let spans = std::mem::take(&mut self.inline);
                    if !spans.is_empty() {
                        self.emit(MarkdownBlock::Paragraph(spans));
                    }
                }
            }
            TagEnd::Heading(_) => {
                self.flush_text();
                let level = self.heading_level.take().unwrap_or(1);
                let spans = std::mem::take(&mut self.inline);
                self.emit(MarkdownBlock::Heading { level, spans });
            }
            TagEnd::BlockQuote(_) => {
                self.flush_text();
                self.quote_depth = self.quote_depth.saturating_sub(1);
                if self.quote_depth == 0 {
                    let spans = std::mem::take(&mut self.inline);
                    if !spans.is_empty() {
                        self.emit(MarkdownBlock::Quote(spans));
                    }
                }
            }
            TagEnd::CodeBlock => {
                if let Some((language, code)) = self.code_block.take() {
                    let code = code
                        .strip_suffix('\n')
                        .map(str::to_owned)
                        .unwrap_or(code);
                    self.emit_or_nest(MarkdownBlock::CodeBlock {
                        language,
                        code,
                    });
                }
            }
            TagEnd::List(_) => {
                self.lists.pop();
            }
            TagEnd::Item => {
                self.flush_text();
                if let Some(item) = self.items.pop() {
                    let block = MarkdownBlock::ListItem {
                        ordered: item.ordered,
                        index: item.index,
                        depth: item.depth,
                        checked: item.checked,
                        spans: item.spans,
                    };
                    if let Some(parent) = self.items.last_mut() {
                        parent.children.push(block);
                        parent.children.extend(item.children);
                    } else {
                        self.emit(block);
                        for child in item.children {
                            self.emit(child);
                        }
                    }
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.emit_or_nest(MarkdownBlock::Table {
                        headers: table.headers,
                        rows: table.rows,
                    });
                }
            }
            TagEnd::TableHead => {
                if let Some(table) = self.table.as_mut() {
                    if table.headers.is_empty()
                        && !table.current_row.is_empty()
                    {
                        table.headers =
                            std::mem::take(&mut table.current_row);
                    }
                    table.in_header = false;
                }
            }
            TagEnd::TableRow => {
                if let Some(table) = self.table.as_mut() {
                    let row = std::mem::take(&mut table.current_row);
                    if table.in_header && table.headers.is_empty() {
                        table.headers = row;
                    } else {
                        table.rows.push(row);
                    }
                }
            }
            TagEnd::TableCell => {
                self.in_cell = false;
                if let Some(table) = self.table.as_mut() {
                    let cell = table.current_cell.trim().to_owned();
                    table.current_cell.clear();
                    table.current_row.push(cell);
                }
            }
            TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough => {
                self.flush_text();
                self.styles.pop();
            }
            TagEnd::Link => {
                if let Some(link) = self.links.pop() {
                    self.push_span(InlineSpan::Link {
                        text: link.text,
                        url: link.url,
                    });
                }
            }
            TagEnd::Image => {
                self.flush_text();
            }
            _ => {}
        }
    }
}

fn heading_level_to_u8(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn span_ends_with_newline(span: &InlineSpan) -> bool {
    match span {
        InlineSpan::Text(text)
        | InlineSpan::Strong(text)
        | InlineSpan::Emphasis(text)
        | InlineSpan::Strikethrough(text)
        | InlineSpan::Code(text)
        | InlineSpan::Link { text, .. } => text.ends_with('\n'),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_and_inline_styles() {
        let source = concat!(
            "# Title\n\n",
            "## Subtitle\n\n",
            "### Third\n\n",
            "Hello **bold** *italic* ~~gone~~ `code` [site](https://example.com)\n",
        );
        let doc = parse_markdown(source);
        assert!(!doc.truncated);
        assert_eq!(doc.blocks.len(), 4);
        assert_eq!(
            doc.blocks[0],
            MarkdownBlock::Heading {
                level: 1,
                spans: vec![InlineSpan::Text("Title".to_owned())],
            }
        );
        assert_eq!(
            doc.blocks[1],
            MarkdownBlock::Heading {
                level: 2,
                spans: vec![InlineSpan::Text("Subtitle".to_owned())],
            }
        );
        assert_eq!(
            doc.blocks[2],
            MarkdownBlock::Heading {
                level: 3,
                spans: vec![InlineSpan::Text("Third".to_owned())],
            }
        );
        match &doc.blocks[3] {
            MarkdownBlock::Paragraph(spans) => {
                assert!(spans.contains(&InlineSpan::Text("Hello ".to_owned())));
                assert!(spans.contains(&InlineSpan::Strong("bold".to_owned())));
                assert!(spans.contains(&InlineSpan::Text(" ".to_owned())));
                assert!(spans.contains(&InlineSpan::Emphasis("italic".to_owned())));
                assert!(
                    spans.contains(&InlineSpan::Strikethrough("gone".to_owned()))
                );
                assert!(spans.contains(&InlineSpan::Code("code".to_owned())));
                assert!(spans.contains(&InlineSpan::Link {
                    text: "site".to_owned(),
                    url: "https://example.com".to_owned(),
                }));
            }
            other => panic!("expected paragraph, got {other:?}"),
        }
    }

    #[test]
    fn parses_lists_tasks_nesting_and_ordering() {
        let source = concat!(
            "- one\n",
            "  - nested\n",
            "- [x] done\n",
            "- [ ] todo\n\n",
            "1. first\n",
            "2. second\n",
        );
        let doc = parse_markdown(source);
        let items: Vec<&MarkdownBlock> = doc
            .blocks
            .iter()
            .filter(|block| matches!(block, MarkdownBlock::ListItem { .. }))
            .collect();
        assert_eq!(items.len(), 6);
        assert_eq!(
            items[0],
            &MarkdownBlock::ListItem {
                ordered: false,
                index: 1,
                depth: 0,
                checked: None,
                spans: vec![InlineSpan::Text("one".to_owned())],
            }
        );
        assert_eq!(
            items[1],
            &MarkdownBlock::ListItem {
                ordered: false,
                index: 1,
                depth: 1,
                checked: None,
                spans: vec![InlineSpan::Text("nested".to_owned())],
            }
        );
        assert_eq!(
            items[2],
            &MarkdownBlock::ListItem {
                ordered: false,
                index: 1,
                depth: 0,
                checked: Some(true),
                spans: vec![InlineSpan::Text("done".to_owned())],
            }
        );
        assert_eq!(
            items[3],
            &MarkdownBlock::ListItem {
                ordered: false,
                index: 1,
                depth: 0,
                checked: Some(false),
                spans: vec![InlineSpan::Text("todo".to_owned())],
            }
        );
        assert_eq!(
            items[4],
            &MarkdownBlock::ListItem {
                ordered: true,
                index: 1,
                depth: 0,
                checked: None,
                spans: vec![InlineSpan::Text("first".to_owned())],
            }
        );
        assert_eq!(
            items[5],
            &MarkdownBlock::ListItem {
                ordered: true,
                index: 2,
                depth: 0,
                checked: None,
                spans: vec![InlineSpan::Text("second".to_owned())],
            }
        );
    }

    #[test]
    fn parses_quotes_rules_code_blocks_and_tables() {
        let source = concat!(
            "> quoted **text**\n\n",
            "---\n\n",
            "```rust\nfn main() {}\n```\n\n",
            "| Name | Value |\n",
            "| --- | --- |\n",
            "| a | 1 |\n",
            "| b | 2 |\n",
        );
        let doc = parse_markdown(source);
        assert_eq!(doc.blocks.len(), 4);
        assert_eq!(
            doc.blocks[0],
            MarkdownBlock::Quote(vec![
                InlineSpan::Text("quoted ".to_owned()),
                InlineSpan::Strong("text".to_owned()),
            ])
        );
        assert_eq!(doc.blocks[1], MarkdownBlock::Rule);
        assert_eq!(
            doc.blocks[2],
            MarkdownBlock::CodeBlock {
                language: "rust".to_owned(),
                code: "fn main() {}".to_owned(),
            }
        );
        assert_eq!(
            doc.blocks[3],
            MarkdownBlock::Table {
                headers: vec!["Name".to_owned(), "Value".to_owned()],
                rows: vec![
                    vec!["a".to_owned(), "1".to_owned()],
                    vec!["b".to_owned(), "2".to_owned()],
                ],
            }
        );
    }

    #[test]
    fn preserves_soft_breaks_and_indented_code() {
        let doc = parse_markdown("line one\nline two\n\n    indented\n");
        assert_eq!(
            doc.blocks[0],
            MarkdownBlock::Paragraph(vec![InlineSpan::Text(
                "line one\nline two".to_owned()
            )])
        );
        assert_eq!(
            doc.blocks[1],
            MarkdownBlock::CodeBlock {
                language: String::new(),
                code: "indented".to_owned(),
            }
        );
    }

    #[test]
    fn enforces_max_block_limit_and_sets_truncated() {
        let source = "paragraph\n\n".repeat(MAX_MD_BLOCKS + 25);
        let doc = parse_markdown(&source);
        assert!(doc.truncated);
        assert_eq!(doc.blocks.len(), MAX_MD_BLOCKS);
    }

    #[test]
    fn empty_source_produces_empty_document() {
        let doc = parse_markdown("");
        assert!(doc.blocks.is_empty());
        assert!(!doc.truncated);
    }
}
