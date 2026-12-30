//! `@path` mentions in a prompt: attach the file text or image, and note a
//! missing path without guessing.
use super::*;
use std::io::Read;
use std::path::Path;

const SNIFF_BYTES: u64 = 4100;
const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;

pub(in crate::agent_tui) struct Attached {
    pub text: String,
    pub images: Vec<Value>,
    pub missing: Vec<String>,
    pub skipped: Vec<String>,
}

impl Attached {
    pub(in crate::agent_tui) fn text_only(text: String) -> Self {
        Self {
            text,
            images: Vec::new(),
            missing: Vec::new(),
            skipped: Vec::new(),
        }
    }
}

/// 模型是否接受图片输入（发送前检查）。
pub(in crate::agent_tui) fn accepts_images(session: &AgentSession) -> bool {
    readonly_commands::selected_model(session).is_some_and(|model| {
        model
            .input
            .contains(&kiana_ai::types::ModelInputModality::Image)
    })
}

/// 发送前检查：已有图片和本次展开的图片合并后，模型能不能收。
pub(in crate::agent_tui) fn check_images(
    extension: bool,
    existing: usize,
    attached: usize,
    accepts: bool,
) -> Result<(), String> {
    if !extension && (existing > 0 || attached > 0) && !accepts {
        return Err("当前模型不支持图片。请换用支持图片的模型，或去掉图片附件。".into());
    }
    Ok(())
}

fn mentions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = 0;
    while let Some(found) = text[cursor..].find('@') {
        let at = cursor + found;
        cursor = at + 1;
        if at > 0
            && !text[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace)
        {
            continue;
        }
        let rest = &text[at + 1..];
        if let Some(quoted) = rest.strip_prefix('"') {
            let Some(close) = quoted.find('"') else {
                continue;
            };
            if close > 0 {
                out.push(quoted[..close].to_owned());
            }
            cursor = at + 2 + close + 1;
            continue;
        }
        let end = rest
            .char_indices()
            .find(|(_, c)| c.is_whitespace() || "。，,！？?!".contains(*c))
            .map_or(rest.len(), |(j, _)| j);
        if end == 0 {
            continue;
        }
        out.push(rest[..end].to_owned());
        cursor = at + 1 + end;
    }
    out
}

pub(in crate::agent_tui) fn has_inline_mention(text: &str) -> bool {
    !mentions(text).is_empty()
}

impl Ui {
    pub(in crate::agent_tui) fn check_reclaimed_images(&self, text: &str) -> Result<(), String> {
        if !self.reclaim_paths {
            return Ok(());
        }
        if self.recovered_steer {
            if self.images.is_empty() || has_inline_mention(text) {
                return Err(self.locale.text("native.rewind.steer_paths"));
            }
            return Ok(());
        }
        // Only selections that will be revalidated by expand_references
        // can stay. Other paths could attach another copy of the image.
        let refs: Vec<_> = self
            .references
            .iter()
            .filter(|r| r.included(text))
            .cloned()
            .collect();
        if self.images.is_empty() || !mention_paths(text, &refs).is_empty() {
            return Err(self.locale.text("native.rewind.paths"));
        }
        Ok(())
    }
}

fn mention_paths(text: &str, refs: &[Reference]) -> Vec<String> {
    let mut excluded = HashSet::new();
    for reference in refs {
        let token = reference.token.trim_matches('"');
        if let Some(rest) = token.strip_prefix('@') {
            excluded.insert(rest.to_owned());
        }
    }
    mentions(text)
        .into_iter()
        .filter(|path| !excluded.contains(path))
        .collect()
}

pub(in crate::agent_tui) fn expand(
    session: &AgentSession,
    cwd: &str,
    refs: Vec<Reference>,
    text: String,
) -> Result<Attached, String> {
    let found = mention_paths(&text, &refs);
    if refs.is_empty() && found.is_empty() {
        return Ok(Attached::text_only(text));
    }
    let text = if refs.is_empty() {
        text
    } else {
        source::expand(session, cwd, refs, text)?
    };
    let root = Path::new(cwd)
        .canonicalize()
        .map_err(|_| "无法打开项目目录。".to_owned())?;
    let mut attached = Attached {
        text,
        images: Vec::new(),
        missing: Vec::new(),
        skipped: Vec::new(),
    };
    let mut seen = HashSet::new();
    for path in found {
        if !seen.insert(path.clone()) {
            continue;
        }
        if source::validate(&path).is_err() {
            attached.missing.push(format!("@{path}"));
            continue;
        }
        if std::fs::symlink_metadata(root.join(&path)).is_err() {
            attached.missing.push(format!("@{path}"));
            continue;
        }
        let full = match source::checked_path(session, &root, &path) {
            Ok(full) => full,
            Err(reason) => {
                attached
                    .skipped
                    .push(format!("@{path}（{}）", reason.trim_end_matches('。')));
                continue;
            }
        };
        if let Err(reason) = attach_file(&root, &path, &full, &mut attached) {
            attached.skipped.push(format!("@{path}（{reason}）"));
        }
    }
    Ok(attached)
}

fn attach_file(
    root: &Path,
    relative: &str,
    full: &Path,
    attached: &mut Attached,
) -> Result<(), &'static str> {
    let Ok(mut file) = source::open(root, Path::new(relative)) else {
        return Err("无法打开");
    };
    let Ok(meta) = file.metadata() else {
        return Err("无法读取");
    };
    if !meta.is_file() {
        return Err("不是普通文件");
    }
    if meta.len() == 0 {
        return Ok(());
    }
    let mut probe = Vec::new();
    if file
        .by_ref()
        .take(SNIFF_BYTES)
        .read_to_end(&mut probe)
        .is_err()
    {
        return Err("读取失败");
    }
    if let Some(mime) = kiana_core::mime::detect_supported_image_mime_type(&probe) {
        return attach_image(file, probe, meta.len(), &mime, &mut attached.images);
    }
    attach_text(file, probe, meta.len(), full, &mut attached.text)
}

fn attach_image(
    mut file: std::fs::File,
    mut bytes: Vec<u8>,
    total_bytes: u64,
    mime: &str,
    images: &mut Vec<Value>,
) -> Result<(), &'static str> {
    if total_bytes > MAX_IMAGE_BYTES {
        return Err("图片超过 32 MiB");
    }
    let budget = MAX_IMAGE_BYTES + 1 - bytes.len() as u64;
    if file.by_ref().take(budget).read_to_end(&mut bytes).is_err() {
        return Err("读取失败");
    }
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err("图片超过 32 MiB");
    }
    match kiana_core::image_process::process_image(&bytes, mime, None) {
        kiana_core::image_process::ProcessImageResult::Ok {
            data, mime_type, ..
        } => {
            images.push(json!({"type":"image","mimeType":mime_type,"data":data}));
            Ok(())
        }
        kiana_core::image_process::ProcessImageResult::Err { .. } => Err("图片无法处理"),
    }
}

fn attach_text(
    mut file: std::fs::File,
    mut bytes: Vec<u8>,
    total_bytes: u64,
    full: &Path,
    text: &mut String,
) -> Result<(), &'static str> {
    let budget = source::BYTES + 1 - bytes.len() as u64;
    if file.by_ref().take(budget).read_to_end(&mut bytes).is_err() {
        return Err("读取失败");
    }
    let clipped = bytes.len() > source::BYTES as usize;
    if bytes.contains(&0) {
        return Err("不是文本文件");
    }
    let mut cut_mid_line = false;
    if clipped {
        let stop = bytes[..source::BYTES as usize]
            .iter()
            .rposition(|b| *b == b'\n');
        cut_mid_line = stop.is_none() && bytes.get(source::BYTES as usize) != Some(&b'\n');
        bytes.truncate(stop.map_or(source::BYTES as usize, |i| i + 1));
    }
    let content = kiana_core::text::strip_bom(&String::from_utf8_lossy(&bytes));
    let mut lines = content.lines();
    let head: Vec<&str> = lines.by_ref().take(source::LINES).collect();
    let has_more = lines.next().is_some();
    let name = full.to_string_lossy();
    if name.contains('"') {
        return Err("路径含引号");
    }
    if !clipped && !has_more {
        text.push_str(&format!(
            "\n\n<file name=\"{name}\" content-bytes=\"{}\">\n{content}\n</file>",
            content.len()
        ));
        return Ok(());
    }
    let Ok((_, total_lines)) = kiana_tools::read::fingerprint_file_digest(full) else {
        return Err("读取失败");
    };
    let shown = head.len();
    let head = head.join("\n");
    if cut_mid_line {
        text.push_str(&format!(
            "\n\n<file name=\"{name}\" total-lines=\"{total_lines}\" total-bytes=\"{total_bytes}\" content-bytes=\"{}\">\n{head}\n</file>\n\n文件共 {total_lines} 行，这里只附了第 1 行的前 {} 字节，用 read 工具按行继续读。",
            head.len(),
            head.len()
        ));
        return Ok(());
    }
    text.push_str(&format!(
        "\n\n<file name=\"{name}\" total-lines=\"{total_lines}\" total-bytes=\"{total_bytes}\" content-bytes=\"{}\">\n{head}\n</file>\n\n文件共 {total_lines} 行，这里只附前 {shown} 行，用 read 工具按行继续读。",
        head.len()
    ));
    Ok(())
}

#[cfg(test)]
mod tests;
