//! 在预算截断前展开指令导入。路径检查和去重使用实际文件路径，正文保持未转义。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use url::Url;

use super::instructions::{
    InstructionFile, InstructionOrigin, InstructionsConfig, InstructionsResult, read_file, warning,
};

pub(super) fn expand_imports(
    result: &mut InstructionsResult,
    cwd: &str,
    agent_dir: &str,
    additional_dirs: &[String],
    config: &InstructionsConfig,
) {
    if !config.imports || config.max_import_depth == 0 || result.files.is_empty() {
        return;
    }

    let cwd = Path::new(cwd);
    let allowed_roots = allowed_roots(cwd, Path::new(agent_dir), additional_dirs, config);
    let roots = std::mem::take(&mut result.files);
    let canonical_roots: Vec<_> = roots
        .iter()
        .map(|file| {
            let path = Path::new(&file.path);
            path.canonicalize().unwrap_or_else(|_| path.to_owned())
        })
        .collect();
    // 预先登记 eager 根文件，保证前面的导入不会占用后面根文件的位置。
    let mut seen: HashSet<_> = canonical_roots.iter().cloned().collect();
    let mut active = HashMap::new();
    let mut stack = Vec::new();
    let mut imported = 0;
    let first_import_diagnostic = result.diagnostics.len();

    for (root, canonical_path) in roots.into_iter().zip(canonical_roots) {
        let source_path = PathBuf::from(&root.path);
        stack.push(Frame::new(root, source_path, canonical_path, result));
        active.insert(stack[0].canonical_path.clone(), 0);

        // 显式栈让用户配置的深度上限不受线程调用栈大小影响。
        while let Some(frame) = stack.last_mut() {
            let Some(import) = frame.imports.next() else {
                active.remove(&frame.canonical_path);
                stack.pop();
                continue;
            };
            let parent = &result.files[frame.file_index];
            let parent_path = parent.path.clone();
            let depth = parent.depth + 1;
            let message = if depth > config.max_import_depth {
                format!(
                    "Import depth limit ({}) exceeded at {parent_path}; skipped {import}",
                    config.max_import_depth
                )
            } else if config.max_import_files != 0 && imported == config.max_import_files {
                // 达到上限后只统计未尝试的指令，避免继续访问导入目标。
                let skipped = 1 + frame.imports.len();
                frame.imports = Vec::new().into_iter();
                format!(
                    "Import limit ({}) reached; skipped {skipped} import(s) from {parent_path}",
                    config.max_import_files
                )
            } else {
                match resolve_import(&import, &frame.source_path, &allowed_roots) {
                    Ok(None) => continue,
                    Err(reason) => format!("Import {import} in {parent_path} rejected: {reason}"),
                    Ok(Some((source_path, canonical_path))) => {
                        if let Some(&start) = active.get(&canonical_path) {
                            let mut cycle: Vec<_> = stack[start..]
                                .iter()
                                .map(|frame| result.files[frame.file_index].path.as_str())
                                .collect();
                            cycle.push(cycle[0]);
                            format!("Import cycle detected: {}", cycle.join(" -> "))
                        } else {
                            if !seen.contains(&canonical_path)
                                && let Some(file) =
                                    read_file(&canonical_path, Some(&mut result.diagnostics))
                            {
                                let mut file = InstructionFile::from_context_file(
                                    file,
                                    InstructionOrigin::Import,
                                );
                                file.path = display_path(&canonical_path);
                                file.import_parent = Some(parent_path);
                                file.depth = depth;
                                imported += 1;
                                seen.insert(canonical_path.clone());
                                active.insert(canonical_path.clone(), stack.len());
                                stack.push(Frame::new(file, source_path, canonical_path, result));
                            }
                            continue;
                        }
                    }
                }
            };

            result.diagnostics.push(warning(message, Some(parent_path)));
        }
    }

    let mut reported = HashSet::new();
    let mut index = 0;
    result.diagnostics.retain(|diagnostic| {
        index += 1;
        index <= first_import_diagnostic
            || reported.insert((
                diagnostic.kind,
                diagnostic.message.clone(),
                diagnostic.path.clone(),
            ))
    });
}

struct Frame {
    file_index: usize,
    source_path: PathBuf,
    canonical_path: PathBuf,
    imports: std::vec::IntoIter<String>,
}

impl Frame {
    fn new(
        file: InstructionFile,
        source_path: PathBuf,
        canonical_path: PathBuf,
        result: &mut InstructionsResult,
    ) -> Self {
        let imports = scan_imports(&file.content).into_iter();
        let file_index = result.files.len();
        result.files.push(file);
        Self {
            file_index,
            source_path,
            canonical_path,
            imports,
        }
    }
}

fn allowed_roots(
    cwd: &Path,
    agent_dir: &Path,
    additional_dirs: &[String],
    config: &InstructionsConfig,
) -> HashSet<PathBuf> {
    let project_root = cwd
        .ancestors()
        .find(|dir| fs::symlink_metadata(dir.join(".git")).is_ok())
        .unwrap_or(cwd);
    let managed_file = config
        .managed_file
        .as_deref()
        .filter(|path| !path.is_empty())
        .and_then(|path| local_path(path, cwd).ok());
    [
        project_root.to_owned(),
        cwd.to_owned(),
        agent_dir.to_owned(),
    ]
    .into_iter()
    .chain(
        additional_dirs
            .iter()
            .filter(|path| !path.is_empty())
            .filter_map(|path| local_path(path, cwd).ok()),
    )
    .chain(
        managed_file
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_owned),
    )
    .filter_map(|root| root.canonicalize().ok())
    .filter(|root| root.is_dir())
    .collect()
}

fn local_path(path: &str, base: &Path) -> Result<PathBuf, &'static str> {
    if path == "~" {
        return dirs::home_dir()
            .filter(|home| home.is_absolute())
            .ok_or("unresolvable path");
    }
    if let Some(relative) = path
        .strip_prefix("~/")
        .or_else(|| cfg!(windows).then(|| path.strip_prefix("~\\")).flatten())
    {
        let mut home = local_path("~", base)?.into_os_string();
        // 保留 home 前缀，避免额外的斜杠让 join 把后半段当成绝对路径。
        home.push("/");
        home.push(relative);
        return Ok(home.into());
    }
    Ok(base.join(path))
}

fn resolve_import(
    import: &str,
    source_path: &Path,
    allowed_roots: &HashSet<PathBuf>,
) -> Result<Option<(PathBuf, PathBuf)>, &'static str> {
    if !(cfg!(windows) && Path::new(import).is_absolute())
        && let Some(scheme) = url_scheme(import)
    {
        // 本地 file URL 先区分根外路径，但不作为可加载的导入。
        if scheme.eq_ignore_ascii_case("file")
            && let Ok(url) = Url::parse(import)
            && url.host_str().is_none_or(|host| host == "localhost")
            && let Ok(path) = url.to_file_path()
            && let Ok(path) = path.canonicalize()
            && !is_allowed(&path, allowed_roots)
        {
            return Err("outside allowed roots");
        }
        return Err("URL imports are not supported");
    }

    let base = source_path.parent().ok_or("unresolvable path")?;
    let source_path = local_path(import, base)?;
    let canonical_path = match source_path.canonicalize() {
        Ok(path) => path,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(_) => return Err("unresolvable path"),
    };
    if !is_allowed(&canonical_path, allowed_roots) {
        return Err("outside allowed roots");
    }
    let metadata = match canonical_path.metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("unresolvable path"),
    };
    if metadata.is_dir() {
        return Err("path is a directory");
    }
    if !metadata.is_file() {
        return Err("unresolvable path");
    }
    Ok(Some((source_path, canonical_path)))
}

fn url_scheme(path: &str) -> Option<&str> {
    let (scheme, _) = path.split_once(':')?;
    let mut bytes = scheme.bytes();
    (bytes.next()?.is_ascii_alphabetic()
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.')))
    .then_some(scheme)
}

fn is_allowed(path: &Path, allowed_roots: &HashSet<PathBuf>) -> bool {
    allowed_roots.iter().any(|root| path.starts_with(root))
}

fn display_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
            return format!("//{}", unc.replace('\\', "/"));
        }
        return path
            .strip_prefix(r"\\?\")
            .unwrap_or(&path)
            .replace('\\', "/");
    }
    path.into_owned()
}

fn scan_imports(content: &str) -> Vec<String> {
    let mut imports = Vec::new();
    let mut offset = 0;
    let mut boundary = true;
    while let Some(ch) = content[offset..].chars().next() {
        let tail = &content[offset..];
        if offset == 0 || matches!(content.as_bytes()[offset - 1], b'\n' | b'\r') {
            if let Some(end) = fenced_block_end(tail).or_else(|| html_block_end(tail)) {
                offset += end;
                boundary = true;
                continue;
            }
        }
        if let Some(comment) = tail.strip_prefix("<!--") {
            let end = comment.find("-->").map_or(tail.len(), |end| end + 7);
            boundary |= tail[..end].contains(['\r', '\n']);
            offset += end;
            continue;
        }

        let consumed = match ch {
            '@' if boundary => {
                if let Some(token) = import_token(&tail[1..]) {
                    let path = token.split('#').next().expect("import path");
                    imports.push(path.replace("\\ ", " "));
                    1 + token.len()
                } else {
                    1
                }
            }
            '`' => {
                let run = delimiter_len(tail, b'`');
                inline_code_end(&tail[run..], run).map_or(run, |end| run + end)
            }
            '\\' if tail[1..].starts_with(['\\', '`']) => 2,
            '<' => html_tag_end(tail).unwrap_or(1),
            _ => ch.len_utf8(),
        };
        boundary = ch.is_whitespace();
        offset += consumed;
    }
    imports
}

fn import_token(input: &str) -> Option<&str> {
    let first = input.chars().next()?;
    if !matches!(first, '.' | '/' | '~') && !first.is_alphanumeric() {
        return None;
    }
    let mut end = 0;
    while let Some(ch) = input[end..].chars().next() {
        let tail = &input[end..];
        if tail.starts_with("\\ ") {
            end += 2;
        } else if ch.is_whitespace()
            || (ch == '<' && (tail.starts_with("<!--") || html_tag_end(tail).is_some()))
        {
            break;
        } else if ch == '`' {
            let run = delimiter_len(tail, b'`');
            if inline_code_end(&tail[run..], run).is_some() {
                break;
            }
            end += run;
        } else {
            end += ch.len_utf8();
        }
    }
    Some(&input[..end])
}

fn delimiter_len(text: &str, delimiter: u8) -> usize {
    text.bytes().take_while(|&byte| byte == delimiter).count()
}

fn fence(line: &str) -> Option<(u8, usize, &str)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let delimiter = *trimmed.as_bytes().first()?;
    if !matches!(delimiter, b'`' | b'~') {
        return None;
    }
    let run = delimiter_len(trimmed, delimiter);
    (run >= 3).then(|| (delimiter, run, &trimmed[run..]))
}

fn fenced_block_end(text: &str) -> Option<usize> {
    let mut lines = text.split_inclusive('\n');
    let opening = lines.next()?;
    let (delimiter, run, info) = fence(opening)?;
    if delimiter == b'`' && info.contains('`') {
        return None;
    }
    let mut end = opening.len();
    for line in lines {
        end += line.len();
        if fence(line).is_some_and(|(closing, length, rest)| {
            closing == delimiter && length >= run && rest.trim().is_empty()
        }) {
            return Some(end);
        }
    }
    Some(text.len())
}

fn inline_code_end(text: &str, opening: usize) -> Option<usize> {
    let mut offset = 0;
    for (index, line) in text.split_inclusive('\n').enumerate() {
        if index != 0 && (line.trim().is_empty() || fence(line).is_some()) {
            break;
        }
        let mut rest = line;
        while let Some((prefix, ticks)) = rest.split_once('`') {
            let length = 1 + delimiter_len(ticks, b'`');
            let end = prefix.len() + length;
            if length == opening {
                return Some(offset + line.len() - rest.len() + end);
            }
            rest = &ticks[length - 1..];
        }
        offset += line.len();
    }
    None
}

fn html_tag_end(text: &str) -> Option<usize> {
    let tail = text.strip_prefix('<')?;
    let tag = tail.strip_prefix('/').unwrap_or(tail);
    let first = *tag.as_bytes().first()?;
    if !first.is_ascii_alphabetic() && !matches!(first, b'!' | b'?') {
        return None;
    }
    let mut quote = None;
    for (index, ch) in tail.char_indices() {
        match (quote, ch) {
            (Some(open), close) if open == close => quote = None,
            (None, '\'' | '"') => quote = Some(ch),
            (None, '>') => return Some(index + 2),
            (None, '<') => return None,
            _ => {}
        }
    }
    None
}

fn html_block_end(text: &str) -> Option<usize> {
    let trimmed = text.trim_start_matches(' ');
    let indent = text.len() - trimmed.len();
    if indent > 3 {
        return None;
    }
    let tag = trimmed.strip_prefix('<')?;
    let name: String = tag
        .trim_start_matches('/')
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    let after_name = &tag[usize::from(tag.starts_with('/')) + name.len()..];
    if !after_name.starts_with(|ch: char| ch.is_whitespace() || matches!(ch, '/' | '>')) {
        return None;
    }
    if matches!(name.as_str(), "script" | "pre" | "style" | "textarea") && !tag.starts_with('/') {
        let closing = format!("</{name}>");
        let end = trimmed
            .as_bytes()
            .windows(closing.len())
            .position(|window| window.eq_ignore_ascii_case(closing.as_bytes()))
            .map_or(trimmed.len(), |start| start + closing.len());
        return Some(
            indent
                + end
                + trimmed[end..]
                    .find('\n')
                    .map_or(trimmed.len() - end, |i| i + 1),
        );
    }
    const BLOCK_TAGS: &str = "address article aside base basefont blockquote body caption center col colgroup dd details dialog dir div dl dt fieldset figcaption figure footer form frame frameset h1 h2 h3 h4 h5 h6 head header hr html iframe legend li link main menu menuitem nav noframes ol optgroup option p param search section summary table tbody td tfoot th thead title tr track ul";
    BLOCK_TAGS
        .split_ascii_whitespace()
        .any(|tag| tag == name)
        .then(|| {
            text.split_inclusive('\n')
                .take_while(|line| !line.trim().is_empty())
                .map(str::len)
                .sum()
        })
}
