//! 主题发现与加载（调 `kiana-tui::theme` 的 `loadThemeFromPath`）。
//!
//! TS: `packages/coding-agent/src/core/resource-loader.ts` 的
//! `loadThemes` / `loadThemesFromDir` / `loadThemeFromFile`。
//!
//! 诊断级别是 `warning`（与 additional 主题路径的 `error` 不同）；
//! 目录里的符号链接先 `statSync` 判断是否普通文件，失败则静默跳过。
//!
//! # 负责的边界
//! 只负责“找文件 + 调 `kiana-tui::theme` 的加载函数 + 把失败转成 warning 诊断”。同名去重
//! （首见保留）与 override 都在调用方 `DefaultResourceLoader::update_themes_from_paths`
//! 完成；本模块不修改已加载的主题，也不写文件系统。
//!
//! # 执行流程
//! 1. `include_defaults` 为真时先扫 `agent_dir/themes` 与 `cwd/.kiana/themes`（全局在前）；
//! 2. 再按 `paths` 顺序逐条处理：不存在 → warning；目录 → 扫描；`.json` 文件 → 加载；
//!    其它 → warning；
//! 3. 每个条目失败只产生一条 warning，不中断后续条目；函数本身不返回 `Result`。
//!
//! # 注意事项
//! - 本模块的诊断统一是 `DiagnosticKind::Warning`；调用方 `reload` 还会为“additional
//!   主题路径不存在”另补 `Error` 诊断（`loader/mod.rs` 第 23 步），两者不要混淆。
//! - 目录内的顺序按文件名排序，同名主题去重的胜者依赖这个顺序（测试
//!   `themes_load_in_node_readdir_name_order` 锁定）。

use std::path::Path;
use std::sync::Arc;

use indexmap::IndexMap;
use kiana_core::diagnostics::{
    DiagnosticKind, ResourceCollision, ResourceDiagnostic, ResourceType,
};
use kiana_core::source_info::{PathMetadata, SourceInfo};
use kiana_tui::TerminalColorMode;
use kiana_tui::terminal_image::{
    CapabilityOverrides, TerminalCapabilities, detect_capabilities, get_terminal_color_mode,
};
use kiana_tui::theme::{Theme, load_theme_from_path};

use super::source_info_map::{self, node_fs_error_message, resolve_resource_path};
use super::{DefaultResourceLoader, ResourceLoaderError, read_lock, write_lock};

/// `loadThemes` 的结果。
#[derive(Debug, Clone, Default)]
pub struct ThemesLoadResult {
    /// 已加载的主题（目录顺序 + 显式路径顺序）。
    pub themes: Vec<Arc<Theme>>,
    /// 诊断（`warning`）。
    pub diagnostics: Vec<ResourceDiagnostic>,
}

fn warning(message: impl Into<String>, path: &str) -> ResourceDiagnostic {
    ResourceDiagnostic {
        kind: DiagnosticKind::Warning,
        message: message.into(),
        path: Some(path.to_string()),
        collision: None,
    }
}

/// 加载主题路径列表。TS: `resource-loader.ts#loadThemes`。
///
/// - `include_defaults` 时先扫 `agentDir/themes` 与 `cwd/.kiana/themes`。
/// - 每条路径：不存在 → `theme path does not exist`；目录 → [`load_themes_from_dir`]；
///   以 `.json` 结尾的文件 → [`load_theme_from_file`]；其它 → `theme path is not a json file`。
/// - `stat` 失败 → 用 Node `error.message`（`EACCES: permission denied, stat '<path>'`）
///   作为 `warning` 的 message。
///
/// 路径一律先经 `resolve_resource_path`（展开 `~`、转换 `file://`、trim）；合成路径原样
/// 保留。`include_defaults` 为真时先扫 `agent_dir/themes`、再扫 `cwd/.kiana/themes`；
/// `reload` 走的是 `include_defaults = false`（默认目录已由包管理器发现并并入 `paths`）。
/// 本函数**不**做同名去重，去重由调用方随后执行。
pub fn load_themes(
    cwd: &str,
    agent_dir: &str,
    paths: &[String],
    include_defaults: bool,
    color_mode: TerminalColorMode,
) -> ThemesLoadResult {
    let mut themes: Vec<Arc<Theme>> = Vec::new();
    let mut diagnostics: Vec<ResourceDiagnostic> = Vec::new();

    if include_defaults {
        let config_dir =
            crate::loader::source_info_map::join_path(cwd, kiana_core::config::CONFIG_DIR_NAME);
        let default_dirs = [
            crate::loader::source_info_map::join_path(agent_dir, "themes"),
            crate::loader::source_info_map::join_path(&config_dir, "themes"),
        ];
        for dir in &default_dirs {
            load_themes_from_dir(dir, &mut themes, &mut diagnostics, color_mode);
        }
    }

    for path in paths {
        let resolved = resolve_resource_path(cwd, path);
        if !Path::new(&resolved).exists() {
            diagnostics.push(warning("theme path does not exist", &resolved));
            continue;
        }

        match std::fs::metadata(&resolved) {
            Ok(stat) => {
                if stat.is_dir() {
                    load_themes_from_dir(&resolved, &mut themes, &mut diagnostics, color_mode);
                } else if stat.is_file() && resolved.ends_with(".json") {
                    load_theme_from_file(&resolved, &mut themes, &mut diagnostics, color_mode);
                } else {
                    diagnostics.push(warning("theme path is not a json file", &resolved));
                }
            }
            Err(error) => {
                diagnostics.push(warning(
                    node_fs_error_message(&error, "stat", &resolved),
                    &resolved,
                ));
            }
        }
    }

    ThemesLoadResult {
        themes,
        diagnostics,
    }
}

/// 扫描一个主题目录。TS: `resource-loader.ts#loadThemesFromDir`。
///
/// 不存在则直接返回；`readdirSync` 失败 → `warning`（message 为 Node `error.message`，
/// 如 `EACCES: permission denied, scandir '<dir>'`，path 为目录）。
///
/// 条目先按 `file_name` 排序再逐个处理；非普通文件（含目录与断链符号链接）静默跳过，名字
/// 不以 `.json` 结尾的也跳过（区分大小写）。`file_type()` 本身失败时只跳过该条目，不产生
/// 诊断。函数不递归进入子目录。
pub fn load_themes_from_dir(
    dir: &str,
    themes: &mut Vec<Arc<Theme>>,
    diagnostics: &mut Vec<ResourceDiagnostic>,
    color_mode: TerminalColorMode,
) {
    if !Path::new(dir).exists() {
        return;
    }

    // TS 的 `readdirSync` 一次性返回全部条目：迭代中途出错时整个调用抛错，
    // 已读到的条目一个也不处理（Node 文案用 `scandir`）。
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries.collect::<Result<Vec<_>, _>>(),
        Err(error) => Err(error),
    };
    let mut entries = match entries {
        Ok(entries) => entries,
        Err(error) => {
            diagnostics.push(warning(node_fs_error_message(&error, "scandir", dir), dir));
            return;
        }
    };
    // Node 的 `readdirSync`（libuv `uv_fs_scandir`）按文件名（strcmp）排序后返回；
    // `std::fs::read_dir` 是 getdents 原始顺序。主题顺序与 `dedupeThemes` 的胜者
    // 都取决于这个顺序。
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        let mut is_file = file_type.is_file();
        if file_type.is_symlink() {
            match std::fs::metadata(entry.path()) {
                Ok(stat) => is_file = stat.is_file(),
                Err(_) => continue,
            }
        }
        if !is_file {
            continue;
        }
        if !name.ends_with(".json") {
            continue;
        }
        let file_path = crate::loader::source_info_map::join_path(dir, &name);
        load_theme_from_file(&file_path, themes, diagnostics, color_mode);
    }
}

/// 加载单个主题文件。TS: `resource-loader.ts#loadThemeFromFile`。
///
/// 解析失败 → `warning`，message 是 `kiana-tui::theme` 的 `ThemeError` 文案（直接使用其
/// Display，避免外层再包装一层）。`kiana_tui::theme` 的读取错误已经按 Node 的
/// `ENOENT: no such file or directory, open '<path>'` 形式生成（`node_fs_read_error`），
/// 这里**不要**再用 `std::io::Error` 的 Display 覆盖。
///
/// 成功时把 `Arc<Theme>` 追加到 `themes`（与 getter 共享同一实例）；失败时只追加一条
/// warning，不影响调用方继续处理其它文件。`Some(color_mode)` 指定 Theme 使用的终端色彩
/// 模式，`None` 时由 `kiana-tui::theme` 取终端默认值。
pub fn load_theme_from_file(
    file_path: &str,
    themes: &mut Vec<Arc<Theme>>,
    diagnostics: &mut Vec<ResourceDiagnostic>,
    color_mode: TerminalColorMode,
) {
    match load_theme_from_path(Path::new(file_path), Some(color_mode)) {
        Ok(theme) => themes.push(theme),
        Err(error) => diagnostics.push(warning(error.to_string(), file_path)),
    }
}

/// `getThemes()` 的返回值。TS: `resource-loader.ts#ResourceLoader.getThemes`。
///
/// 兼作 `themes_override` 的输入/输出。override 之后：有 `source_path` 的主题先查扩展来源
/// 与 metadata；查不到且自身没有 `source_info` 时退回默认推断——这一步会对路径做 `stat`，
/// 路径不存在会让整个 `reload` 返回 [`ResourceLoaderError::Io`]。
#[derive(Debug, Clone, Default)]
pub struct ThemesResult {
    /// 主题（`Arc` 共享，与 TS 的对象引用一致）。
    pub themes: Vec<Arc<Theme>>,
    /// 诊断。
    pub diagnostics: Vec<ResourceDiagnostic>,
}

/// `themesOverride`。入参已按 name 去重；返回后重新回填 `source_info`（见 [`ThemesResult`]）。
pub type ThemesOverride = Box<dyn Fn(ThemesResult) -> ThemesResult>;

impl DefaultResourceLoader {
    pub(super) fn reload_themes(
        &self,
        enabled_themes: Vec<String>,
        cli_enabled_themes: Vec<String>,
        metadata_by_path: &IndexMap<String, PathMetadata>,
    ) -> Result<(), ResourceLoaderError> {
        let theme_paths = if self.no_themes {
            source_info_map::merge_paths(
                &self.cwd,
                &cli_enabled_themes,
                &self.additional_theme_paths,
            )
        } else {
            let mut combined = cli_enabled_themes;
            combined.extend(enabled_themes);
            source_info_map::merge_paths(&self.cwd, &combined, &self.additional_theme_paths)
        };
        write_lock(&self.state).last_theme_paths = theme_paths.clone();
        let extension_theme_source_infos =
            read_lock(&self.state).extension_theme_source_infos.clone();
        let themes_result = self.update_themes_from_paths(
            &theme_paths,
            Some(metadata_by_path),
            &extension_theme_source_infos,
        )?;
        let mut theme_diagnostics = themes_result.diagnostics;
        for path in &self.additional_theme_paths {
            let resolved = self.resolve_resource_path(path);
            if !Path::new(&resolved).exists()
                && !theme_diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.path.as_deref() == Some(resolved.as_str()))
            {
                theme_diagnostics.push(ResourceDiagnostic {
                    kind: DiagnosticKind::Error,
                    message: "Theme path does not exist".to_string(),
                    path: Some(resolved),
                    collision: None,
                });
            }
        }
        {
            let mut state = write_lock(&self.state);
            state.themes = themes_result.themes;
            state.theme_diagnostics = theme_diagnostics;
        }
        Ok(())
    }

    /// `updateThemesFromPaths(themePaths, metadataByPath?)`。
    ///
    /// 加载前先算终端能力：`detect_capabilities(&mut || false)` 跳过 tmux 超链接探测（主题
    /// 构造只需要真彩开关），再叠加 settings 里的 capability override。加载结果按 name 去重
    /// （首见保留，`None` 记为 `"unnamed"`），然后才调用 override。override 之后为有
    /// `source_path` 的主题回填 `source_info`；查不到且自身没有 `source_info` 时退回默认
    /// 推断，该推断会对路径做 `stat`，失败即返回错误。
    pub(super) fn update_themes_from_paths(
        &self,
        theme_paths: &[String],
        metadata_by_path: Option<&IndexMap<String, PathMetadata>>,
        extra_source_infos: &IndexMap<String, SourceInfo>,
    ) -> Result<ThemesResult, ResourceLoaderError> {
        let themes_result = if self.no_themes && theme_paths.is_empty() {
            ThemesResult::default()
        } else {
            // 主题构造只需要 trueColor，跳过无关的 tmux hyperlink 探测。
            let capabilities = apply_capability_overrides(
                detect_capabilities(&mut || false),
                &self.settings_manager.get_terminal_capability_overrides(),
            );
            let color_mode = get_terminal_color_mode(capabilities);
            let loaded = load_themes(&self.cwd, &self.agent_dir, theme_paths, false, color_mode);
            let deduped = dedupe_themes(loaded.themes);
            ThemesResult {
                themes: deduped.themes,
                diagnostics: {
                    let mut diagnostics = loaded.diagnostics;
                    diagnostics.extend(deduped.diagnostics);
                    diagnostics
                },
            }
        };
        let resolved = match &self.themes_override {
            Some(themes_override) => themes_override(themes_result),
            None => themes_result,
        };
        let mut themes = Vec::with_capacity(resolved.themes.len());
        for theme in resolved.themes {
            if let Some(source_path) = theme.source_path() {
                let source_path = source_path.to_string_lossy().into_owned();
                if let Some(source_info) = source_info_map::find_source_info_for_path(
                    &self.cwd,
                    &self.agent_dir,
                    &source_path,
                    Some(extra_source_infos),
                    metadata_by_path,
                )? {
                    theme.set_source_info(Some(source_info));
                } else if theme.source_info().is_none() {
                    let source_info = source_info_map::get_default_source_info_for_path(
                        &self.cwd,
                        &self.agent_dir,
                        &source_path,
                    )?;
                    theme.set_source_info(Some(source_info));
                }
            }
            themes.push(theme);
        }
        Ok(ThemesResult {
            themes,
            diagnostics: resolved.diagnostics,
        })
    }
}

/// `{...detectCapabilities(() => false), ...overrides}`：`Some` 的字段覆盖探测结果，`None`
/// 的字段保留原值。
fn apply_capability_overrides(
    capabilities: TerminalCapabilities,
    overrides: &CapabilityOverrides,
) -> TerminalCapabilities {
    let mut capabilities = capabilities;
    if let Some(images) = overrides.images {
        capabilities.images = images;
    }
    if let Some(true_color) = overrides.true_color {
        capabilities.true_color = true_color;
    }
    if let Some(hyperlinks) = overrides.hyperlinks {
        capabilities.hyperlinks = hyperlinks;
    }
    capabilities
}

/// `dedupeThemes(themes)`：按 `name ?? "unnamed"` 去重（首见保留）。
/// TS: `resource-loader.ts#dedupeThemes`。
///
/// `name()` 为 `None` 的主题统一记为 `"unnamed"`；没有 `source_path` 的主题在冲突诊断里用
/// `"<builtin>"` 占位。
fn dedupe_themes(themes: Vec<Arc<Theme>>) -> ThemesResult {
    let mut seen: IndexMap<String, Arc<Theme>> = IndexMap::new();
    let mut diagnostics: Vec<ResourceDiagnostic> = Vec::new();
    for theme in themes {
        let name = theme.name().unwrap_or("unnamed").to_string();
        let source_path = theme
            .source_path()
            .map(|path| path.to_string_lossy().into_owned());
        match seen.get(&name) {
            Some(existing) => {
                let winner_path = existing
                    .source_path()
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "<builtin>".to_string());
                diagnostics.push(ResourceDiagnostic {
                    kind: DiagnosticKind::Collision,
                    message: format!("name \"{name}\" collision"),
                    path: source_path.clone(),
                    collision: Some(ResourceCollision {
                        resource_type: ResourceType::Theme,
                        name,
                        winner_path,
                        loser_path: source_path.unwrap_or_else(|| "<builtin>".to_string()),
                        winner_source: None,
                        loser_source: None,
                    }),
                });
            }
            None => {
                seen.insert(name, theme);
            }
        }
    }
    ThemesResult {
        themes: seen.into_values().collect(),
        diagnostics,
    }
}
