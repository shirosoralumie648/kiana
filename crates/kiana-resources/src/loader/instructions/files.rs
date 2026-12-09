use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::path::{Component, Path, PathBuf};

use globset::{GlobBuilder, GlobMatcher};
use kiana_core::diagnostics::ResourceDiagnostic;
use kiana_core::text::strip_bom;
use kiana_ext_api::system_prompt::ContextFile;

use super::super::source_info_map::node_error_to_string;
use super::warning;

const MAX_INSTRUCTION_FILE_BYTES: u64 = 4 * 1024 * 1024;
const TEXT_EXTENSIONS: &[&str] = &[
    "md", "markdown", "mdx", "rst", "adoc", "txt", "text", "org", "log", "csv", "tsv", "json",
    "jsonc", "yaml", "yml", "toml", "ini", "cfg", "conf", "xml", "html", "htm", "css", "scss",
    "sql", "proto", "sh", "bash", "zsh", "fish", "ps1", "bat", "rs", "py", "js", "jsx", "mjs",
    "cjs", "ts", "tsx", "c", "h", "cc", "cpp", "hpp", "cs", "go", "java", "kt", "kts", "lua", "rb",
    "php", "swift", "ex", "exs", "scala", "zig", "gradle",
];

pub(in crate::loader) struct InstructionExcludes {
    cwd: PathBuf,
    canonical_cwd: Option<PathBuf>,
    matchers: Vec<GlobMatcher>,
}

impl InstructionExcludes {
    pub(in crate::loader) fn new(
        cwd: &str,
        patterns: &[String],
        diagnostics: &mut Vec<ResourceDiagnostic>,
    ) -> Self {
        let cwd = PathBuf::from(cwd);
        let canonical_cwd = cwd.canonicalize().ok();
        let cwd = absolute_lexical_path(&cwd).unwrap_or(cwd);
        let matchers = patterns
            .iter()
            .filter_map(|pattern| {
                match GlobBuilder::new(pattern).literal_separator(false).build() {
                    Ok(glob) => Some(glob.compile_matcher()),
                    Err(error) => {
                        diagnostics.push(warning(
                            format!("Invalid instruction exclude pattern {pattern}: {error}"),
                            None,
                        ));
                        None
                    }
                }
            })
            .collect();
        Self {
            cwd,
            canonical_cwd,
            matchers,
        }
    }

    pub(in crate::loader) fn matches(&self, path: &Path, canonical: Option<&Path>) -> bool {
        if self.matchers.is_empty() {
            return false;
        }
        let lexical = absolute_lexical_path(path);
        let resolved;
        let canonical = if canonical.is_some() {
            canonical
        } else {
            resolved = path.canonicalize().ok();
            resolved.as_deref()
        };
        let variants = std::iter::once(path)
            .chain(lexical.as_deref())
            .chain(canonical);
        for candidate in variants {
            let relative = candidate.strip_prefix(&self.cwd).ok();
            let canonical_relative = self
                .canonical_cwd
                .as_deref()
                .and_then(|cwd| candidate.strip_prefix(cwd).ok());
            let mut paths = std::iter::once(candidate)
                .chain(relative)
                .chain(canonical_relative);
            if paths.any(|path| self.matchers.iter().any(|m| m.is_match(path))) {
                return true;
            }
        }
        false
    }
}

pub(in crate::loader) fn absolute_lexical_path(path: &Path) -> Option<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in std::path::absolute(path).ok()?.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            _ => normalized.push(component.as_os_str()),
        }
    }
    Some(normalized)
}

pub(in crate::loader) fn is_sensitive_path(path: &Path) -> bool {
    if path
        .components()
        .any(|component| component.as_os_str().eq_ignore_ascii_case("sessions"))
    {
        return true;
    }
    path.file_name().is_some_and(|name| {
        let name = name.to_string_lossy().to_ascii_lowercase();
        matches!(name.as_str(), "auth.json" | "mcp-auth.json" | ".env")
            || name.starts_with(".env.")
            || name.ends_with(".key")
            || name.ends_with(".pem")
    })
}

fn is_text_path(path: &Path) -> bool {
    path.extension().is_none_or(|extension| {
        TEXT_EXTENSIONS.contains(&extension.to_string_lossy().to_ascii_lowercase().as_str())
    })
}

pub(in crate::loader) fn read_file(
    path: impl AsRef<Path>,
    diagnostics: Option<&mut Vec<ResourceDiagnostic>>,
) -> Option<ContextFile> {
    let path = path.as_ref();
    let canonical = match path.canonicalize() {
        Ok(canonical) => canonical,
        Err(error) => return report_io_error(path, "stat", error, diagnostics),
    };
    read_canonical_file(path, &canonical, diagnostics)
}

pub(in crate::loader) fn read_canonical_file(
    path: &Path,
    canonical: &Path,
    diagnostics: Option<&mut Vec<ResourceDiagnostic>>,
) -> Option<ContextFile> {
    // 先检查文件类型，以免遇到 FIFO 时等待写端，或把目录误报为读取失败。
    let metadata = match fs::metadata(canonical) {
        Ok(metadata) if metadata.is_file() => metadata,
        Ok(_) => return None,
        Err(error) => return report_io_error(path, "stat", error, diagnostics),
    };
    let reject = |diagnostics: Option<&mut Vec<_>>, reason: &str| {
        let path = path.to_string_lossy().into_owned();
        if let Some(diagnostics) = diagnostics {
            diagnostics.push(warning(
                format!("Instruction file {path} rejected: {reason}"),
                Some(path),
            ));
        }
        None
    };
    if is_sensitive_path(path) || is_sensitive_path(canonical) {
        return reject(diagnostics, "sensitive credential or session path");
    }
    if !is_text_path(path) || !is_text_path(canonical) {
        return reject(diagnostics, "unsupported text file extension");
    }
    let oversized = || format!("exceeds the {MAX_INSTRUCTION_FILE_BYTES}-byte read limit");
    if metadata.len() > MAX_INSTRUCTION_FILE_BYTES {
        return reject(diagnostics, &oversized());
    }

    // 多取一个字节用于拒绝读取期间增长或不报告元数据长度的文件。
    let max_read_bytes = MAX_INSTRUCTION_FILE_BYTES + 1;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    if let Err(error) =
        File::open(canonical).and_then(|file| file.take(max_read_bytes).read_to_end(&mut bytes))
    {
        return report_io_error(path, "open", error, diagnostics);
    }
    if bytes.len() as u64 > MAX_INSTRUCTION_FILE_BYTES {
        return reject(diagnostics, &oversized());
    }
    if bytes.contains(&0) {
        return reject(diagnostics, "contains NUL bytes");
    }
    Some(ContextFile {
        path: path.to_string_lossy().into_owned(),
        content: strip_bom(&String::from_utf8_lossy(&bytes)),
    })
}

fn report_io_error(
    path: &Path,
    operation: &str,
    error: io::Error,
    diagnostics: Option<&mut Vec<ResourceDiagnostic>>,
) -> Option<ContextFile> {
    if !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
        && let Some(diagnostics) = diagnostics
    {
        let path = path.to_string_lossy().into_owned();
        let message = node_error_to_string(&error, operation, &path);
        tracing::warn!("Warning: Could not read {path}: {message}");
        diagnostics.push(warning(
            format!("Instruction file could not be read: {path}"),
            Some(path),
        ));
    }
    None
}
