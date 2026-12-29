//! Word (.docx) 只读解析：段落、标题、表格、图片占位、批注和修订。

use std::collections::{HashMap, HashSet};

use super::error::OfficeReadError;
use super::rels;
use super::xml::{self, Element, Node};

pub(crate) fn parse(entries: &HashMap<String, Vec<u8>>) -> Result<String, OfficeReadError> {
    let bytes = entries
        .get("word/document.xml")
        .ok_or_else(|| OfficeReadError::MissingPart("缺少 word/document.xml".to_string()))?;
    let document = xml::parse(bytes)?;
    let body = document
        .first_named("body")
        .ok_or_else(|| OfficeReadError::MissingPart("word/document.xml 缺少 w:body".to_string()))?;
    let styles = StyleLevels::parse(entries.get("word/styles.xml"))?;
    let relationships = rels::part_relationships(entries, "word/document.xml")?;
    let rel_map: HashMap<String, String> = relationships
        .into_iter()
        .filter(|relationship| !relationship.external)
        .map(|relationship| (relationship.id, relationship.target))
        .collect();
    let comments = parse_comments(entries)?;
    let context = Context {
        styles: &styles,
        rels: &rel_map,
        comments: &comments,
    };
    let mut renderer = Renderer {
        context: &context,
        paragraph_no: 0,
        table_no: 0,
        shown_comments: HashSet::new(),
        out: String::new(),
    };
    renderer.render_blocks(body);
    if renderer.out.len() > MAX_RENDERED_BYTES {
        return Err(OfficeReadError::TooLarge(
            "Word 解析文本超过 32 MiB".to_string(),
        ));
    }
    Ok(renderer.out)
}

// 与单个 ZIP 条目的现有上限一致，避免嵌套路径重复放大内存。
const MAX_RENDERED_BYTES: usize = 32 * 1024 * 1024;

struct Context<'a> {
    styles: &'a StyleLevels,
    rels: &'a HashMap<String, String>,
    comments: &'a HashMap<String, Comment>,
}

struct Comment {
    author: String,
    date: String,
    text: String,
}

struct Renderer<'a> {
    context: &'a Context<'a>,
    paragraph_no: usize,
    table_no: usize,
    shown_comments: HashSet<String>,
    out: String,
}

impl Renderer<'_> {
    fn render_blocks(&mut self, container: &Element) {
        for block in container.children() {
            if self.out.len() > MAX_RENDERED_BYTES {
                break;
            }
            match xml::local_name(&block.name) {
                "p" => {
                    let data = collect_paragraph(block, self.context.rels);
                    if data.text.trim().is_empty() && data.images.is_empty() {
                        continue;
                    }
                    self.paragraph_no += 1;
                    let no = self.paragraph_no;
                    let level = paragraph_heading_level(block, self.context.styles);
                    self.render_paragraph(no, level, &data);
                }
                "tbl" => {
                    self.table_no += 1;
                    let no = self.table_no;
                    self.render_table(block, no);
                }
                "sdt" => {
                    if let Some(content) = block.first_named("sdtContent") {
                        self.render_blocks(content);
                    }
                }
                _ => {}
            }
        }
    }

    fn render_paragraph(&mut self, no: usize, level: Option<u8>, data: &ParagraphData) {
        let text = data.text.trim_end();
        if !text.is_empty() {
            if let Some(level) = level {
                let hashes = "#".repeat(level as usize);
                self.out
                    .push_str(&format!("第 {no} 段 [标题 {level}] {hashes} {text}\n"));
            } else {
                self.out.push_str(&format!("第 {no} 段: {text}\n"));
            }
        }
        for image in &data.images {
            self.out.push_str(&format!("第 {no} 段 [图片]: {image}\n"));
        }
        self.render_comments(no, &data.comments);
    }

    fn render_comments(&mut self, no: usize, ids: &[String]) {
        let mut seen = HashSet::new();
        for id in ids {
            if !seen.insert(id.as_str()) || !self.shown_comments.insert(id.clone()) {
                continue;
            }
            let Some(comment) = self.context.comments.get(id) else {
                continue;
            };
            let mut meta = comment.author.clone();
            if !comment.date.is_empty() {
                meta.push_str(", ");
                meta.push_str(&comment.date);
            }
            self.out
                .push_str(&format!("  批注 {id} [{meta}]: {}\n", comment.text));
        }
    }

    fn render_table(&mut self, table: &Element, no: usize) {
        self.render_table_at(table, &format!("Table {no}"));
    }

    fn render_table_at(&mut self, table: &Element, path: &str) {
        let rows: Vec<&Element> = table.children_named("tr").collect();
        self.out.push_str(&format!("{path}: {} 行\n", rows.len()));
        for (row_index, row) in rows.iter().enumerate() {
            if self.out.len() > MAX_RENDERED_BYTES {
                break;
            }
            let mut column = row
                .first_named("trPr")
                .and_then(|props| props.first_named("gridBefore"))
                .and_then(|before| before.attr("val"))
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0)
                .saturating_add(1);
            for cell in row.children_named("tc") {
                if self.out.len() > MAX_RENDERED_BYTES {
                    break;
                }
                let (span, vmerge) = cell_props(cell);
                let cell_path = format!("{path} R{}C{}", row_index + 1, column);
                let mut notes = String::new();
                if span > 1 {
                    notes.push_str(&format!(" [跨 {span} 列]"));
                }
                match vmerge.as_deref() {
                    Some("restart") => notes.push_str(" [纵向合并起始]"),
                    Some(_) => notes.push_str(" [纵向合并续]"),
                    None => {}
                }
                self.render_cell(cell, &cell_path, &notes);
                column = column.saturating_add(span);
            }
        }
    }

    fn render_cell(&mut self, cell: &Element, path: &str, notes: &str) {
        let mut parts = Vec::new();
        let mut printed = false;
        let mut nested_no = 0;
        let mut pending: Vec<&Element> = cell.children().collect();
        pending.reverse();
        while let Some(child) = pending.pop() {
            if self.out.len() > MAX_RENDERED_BYTES {
                return;
            }
            match xml::local_name(&child.name) {
                "p" => {
                    let data = collect_paragraph(child, self.context.rels);
                    let text = data.text.trim();
                    if !text.is_empty() {
                        parts.push(text.to_string());
                    }
                }
                "tbl" => {
                    if !printed || !parts.is_empty() {
                        self.out.push_str(&format!(
                            "{path}: {}{}\n",
                            parts.join(" "),
                            if printed { "" } else { notes }
                        ));
                        parts.clear();
                        printed = true;
                    }
                    nested_no += 1;
                    self.render_table_at(child, &format!("{path} Table {nested_no}"));
                }
                "sdt" => {
                    if let Some(content) = child.first_named("sdtContent") {
                        pending.extend(content.children().collect::<Vec<_>>().into_iter().rev());
                    }
                }
                "customXml" => {
                    pending.extend(child.children().collect::<Vec<_>>().into_iter().rev())
                }
                _ => {}
            }
        }
        if !printed || !parts.is_empty() {
            self.out.push_str(&format!(
                "{path}: {}{}\n",
                parts.join(" "),
                if printed { "" } else { notes }
            ));
        }
    }
}

fn cell_props(cell: &Element) -> (usize, Option<String>) {
    let Some(props) = cell.first_named("tcPr") else {
        return (1, None);
    };
    let span = props
        .first_named("gridSpan")
        .and_then(|element| element.attr("val"))
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let vmerge = props
        .first_named("vMerge")
        .map(|element| element.attr("val").unwrap_or("continue").to_string());
    (span, vmerge)
}

#[derive(Default)]
struct ParagraphData {
    text: String,
    images: Vec<String>,
    comments: Vec<String>,
}

fn collect_paragraph(paragraph: &Element, rels: &HashMap<String, String>) -> ParagraphData {
    let mut data = ParagraphData::default();
    for child in paragraph.children() {
        collect_inline(child, rels, &mut data);
    }
    data
}

fn collect_inline(element: &Element, rels: &HashMap<String, String>, data: &mut ParagraphData) {
    match xml::local_name(&element.name) {
        "r" => collect_run(element, rels, data),
        "ins" | "del" => collect_revision(element, data),
        "drawing" => push_image(element, rels, data),
        "commentRangeStart" | "commentRangeEnd" | "commentReference" => {
            if let Some(id) = element.attr("id") {
                data.comments.push(id.to_string());
            }
        }
        "hyperlink" | "fldSimple" | "sdt" | "sdtContent" | "smartTag" | "customXml" => {
            for child in element.children() {
                collect_inline(child, rels, data);
            }
        }
        _ => {}
    }
}

fn collect_run(run: &Element, rels: &HashMap<String, String>, data: &mut ParagraphData) {
    for child in run.children() {
        match xml::local_name(&child.name) {
            "t" => data.text.push_str(&child.text()),
            "tab" => data.text.push('\t'),
            "br" | "cr" => data.text.push('\n'),
            "drawing" => push_image(child, rels, data),
            "commentReference" => {
                if let Some(id) = child.attr("id") {
                    data.comments.push(id.to_string());
                }
            }
            _ => {}
        }
    }
}

fn collect_revision(element: &Element, data: &mut ParagraphData) {
    let kind = if xml::local_name(&element.name) == "ins" {
        "插入"
    } else {
        "删除"
    };
    let author = element.attr("author").unwrap_or("未知作者");
    let date = element.attr("date").unwrap_or("");
    let text = plain_text(element);
    let date_part = if date.is_empty() {
        String::new()
    } else {
        format!(" {date}")
    };
    data.text
        .push_str(&format!("〔修订·{kind} {author}{date_part}：{text}〕"));
}

fn push_image(drawing: &Element, rels: &HashMap<String, String>, data: &mut ParagraphData) {
    let Some(blip) = xml::find_descendant(drawing, "blip") else {
        data.images.push("（无嵌入图片）".to_string());
        return;
    };
    let Some(embed) = blip.attr("embed").or_else(|| blip.attr("link")) else {
        data.images.push("（无嵌入图片）".to_string());
        return;
    };
    let target = rels
        .get(embed)
        .map(String::as_str)
        .unwrap_or("（未找到关系）");
    let doc_pr = xml::find_descendant(drawing, "docPr");
    let name = doc_pr
        .and_then(|element| element.attr("name"))
        .unwrap_or("");
    let descr = doc_pr
        .and_then(|element| element.attr("descr"))
        .unwrap_or("");
    data.images
        .push(format!("{target} (name=\"{name}\", descr=\"{descr}\")"));
}

/// 只取文本，不处理修订标记（用于批注和修订）。
fn plain_text(element: &Element) -> String {
    let mut out = String::new();
    for node in &element.children {
        match node {
            Node::Text(text) => out.push_str(text),
            Node::Element(child) => match xml::local_name(&child.name) {
                "t" | "delText" => out.push_str(&child.text()),
                "tab" => out.push('\t'),
                "br" | "cr" => out.push('\n'),
                "instrText" | "delInstrText" => {}
                _ => out.push_str(&plain_text(child)),
            },
        }
    }
    out
}

struct StyleLevels {
    outline: HashMap<String, u8>,
}

impl StyleLevels {
    fn parse(bytes: Option<&Vec<u8>>) -> Result<Self, OfficeReadError> {
        let mut outline = HashMap::new();
        let Some(bytes) = bytes else {
            return Ok(Self { outline });
        };
        let root = xml::parse(bytes)?;
        for style in root.children_named("style") {
            let Some(id) = style.attr("styleId") else {
                continue;
            };
            if let Some(level) = style_level(style) {
                outline.insert(id.to_string(), level);
            }
        }
        Ok(Self { outline })
    }

    fn level_of(&self, style_id: &str) -> Option<u8> {
        if let Some(level) = self.outline.get(style_id) {
            return Some(*level);
        }
        heading_style_level(style_id)
    }
}

fn style_level(style: &Element) -> Option<u8> {
    if let Some(p_pr) = style.first_named("pPr")
        && let Some(outline) = p_pr.first_named("outlineLvl")
        && let Some(value) = outline.attr("val")
    {
        return value
            .parse::<u8>()
            .ok()
            .map(|level| level.saturating_add(1));
    }
    if let Some(name) = style.first_named("name")
        && let Some(value) = name.attr("val")
    {
        return heading_style_level(value);
    }
    None
}

fn heading_style_level(text: &str) -> Option<u8> {
    let lower = text.to_ascii_lowercase();
    let rest = lower.strip_prefix("heading")?.trim();
    rest.parse::<u8>()
        .ok()
        .filter(|level| (1..=9).contains(level))
}

fn paragraph_heading_level(paragraph: &Element, styles: &StyleLevels) -> Option<u8> {
    let p_pr = paragraph.first_named("pPr")?;
    if let Some(style) = p_pr.first_named("pStyle")
        && let Some(id) = style.attr("val")
        && let Some(level) = styles.level_of(id)
    {
        return Some(level);
    }
    if let Some(outline) = p_pr.first_named("outlineLvl")
        && let Some(value) = outline.attr("val")
    {
        return value
            .parse::<u8>()
            .ok()
            .map(|level| level.saturating_add(1));
    }
    None
}

fn parse_comments(
    entries: &HashMap<String, Vec<u8>>,
) -> Result<HashMap<String, Comment>, OfficeReadError> {
    let mut out = HashMap::new();
    let Some(bytes) = entries.get("word/comments.xml") else {
        return Ok(out);
    };
    let root = xml::parse(bytes)?;
    for comment in root.children_named("comment") {
        let Some(id) = comment.attr("id") else {
            continue;
        };
        out.insert(
            id.to_string(),
            Comment {
                author: comment.attr("author").unwrap_or("").to_string(),
                date: comment.attr("date").unwrap_or("").to_string(),
                text: plain_text(comment).trim().to_string(),
            },
        );
    }
    Ok(out)
}

#[cfg(test)]
#[path = "docx_tests.rs"]
mod tests;
