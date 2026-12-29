//! PowerPoint (.pptx) 只读解析：幻灯片顺序、占位符与文本框、布局名、备注、图表、图片占位。

use std::collections::HashMap;

use super::error::OfficeReadError;
use super::rels;
use super::xml::{self, Element};

mod table;

pub(crate) fn parse(entries: &HashMap<String, Vec<u8>>) -> Result<String, OfficeReadError> {
    let presentation_bytes = entries
        .get("ppt/presentation.xml")
        .ok_or_else(|| OfficeReadError::MissingPart("缺少 ppt/presentation.xml".to_string()))?;
    let presentation = xml::parse(presentation_bytes)?;
    let slide_list = presentation.first_named("sldIdLst").ok_or_else(|| {
        OfficeReadError::MissingPart("ppt/presentation.xml 缺少 sldIdLst".to_string())
    })?;
    let relationships = rels::part_relationships(entries, "ppt/presentation.xml")?;
    let mut out = String::new();
    for (index, slide_id) in slide_list.children_named("sldId").enumerate() {
        out.push_str(&format!("Slide {}\n", index + 1));
        let rel_id = slide_id
            .attrs
            .iter()
            .find(|(key, _)| key == "r:id")
            .map(|(_, value)| value.as_str())
            .unwrap_or("");
        let target = relationships
            .iter()
            .find(|relationship| relationship.id == rel_id)
            .map(|relationship| rels::resolve_target("ppt/presentation.xml", &relationship.target));
        let Some(target) = target else {
            out.push_str("（找不到幻灯片文件）\n");
            continue;
        };
        let Some(bytes) = entries.get(&target) else {
            out.push_str("（找不到幻灯片文件）\n");
            continue;
        };
        parse_slide(entries, &target, bytes, &mut out)?;
    }
    Ok(out)
}

fn parse_slide(
    entries: &HashMap<String, Vec<u8>>,
    slide_part: &str,
    bytes: &[u8],
    out: &mut String,
) -> Result<(), OfficeReadError> {
    let root = xml::parse(bytes)?;
    let relationships = rels::part_relationships(entries, slide_part)?;
    if let Some(layout) = relationships
        .iter()
        .find(|relationship| relationship.rel_type.ends_with("/slideLayout"))
    {
        let target = rels::resolve_target(slide_part, &layout.target);
        if let Some(layout_bytes) = entries.get(&target) {
            if let Ok(layout_root) = xml::parse(layout_bytes) {
                if let Some(name) = layout_root
                    .first_named("cSld")
                    .and_then(|common| common.attr("name"))
                {
                    if !name.is_empty() {
                        out.push_str(&format!("布局: {name}\n"));
                    }
                }
            }
        }
    }
    if let Some(tree) = xml::find_descendant(&root, "spTree") {
        render_shapes(entries, slide_part, &relationships, tree, out, &mut 0)?;
    }
    if let Some(notes) = relationships
        .iter()
        .find(|relationship| relationship.rel_type.ends_with("/notesSlide"))
    {
        let target = rels::resolve_target(slide_part, &notes.target);
        if let Some(notes_bytes) = entries.get(&target) {
            let notes_root = xml::parse(notes_bytes)?;
            let text = paragraph_texts(&notes_root).join(" / ");
            if !text.is_empty() {
                out.push_str(&format!("备注: {text}\n"));
            }
        }
    }
    Ok(())
}

fn render_shapes(
    entries: &HashMap<String, Vec<u8>>,
    slide_part: &str,
    relationships: &[rels::Relationship],
    container: &Element,
    out: &mut String,
    table_count: &mut usize,
) -> Result<(), OfficeReadError> {
    for child in container.children() {
        match xml::local_name(&child.name) {
            "sp" => render_shape(child, out),
            "pic" => render_picture(slide_part, relationships, child, out),
            "graphicFrame" => {
                render_graphic_frame(entries, slide_part, relationships, child, out, table_count)?
            }
            "grpSp" => render_shapes(entries, slide_part, relationships, child, out, table_count)?,
            _ => {}
        }
    }
    Ok(())
}

fn render_shape(shape: &Element, out: &mut String) {
    let name = shape
        .first_named("nvSpPr")
        .and_then(|non_visual| non_visual.first_named("cNvPr"))
        .and_then(|properties| properties.attr("name"))
        .unwrap_or("形状");
    let placeholder = shape
        .first_named("nvSpPr")
        .and_then(|non_visual| non_visual.first_named("nvPr"))
        .and_then(|properties| properties.first_named("ph"));
    let text = shape
        .first_named("txBody")
        .map(paragraph_texts)
        .unwrap_or_default()
        .join(" / ");
    if text.is_empty() && placeholder.is_none() {
        return;
    }
    match placeholder {
        Some(placeholder) => {
            let kind = placeholder.attr("type").unwrap_or("body");
            out.push_str(&format!("[占位符 {kind}] {name}: {text}\n"));
        }
        None => out.push_str(&format!("[形状] {name}: {text}\n")),
    }
}

fn render_picture(
    slide_part: &str,
    relationships: &[rels::Relationship],
    picture: &Element,
    out: &mut String,
) {
    let name = picture
        .first_named("nvPicPr")
        .and_then(|non_visual| non_visual.first_named("cNvPr"))
        .and_then(|properties| properties.attr("name"))
        .unwrap_or("图片");
    let embed = picture
        .first_named("blipFill")
        .and_then(|fill| fill.first_named("blip"))
        .and_then(|blip| blip.attr("embed"));
    let target = embed
        .and_then(|id| {
            relationships
                .iter()
                .find(|relationship| relationship.id == id)
        })
        .map(|relationship| rels::resolve_target(slide_part, &relationship.target));
    match target {
        Some(target) => out.push_str(&format!("[图片] {target} ({name})\n")),
        None => out.push_str(&format!("[图片] ({name})\n")),
    }
}

fn render_graphic_frame(
    entries: &HashMap<String, Vec<u8>>,
    slide_part: &str,
    relationships: &[rels::Relationship],
    frame: &Element,
    out: &mut String,
    table_count: &mut usize,
) -> Result<(), OfficeReadError> {
    let data = frame
        .first_named("graphic")
        .and_then(|g| g.first_named("graphicData"));
    if let Some(table) = data.and_then(|data| data.first_named("tbl")) {
        *table_count += 1;
        table::render(table, *table_count, out);
        return Ok(());
    }
    let Some(chart) = data.and_then(|data| data.first_named("chart")) else {
        out.push_str("[未读取的图形对象] 不支持的 graphicFrame\n");
        return Ok(());
    };
    let rel_id = chart.attr("id").unwrap_or("");
    let Some(relationship) = relationships
        .iter()
        .find(|relationship| relationship.id == rel_id)
    else {
        out.push_str("[未读取的图表] 找不到图表关系\n");
        return Ok(());
    };
    let target = rels::resolve_target(slide_part, &relationship.target);
    let Some(bytes) = entries.get(&target) else {
        out.push_str("[未读取的图表] 找不到图表文件\n");
        return Ok(());
    };
    let chart_root = xml::parse(bytes)?;
    render_chart(&chart_root, out);
    Ok(())
}

fn render_chart(root: &Element, out: &mut String) {
    let Some(chart) = root.first_named("chart") else {
        return;
    };
    let Some(plot_area) = chart.first_named("plotArea") else {
        return;
    };
    let chart_type = plot_area
        .children()
        .find(|child| xml::local_name(&child.name).ends_with("Chart"))
        .map(|child| xml::local_name(&child.name).to_string())
        .unwrap_or_else(|| "chart".to_string());
    out.push_str(&format!("[图表] {chart_type}\n"));
    let mut series = Vec::new();
    collect_named(plot_area, "ser", &mut series);
    for item in series {
        let name = item
            .first_named("tx")
            .and_then(|title| xml::find_descendant(title, "v"))
            .map(|value| value.text())
            .unwrap_or_default();
        let categories = item
            .first_named("cat")
            .map(cache_points)
            .unwrap_or_default();
        let values = item
            .first_named("val")
            .map(cache_points)
            .unwrap_or_default();
        let pairs = categories
            .iter()
            .zip(values.iter())
            .map(|(category, value)| format!("{category}={value}"))
            .collect::<Vec<_>>();
        let body = if pairs.is_empty() {
            values.join(", ")
        } else {
            pairs.join(", ")
        };
        out.push_str(&format!("  系列 {name}: {body}\n"));
    }
}

fn collect_named<'a>(element: &'a Element, name: &str, out: &mut Vec<&'a Element>) {
    for child in element.children() {
        if xml::local_name(&child.name) == name {
            out.push(child);
        } else {
            collect_named(child, name, out);
        }
    }
}

fn cache_points(element: &Element) -> Vec<String> {
    let mut points = Vec::new();
    collect_points(element, &mut points);
    points
}

fn collect_points(element: &Element, out: &mut Vec<String>) {
    for child in element.children() {
        if xml::local_name(&child.name) == "pt" {
            if let Some(value) = child.first_named("v") {
                out.push(value.text());
            }
        } else {
            collect_points(child, out);
        }
    }
}

fn paragraph_texts(root: &Element) -> Vec<String> {
    let mut paragraphs = Vec::new();
    collect_paragraphs(root, &mut paragraphs);
    paragraphs
}

fn collect_paragraphs(element: &Element, out: &mut Vec<String>) {
    for child in element.children() {
        if xml::local_name(&child.name) == "p" {
            let text = paragraph_text(child);
            if !text.is_empty() {
                out.push(text);
            }
        } else {
            collect_paragraphs(child, out);
        }
    }
}

fn paragraph_text(paragraph: &Element) -> String {
    let mut out = String::new();
    for child in paragraph.children() {
        match xml::local_name(&child.name) {
            "r" | "fld" => out.push_str(&child.text()),
            "br" => out.push('\n'),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests;
