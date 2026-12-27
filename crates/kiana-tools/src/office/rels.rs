//! OOXML 关系文件（`.rels`）与 `[Content_Types].xml` 的最小解析。

use std::collections::HashMap;

use super::error::OfficeReadError;
use super::xml;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Relationship {
    pub(crate) id: String,
    pub(crate) target: String,
    pub(crate) rel_type: String,
    pub(crate) external: bool,
}

/// `part` 对应的关系文件路径：`word/document.xml` → `word/_rels/document.xml.rels`。
pub(crate) fn rels_path_for(part: &str) -> String {
    match part.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None => format!("_rels/{part}.rels"),
    }
}

pub(crate) fn parse_relationships(bytes: &[u8]) -> Result<Vec<Relationship>, OfficeReadError> {
    let root = xml::parse(bytes)?;
    let mut out = Vec::new();
    for child in root.children_named("Relationship") {
        let (Some(id), Some(target)) = (child.attr("Id"), child.attr("Target")) else {
            continue;
        };
        out.push(Relationship {
            id: id.to_string(),
            target: target.to_string(),
            rel_type: child.attr("Type").unwrap_or_default().to_string(),
            external: child
                .attr("TargetMode")
                .is_some_and(|mode| mode.eq_ignore_ascii_case("External")),
        });
    }
    Ok(out)
}

/// 读取 `part` 的关系列表；没有关系文件时返回空列表。
pub(crate) fn part_relationships(
    entries: &HashMap<String, Vec<u8>>,
    part: &str,
) -> Result<Vec<Relationship>, OfficeReadError> {
    match entries.get(&rels_path_for(part)) {
        Some(bytes) => parse_relationships(bytes),
        None => Ok(Vec::new()),
    }
}

/// 把关系里的相对 Target 解析成 ZIP 内的完整路径。
pub(crate) fn resolve_target(part: &str, target: &str) -> String {
    if let Some(stripped) = target.strip_prefix('/') {
        return normalize_path(stripped);
    }
    let dir = part.rsplit_once('/').map_or("", |(dir, _)| dir);
    normalize_path(&format!("{dir}/{target}"))
}

fn normalize_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// `[Content_Types].xml` 里 `part` 的 `Override` ContentType（没有就返回 `None`）。
pub(crate) fn content_type_for(entries: &HashMap<String, Vec<u8>>, part: &str) -> Option<String> {
    let bytes = entries.get("[Content_Types].xml")?;
    let root = xml::parse(bytes).ok()?;
    let wanted = format!("/{part}");
    for child in root.children_named("Override") {
        if child.attr("PartName") == Some(wanted.as_str()) {
            return child.attr("ContentType").map(str::to_string);
        }
    }
    None
}
