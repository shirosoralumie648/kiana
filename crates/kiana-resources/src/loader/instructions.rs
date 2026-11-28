//! 解析项目指令设置，并为资源加载器收集指令原文和诊断。
//!
//! 原文按加载顺序应用单文件和总预算，字节数以去掉 BOM 的 UTF-8 为准。转义只在派生
//! 系统提示视图时发生，便于其他调用方复用原文。加载结果是内存快照，不写入会话文件。

use std::borrow::Cow;
use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use globset::{GlobBuilder, GlobMatcher};
use kiana_config::trust::manager::PROJECT_INSTRUCTION_FILE_CANDIDATES;
use kiana_core::diagnostics::{DiagnosticKind, ResourceDiagnostic};
use kiana_core::paths::{PathInputOptions, canonicalize_path, resolve_path};
use kiana_core::text::strip_bom;
use kiana_ext_api::system_prompt::ContextFile;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::footer_data_provider::find_git_paths;
use crate::skills::prompt::escape_xml;

use super::AgentsFilesResult;
use super::instruction_imports::expand_imports;
use super::source_info_map::{basename, dirname, join_path, node_error_to_string};

/// 系统提示视图采用的转义方式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstructionEscape {
    /// 转义路径并中和正文里的项目指令闭合定界符。
    #[default]
    Xml,
    /// 保留旧视图的路径和正文。
    Off,
}

impl InstructionEscape {
    /// 中和正文里的项目指令闭合定界符，保留其余 Markdown。
    pub fn escape_content(self, content: &str) -> Cow<'_, str> {
        match self {
            Self::Xml if content.contains("</project_instructions") => {
                Cow::Owned(content.replace("</project_instructions", "&lt;/project_instructions"))
            }
            _ => Cow::Borrowed(content),
        }
    }
}

/// 从 `Settings::raw("instructions")` 读出的项目指令设置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructionsConfig {
    /// 是否发现指令文件。
    pub enabled: bool,
    /// 每个目录按此优先级选择第一个可读候选。
    pub files: Vec<String>,
    /// 每个目录在候选之后追加的相对路径。
    pub project_files: Vec<String>,
    /// 显式配置的管理指令文件路径。
    pub managed_file: Option<String>,
    /// 总预算，单位为解码后的 UTF-8 字节，`0` 表示不限。
    pub max_bytes: usize,
    /// 单文件预算，单位为解码后的 UTF-8 字节，`0` 表示不限。
    pub max_file_bytes: usize,
    /// 一次加载最多导入的文件数，`0` 表示不限。
    pub max_import_files: usize,
    /// 是否处理指令文件中的导入。
    pub imports: bool,
    /// 导入深度上限，根文件深度为 `0`，上限为 `0` 时关闭导入。
    pub max_import_depth: usize,
    /// 是否按需发现子目录指令。
    pub include_subdirectories: bool,
    /// 是否在追加目录中发现指令。
    pub additional_directories: bool,
    /// 排除指令文件的 glob 配置。
    pub exclude: Vec<String>,
    /// 是否要求项目受信才加载项目指令。
    pub require_trust: bool,
    /// 提示视图的转义方式。
    pub escape: InstructionEscape,
}

impl Default for InstructionsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            files: PROJECT_INSTRUCTION_FILE_CANDIDATES
                .map(str::to_owned)
                .into(),
            project_files: Vec::new(),
            managed_file: None,
            max_bytes: 32_768,
            max_file_bytes: 4_194_304,
            max_import_files: 64,
            imports: true,
            max_import_depth: 5,
            include_subdirectories: true,
            additional_directories: false,
            exclude: Vec::new(),
            require_trust: true,
            escape: InstructionEscape::Xml,
        }
    }
}

impl InstructionsConfig {
    /// 逐字段解析设置。缺省和未知字段无需诊断，类型错误只回退对应字段。
    /// 路径数组的元素类型正确时，单独忽略不符合路径约束的元素。
    pub fn from_raw(raw: Option<&Value>) -> (Self, Vec<ResourceDiagnostic>) {
        let mut config = Self::default();
        let Some(raw) = raw else {
            return (config, Vec::new());
        };
        let Some(raw) = raw.as_object() else {
            return (
                config,
                vec![warning("Invalid instructions value; using default", None)],
            );
        };

        let mut diagnostics = Vec::new();
        macro_rules! read_fields {
            ($($key:literal => $field:ident),+ $(,)?) => {
                $(read_field(raw, $key, &mut config.$field, &mut diagnostics);)+
            };
        }
        read_fields!(
            "enabled" => enabled,
            "files" => files,
            "projectFiles" => project_files,
            "managedFile" => managed_file,
            "maxBytes" => max_bytes,
            "maxFileBytes" => max_file_bytes,
            "maxImportFiles" => max_import_files,
            "imports" => imports,
            "maxImportDepth" => max_import_depth,
            "includeSubdirectories" => include_subdirectories,
            "additionalDirectories" => additional_directories,
            "exclude" => exclude,
            "requireTrust" => require_trust,
            "escape" => escape,
        );
        for (key, paths, is_valid) in [
            ("files", &mut config.files, is_file_name as fn(&str) -> bool),
            ("projectFiles", &mut config.project_files, |path: &str| {
                relative_instruction_path(path).is_some()
            }),
        ] {
            paths.retain(|path| {
                if is_valid(path) {
                    return true;
                }
                diagnostics.push(warning(
                    format!("Ignored instruction file pattern {path:?} in instructions.{key}"),
                    None,
                ));
                false
            });
        }
        (config, diagnostics)
    }
}

fn read_field<T: DeserializeOwned>(
    raw: &Map<String, Value>,
    key: &str,
    field: &mut T,
    diagnostics: &mut Vec<ResourceDiagnostic>,
) {
    if let Some(value) = raw.get(key) {
        match T::deserialize(value) {
            Ok(value) => *field = value,
            Err(_) => diagnostics.push(warning(
                format!("Invalid instructions.{key} value; using default"),
                None,
            )),
        }
    }
}

fn is_file_name(path: &str) -> bool {
    !path.contains(['/', '\\', '\0'])
        && matches!(
            Path::new(path).components().next(),
            Some(Component::Normal(_))
        )
}

fn relative_instruction_path(path: &str) -> Option<PathBuf> {
    let bytes = path.as_bytes();
    if path.starts_with(['/', '\\'])
        || path.contains('\0')
        || (bytes.get(1) == Some(&b':') && bytes[0].is_ascii_alphabetic())
    {
        return None;
    }

    // 先消去目录内的 `..`，避免拼接后的路径通过符号链接再回退到意外的位置。
    let mut relative = PathBuf::new();
    let path = path.replace('\\', "/");
    for component in Path::new(&path).components() {
        match component {
            Component::Normal(name) => relative.push(name),
            Component::CurDir => {}
            Component::ParentDir if relative.pop() => {}
            _ => return None,
        }
    }
    matches!(relative.components().next(), Some(Component::Normal(_))).then_some(relative)
}

pub(super) fn warning(message: impl Into<String>, path: Option<String>) -> ResourceDiagnostic {
    ResourceDiagnostic {
        kind: DiagnosticKind::Warning,
        message: message.into(),
        path,
        collision: None,
    }
}

/// 指令进入加载结果的来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstructionOrigin {
    /// 管理指令文件。
    Managed,
    /// 用户的 agent 配置目录。
    User,
    /// cwd 及其祖先目录。
    Project,
    /// 显式追加的目录。
    AdditionalDir,
    /// 由另一份指令文件导入。
    Import,
    /// 读取项目文件时发现的子目录指令。
    Subdirectory,
}

/// 一个指令文件的未转义视图，包括加载来源与解码后的字节计数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructionFile {
    /// 使用 `/` 分隔的绝对路径。
    pub path: String,
    /// 有损 UTF-8 解码并去除 BOM 后的正文。
    pub content: String,
    /// 发现此文件的来源。
    pub origin: InstructionOrigin,
    /// 直接导入此文件的父指令路径，根文件为空。
    pub import_parent: Option<String>,
    /// 实际载入的解码字节数。
    pub bytes: usize,
    /// 截断前的解码字节数。
    pub original_bytes: usize,
    /// 正文是否因预算缩短。
    pub truncated: bool,
    /// 导入深度，根文件为 `0`。
    pub depth: usize,
}

impl InstructionFile {
    pub(super) fn from_context_file(file: ContextFile, origin: InstructionOrigin) -> Self {
        let bytes = file.content.len();
        Self {
            path: file.path,
            content: file.content,
            origin,
            import_parent: None,
            bytes,
            original_bytes: bytes,
            truncated: false,
            depth: 0,
        }
    }

    fn truncate_to_budget(
        &mut self,
        available: usize,
        budget: usize,
        scope: &str,
        diagnostics: &mut Vec<ResourceDiagnostic>,
    ) {
        let total = self.bytes;
        if total <= available {
            return;
        }

        self.bytes = self.content.floor_char_boundary(available);
        self.content.truncate(self.bytes);
        self.truncated = true;
        let path = &self.path;
        let loaded = self.bytes;
        diagnostics.push(warning(
            format!(
                "Loaded only {loaded} of {total} bytes from {path} under the {budget}-byte {scope} instruction budget"
            ),
            Some(path.clone()),
        ));
    }

    fn prompt_file(&self, escape: InstructionEscape) -> ContextFile {
        // 原始视图统一分隔符，提示视图沿用旧加载器的本地路径格式。
        let path = if cfg!(windows) {
            self.path.replace('/', "\\")
        } else {
            self.path.clone()
        };
        match escape {
            InstructionEscape::Xml => ContextFile {
                path: escape_xml(&path),
                content: escape.escape_content(&self.content).into_owned(),
            },
            InstructionEscape::Off => ContextFile {
                path,
                content: self.content.clone(),
            },
        }
    }
}

/// 一次加载的原文与诊断快照，文件按送入提示的顺序排列。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstructionsResult {
    /// 已载入的原始指令文件。
    pub files: Vec<InstructionFile>,
    /// 配置、读取和预算警告，供资源面板等调用方展示。
    pub diagnostics: Vec<ResourceDiagnostic>,
}

impl InstructionsResult {
    fn deduplicate_diagnostics(&mut self) {
        let mut seen = HashSet::new();
        self.diagnostics.retain(|diagnostic| {
            seen.insert((
                diagnostic.kind,
                diagnostic.message.clone(),
                diagnostic.path.clone(),
            ))
        });
    }

    fn apply_budgets(&mut self, config: &InstructionsConfig) {
        let mut remaining = (config.max_bytes != 0).then_some(config.max_bytes);
        for (index, file) in self.files.iter_mut().enumerate() {
            if remaining == Some(0) {
                let skipped = &self.files[index..];
                let count = skipped.len();
                let mut paths = skipped
                    .iter()
                    .take(5)
                    .map(|file| file.path.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                if count > 5 {
                    paths.push_str(&format!(", ...and {} more", count - 5));
                }
                self.diagnostics.push(warning(
                    format!(
                        "Project instruction budget exhausted ({} bytes); skipped {count} file(s): {paths}",
                        config.max_bytes
                    ),
                    Some(skipped[0].path.clone()),
                ));
                self.files.truncate(index);
                break;
            }

            if config.max_file_bytes != 0 {
                file.truncate_to_budget(
                    config.max_file_bytes,
                    config.max_file_bytes,
                    "per-file",
                    &mut self.diagnostics,
                );
            }
            if let Some(remaining) = &mut remaining {
                file.truncate_to_budget(
                    *remaining,
                    config.max_bytes,
                    "project",
                    &mut self.diagnostics,
                );
                // 字符边界回退留下的余额仍可供下一份文件使用。
                *remaining -= file.bytes;
            }
        }
    }

    pub(super) fn prompt_view(&self, escape: InstructionEscape) -> AgentsFilesResult {
        AgentsFilesResult {
            agents_files: self
                .files
                .iter()
                .map(|file| file.prompt_file(escape))
                .collect(),
        }
    }
}

/// 沿用用户目录和项目祖先链的发现规则，按最终顺序扣减预算并收集诊断。
pub(super) fn load_root_instructions(
    cwd: &str,
    agent_dir: &str,
    additional_dirs: &[String],
    project_trusted: bool,
    mut config: InstructionsConfig,
    mut diagnostics: Vec<ResourceDiagnostic>,
) -> InstructionsResult {
    let project_files: Vec<PathBuf> = config
        .project_files
        .iter()
        .filter_map(|path| relative_instruction_path(path))
        .collect();
    let excludes = compile_excludes(&config, &mut diagnostics);
    let include = |path: &Path| !is_excluded(path, Path::new(cwd), &excludes);
    let mut seen_paths = HashSet::new();
    let mut files = Vec::new();
    if let Some(path) = config.managed_file.as_mut().filter(|path| !path.is_empty()) {
        *path = resolve_path(path, cwd, &PathInputOptions::default());
        if let Some(file) = read_file(&*path, None) {
            seen_paths.insert(file.path.clone());
            files.push(InstructionFile::from_context_file(
                file,
                InstructionOrigin::Managed,
            ));
        } else {
            diagnostics.push(warning(
                format!("Managed instructions file could not be read: {path}"),
                Some(path.clone()),
            ));
        }
    }
    let mut read_dir = |dir: &str, origin, shadowed: Option<&str>| {
        let mut files = Vec::new();
        if let Some(file) = first_candidate(dir, &config.files, &include, Some(&mut diagnostics))
            && shadowed.is_none_or(|path| {
                join_path(&canonicalize_path(dir), &basename(&file.path)) != path
            })
            && seen_paths.insert(file.path.clone())
        {
            files.push(InstructionFile::from_context_file(file, origin));
        }
        for path in &project_files {
            let path = Path::new(dir).join(path).to_string_lossy().into_owned();
            if !seen_paths.contains(&path)
                && include(Path::new(&path))
                && let Some(file) = read_file(path, Some(&mut diagnostics))
            {
                seen_paths.insert(file.path.clone());
                files.push(InstructionFile::from_context_file(file, origin));
            }
        }
        files
    };

    files.extend(read_dir(agent_dir, InstructionOrigin::User, None));
    let project_dirs = Path::new(cwd)
        .ancestors()
        .filter(|dir| *dir != Path::new(agent_dir));
    let load_project = !config.require_trust || project_trusted;
    if load_project {
        let shadowed = find_shadowed_candidate(cwd, &config.files, &include);
        // 先从 cwd 向上去重，再按目录组反转，使同目录额外文件始终跟在主候选后。
        let project_dirs: Vec<_> = project_dirs
            .map(|dir| {
                read_dir(
                    &dir.to_string_lossy(),
                    InstructionOrigin::Project,
                    shadowed.as_deref(),
                )
            })
            .collect();
        files.extend(project_dirs.into_iter().rev().flatten());
    } else {
        // 仅检查文件是否存在，避免为诊断读取未受信任的指令正文。
        let mut skipped = HashSet::new();
        let is_candidate = |path: &Path| include(path) && path.is_file();
        for path in project_dirs.flat_map(|dir| {
            config
                .files
                .iter()
                .map(|name| dir.join(name))
                .find(|path| is_candidate(path))
                .into_iter()
                .chain(
                    project_files
                        .iter()
                        .map(|name| dir.join(name))
                        .filter(|path| is_candidate(path)),
                )
        }) {
            let path = path.to_string_lossy().into_owned();
            if !seen_paths.contains(&path) && skipped.insert(path.clone()) {
                diagnostics.push(warning(
                    format!(
                        "Project instructions skipped because the project is not trusted: {path}"
                    ),
                    Some(path),
                ));
                if skipped.len() == 5 {
                    break;
                }
            }
        }
    }
    if config.additional_directories {
        for dir in additional_dirs {
            let source_dir = resolve_path(dir, cwd, &PathInputOptions::default());
            let Some(dir) = Path::new(&source_dir)
                .canonicalize()
                .ok()
                .filter(|dir| dir.is_dir())
            else {
                diagnostics.push(warning(
                    format!("Additional instruction directory not found: {source_dir}"),
                    Some(source_dir),
                ));
                continue;
            };
            let dir = if cfg!(windows) {
                canonicalize_path(&source_dir)
            } else {
                dir.to_string_lossy().into_owned()
            };
            let include = |path: &Path| {
                include(path)
                    && path
                        .file_name()
                        .is_some_and(|name| include(&Path::new(&source_dir).join(name)))
            };
            if let Some(file) =
                first_candidate(&dir, &config.files, include, Some(&mut diagnostics))
                && seen_paths.insert(file.path.clone())
            {
                files.push(InstructionFile::from_context_file(
                    file,
                    InstructionOrigin::AdditionalDir,
                ));
            }
        }
    }
    if cfg!(windows) {
        for file in &mut files {
            file.path = file.path.replace('\\', "/");
        }
    }
    let mut result = InstructionsResult { files, diagnostics };
    if load_project {
        expand_imports(&mut result, cwd, agent_dir, additional_dirs, &config);
    } else {
        // 空 cwd 不贡献导入根。追加目录先按实际 cwd 解析，再与用户、管理目录一起参与导入。
        let additional_dirs: Vec<_> = additional_dirs
            .iter()
            .filter(|dir| !dir.is_empty())
            .map(|dir| resolve_path(dir, cwd, &PathInputOptions::default()))
            .collect();
        expand_imports(&mut result, "", agent_dir, &additional_dirs, &config);
    }
    result.apply_budgets(&config);
    result.deduplicate_diagnostics();
    result
}

/// 按调用方给出的目录顺序发现子目录指令，每批重新计算预算。
pub(super) fn load_nested_instructions(
    cwd: &str,
    agent_dir: &str,
    additional_dirs: &[String],
    dirs: &[PathBuf],
    config: &InstructionsConfig,
) -> InstructionsResult {
    let mut result = InstructionsResult::default();
    let Ok(project_dir) = Path::new(cwd).canonicalize() else {
        return result;
    };
    let excludes = compile_excludes(config, &mut result.diagnostics);
    let include = |path: &Path| {
        path.canonicalize()
            .map_or(true, |path| path.starts_with(&project_dir))
            && !is_excluded(path, Path::new(cwd), &excludes)
    };
    let mut seen_dirs = HashSet::new();
    let mut seen_paths = HashSet::new();
    let project_files: Vec<_> = config
        .project_files
        .iter()
        .filter_map(|path| relative_instruction_path(path))
        .collect();

    for dir in dirs {
        let Ok(dir) = project_dir.join(dir).canonicalize() else {
            continue;
        };
        let Ok(relative) = dir.strip_prefix(&project_dir) else {
            continue;
        };
        if relative.as_os_str().is_empty() || !dir.is_dir() {
            continue;
        }
        let source_dir = Path::new(cwd).join(relative);
        if !seen_dirs.insert(dir) {
            continue;
        }
        let candidate = first_candidate(
            &source_dir.to_string_lossy(),
            &config.files,
            &include,
            Some(&mut result.diagnostics),
        );
        let extras = project_files.iter().filter_map(|path| {
            let path = source_dir.join(path);
            if include(&path) {
                read_file(path, Some(&mut result.diagnostics))
            } else {
                None
            }
        });
        for mut file in candidate.into_iter().chain(extras) {
            let path = PathBuf::from(&file.path);
            let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
            if seen_paths.insert(canonical) {
                if cfg!(windows) {
                    file.path = file.path.replace('\\', "/");
                }
                result.files.push(InstructionFile::from_context_file(
                    file,
                    InstructionOrigin::Subdirectory,
                ));
            }
        }
    }
    expand_imports(&mut result, cwd, agent_dir, additional_dirs, config);
    result.apply_budgets(config);
    result.deduplicate_diagnostics();
    result
}

fn compile_excludes(
    config: &InstructionsConfig,
    diagnostics: &mut Vec<ResourceDiagnostic>,
) -> Vec<GlobMatcher> {
    config
        .exclude
        .iter()
        .filter_map(
            |pattern| match GlobBuilder::new(pattern).literal_separator(false).build() {
                Ok(glob) => Some(glob.compile_matcher()),
                Err(error) => {
                    diagnostics.push(warning(
                        format!("Invalid instruction exclude pattern {pattern}: {error}"),
                        None,
                    ));
                    None
                }
            },
        )
        .collect()
}

fn is_excluded(path: &Path, cwd: &Path, excludes: &[GlobMatcher]) -> bool {
    if excludes.is_empty() {
        return false;
    }
    let relative = path.strip_prefix(cwd).ok();
    let canonical = path.canonicalize().ok();
    excludes.iter().any(|matcher| {
        matcher.is_match(path)
            || relative.is_some_and(|path| matcher.is_match(path))
            || canonical
                .as_ref()
                .is_some_and(|path| matcher.is_match(path))
    })
}

fn first_candidate(
    dir: &str,
    files: &[String],
    include: impl Fn(&Path) -> bool,
    mut diagnostics: Option<&mut Vec<ResourceDiagnostic>>,
) -> Option<ContextFile> {
    files
        .iter()
        .map(|name| join_path(dir, name))
        .filter(|path| include(Path::new(path)))
        .find_map(|path| read_file(path, diagnostics.as_deref_mut()))
}

pub(super) fn read_file(
    path: impl AsRef<Path>,
    diagnostics: Option<&mut Vec<ResourceDiagnostic>>,
) -> Option<ContextFile> {
    let path = path.as_ref();
    // 先检查文件类型，以免遇到 FIFO 时等待写端，或把目录误报为读取失败。
    let (result, operation) = match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => (std::fs::read(path), "open"),
        Ok(_) => return None,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return None;
        }
        Err(error) => (Err(error), "stat"),
    };
    match result {
        Ok(bytes) => Some(ContextFile {
            path: path.to_string_lossy().into_owned(),
            content: strip_bom(&String::from_utf8_lossy(&bytes)),
        }),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => {
            if let Some(diagnostics) = diagnostics {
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
    }
}

fn find_shadowed_candidate(
    cwd: &str,
    files: &[String],
    include: impl Fn(&Path) -> bool,
) -> Option<String> {
    let git_paths = find_git_paths(Path::new(cwd))?;
    let common_git_dir = canonicalize_path(&git_paths.common_git_dir.to_string_lossy());
    let worktree_root = canonicalize_path(&git_paths.repo_dir.to_string_lossy());
    let main_repo_root = dirname(&common_git_dir);
    // 与旧加载器使用同一字符串前缀和 git 目录检查，只有嵌套 linked worktree 会遮蔽。
    if !worktree_root.starts_with(&format!("{main_repo_root}{}", std::path::MAIN_SEPARATOR))
        || canonicalize_path(&join_path(&main_repo_root, ".git")) != common_git_dir
    {
        return None;
    }
    // 探测只决定遮蔽关系，沿祖先链实际读取时才产生诊断。
    let candidate = first_candidate(&worktree_root, files, include, None)?;
    Some(join_path(&main_repo_root, &basename(&candidate.path)))
}
