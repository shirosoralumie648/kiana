use std::sync::Arc;

use kiana_core::config::{CONFIG_DIR_NAME, get_agent_dir};
use kiana_core::event_bus::{EventBus, create_event_bus};
use kiana_core::paths::{PathInputOptions, resolve_path};
use kiana_ext_api::types::{
    Extension, ExtensionRuntime, LoadError, LoadExtensionsResult, LoadWarning,
};

use super::discovery::{discover_extensions_in_dir, resolve_extension_entries};
use super::factory_cache::use_extension_cache_cwd;
use super::js_callbacks::current_engine;
use super::load_single::{initialize_rust_extension, load_extension};
use super::loader_messages::{failed_load_message, resolve_path_resolved};
use super::runtime_snapshot::{build_runtime, create_extension_runtime};
use super::runtime_state::shared_of;

// ===========================================================================
// 批量加载
// ===========================================================================

async fn load_extensions_internal(
    paths: &[String],
    cwd: &str,
    event_bus: Option<Arc<dyn EventBus>>,
    runtime: Option<Arc<ExtensionRuntime>>,
    use_cache: bool,
) -> LoadExtensionsResult {
    // 确保本线程存在 LocalSet 驱动（扩展里的 `spawn_local` 需要它）；返回值在此不使用。
    let _ = crate::runner::ensure_extension_local();
    // 缺省的事件总线 / runtime 各建一个：调用方可以传入共享实例（`kiana-resources` 传入
    // 它自己的 event bus），测试通常传 `None`。
    let event_bus = event_bus.unwrap_or_else(|| create_event_bus());
    let runtime = runtime.unwrap_or_else(create_extension_runtime);
    // 启用缓存时 `use_extension_cache_cwd` 返回 `{ cwd, generation }`：cwd 变化会清空缓存
    // 条目并把 generation +1（旧 token 失效）。本函数用 `token.cwd` 作为路径解析基准，
    // 使缓存作用域与实际加载使用的 cwd 一致。
    let cache_token = use_cache.then(|| use_extension_cache_cwd(cwd));
    let resolved_cwd = cache_token
        .as_ref()
        .map(|token| token.cwd.clone())
        .unwrap_or_else(|| resolve_path_resolved(cwd));

    let mut extensions: Vec<Extension> = Vec::new();
    let mut errors: Vec<LoadError> = Vec::new();

    // 串行加载：每个路径单独查询当前引擎（线程本地登记在两次迭代之间可能变化）；查不到
    // 时该路径记为错误而不是 panic。`extensions` 的顺序即输入顺序。
    for extension_path in paths {
        let engine = match current_engine() {
            Some(engine) => engine,
            None => {
                errors.push(LoadError {
                    path: extension_path.clone(),
                    error: failed_load_message("Extension runtime engine is not installed"),
                });
                continue;
            }
        };
        crate::generation_driver::start(&engine);
        let loaded = load_extension(
            &engine,
            extension_path,
            &resolved_cwd,
            Arc::clone(&event_bus),
            Arc::clone(&runtime),
            cache_token.as_ref(),
        )
        .await;
        match (loaded.extension, loaded.error) {
            (Some(extension), _) => extensions.push(extension),
            (None, Some(error)) => errors.push(LoadError {
                path: extension_path.clone(),
                error,
            }),
            (None, None) => {}
        }
    }

    LoadExtensionsResult {
        extensions,
        errors,
        // TS 的 `warnings` 恒为空数组（`loadExtensionsInternal` 的返回值）。
        warnings: Some(Vec::<LoadWarning>::new()),
        // 加载结束时的 runtime 快照：`shared_of` 找回同一份共享状态，快照里的闭包仍读写
        // 实时值（见模块文档「为什么字段是快照」）。
        runtime: build_runtime(&shared_of(&runtime)),
    }
}

/// 加载显式路径（不做发现、不用工厂缓存）。
///
/// TS: `loader.ts#loadExtensions`。串行加载；顺序即结果顺序与 handler 顺序。
///
/// - `paths`：扩展入口路径；相对路径按 `cwd` 解析，空列表返回空结果；
/// - `cwd`：解析基准；内部先解析成绝对路径（启用缓存时以缓存 token 的 `cwd` 为准）；
/// - `event_bus`：`None` 时新建（扩展的 `kiana.events` 订阅挂在这个总线上）；
/// - `runtime`：`None` 时新建；本函数**不绑定**动作（`bindCore` 属于 runner）。
///
/// 每条路径独立成败：失败进 `errors` 并继续加载后续路径，不会提前返回。
pub async fn load_extensions(
    paths: &[String],
    cwd: &str,
    event_bus: Option<Arc<dyn EventBus>>,
    runtime: Option<Arc<ExtensionRuntime>>,
) -> LoadExtensionsResult {
    load_extensions_internal(paths, cwd, event_bus, runtime, false).await
}

/// 同 [`load_extensions`]，但启用工厂缓存（命中时跳过模块体、仍重跑工厂）。
///
/// 缓存是线程本地的，作用域是 cwd：`factory_cache::use_extension_cache_cwd` 在 cwd 变化时
/// 清空条目并让旧 token 失效；因此同一线程、同一 cwd 下的重复批量加载复用模块求值结果，
/// 换 cwd 后重新导入。
///
/// TS: `loader.ts#loadExtensionsCached`。
pub async fn load_extensions_cached(
    paths: &[String],
    cwd: &str,
    event_bus: Option<Arc<dyn EventBus>>,
    runtime: Option<Arc<ExtensionRuntime>>,
) -> LoadExtensionsResult {
    load_extensions_internal(paths, cwd, event_bus, runtime, true).await
}

/// 从内联工厂函数建一个 `Extension`。
///
/// `extensionPath` 缺省 `"<inline>"`；`resolvedPath` 就是 `extensionPath`
/// （`<inline>` / `<inline:name>` / `builtin:name` 都不是文件路径）。`cwd` 先 `resolvePath`。
///
/// TS: `loader.ts#loadExtensionFromFactory`。
///
/// 返回 `Err(String)` 是失败原因原文（工厂 panic / `commit` 失败），**不带**
/// `Failed to load extension: ` 前缀——与 [`load_extensions`] 的错误聚合不同，
/// 调用方（如 `kiana-resources` 加载 `builtin:<name>`）把它直接作为 `LoadError.error`。
pub async fn load_extension_from_factory(
    factory: kiana_ext_api::types::ExtensionFactory,
    cwd: &str,
    event_bus: Arc<dyn EventBus>,
    runtime: Arc<ExtensionRuntime>,
    extension_path: Option<&str>,
) -> Result<Extension, String> {
    let extension_path = extension_path.unwrap_or("<inline>");
    let resolved_cwd = resolve_path_resolved(cwd);
    initialize_rust_extension(
        factory,
        extension_path,
        extension_path,
        &resolved_cwd,
        event_bus,
        runtime,
    )
    .await
}

/// 发现并加载标准位置的扩展（项目本地 → 全局 → 显式配置路径），不使用工厂缓存。
///
/// TS: `loader.ts#discoverAndLoadExtensions`。
///
/// - 发现顺序：`<cwd>/.kiana/extensions` → `<agentDir>/extensions` → `configured_paths`；
///   同一入口只加载一次（按 `resolve_path_resolved` 后的绝对路径去重，保留首次出现的顺序）。
/// - `agent_dir` 为 `None` 时用 `get_agent_dir()`；`event_bus` 为 `None` 时新建。
/// - 配置路径是目录时，优先取 `package.json` 的 `extensions` 声明 / `index.ts` / `index.js`，
///   都没有才扫描目录一层；不存在或不是目录的路径原样加入，由加载阶段报错。
/// - 内部调用 [`load_extensions`]，因此同样**不使用**工厂缓存。
pub async fn discover_and_load_extensions(
    configured_paths: &[String],
    cwd: &str,
    agent_dir: Option<&str>,
    event_bus: Option<Arc<dyn EventBus>>,
) -> LoadExtensionsResult {
    let resolved_cwd = resolve_path_resolved(cwd);
    let resolved_agent_dir = match agent_dir {
        Some(agent_dir) => resolve_path_resolved(agent_dir),
        None => resolve_path_resolved(&get_agent_dir().to_string_lossy()),
    };

    let mut all_paths: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    // 去重键是解析后的绝对路径：同一入口经多个来源只出现一次，`all_paths` 保留首次出现的
    // 顺序（三个来源的加载顺序因此确定）。加入的是原始 `path`，加载阶段会再解析一次。
    let mut add_paths = |paths: Vec<String>| {
        for path in paths {
            let resolved = resolve_path_resolved(&path);
            if seen.insert(resolved) {
                all_paths.push(path);
            }
        }
    };

    // 1. 项目本地：<cwd>/.kiana/extensions
    let local_extension_dir = std::path::Path::new(&resolved_cwd)
        .join(CONFIG_DIR_NAME)
        .join("extensions");
    add_paths(discover_extensions_in_dir(&local_extension_dir));

    // 2. 全局：<agentDir>/extensions
    let global_extension_dir = std::path::Path::new(&resolved_agent_dir).join("extensions");
    add_paths(discover_extensions_in_dir(&global_extension_dir));

    // 3. 显式配置路径
    for configured in configured_paths {
        let resolved = resolve_path(
            configured,
            &resolved_cwd,
            &PathInputOptions {
                normalize_unicode_spaces: true,
                ..PathInputOptions::default()
            },
        );
        if std::path::Path::new(&resolved).exists() && std::path::Path::new(&resolved).is_dir() {
            // 目录：先看 `package.json` 的 `extensions` 声明 / `index.ts` / `index.js`
            // （`resolve_extension_entries`），都没有才扫描一层 `.ts` / `.js` 入口。
            if let Some(entries) = resolve_extension_entries(std::path::Path::new(&resolved)) {
                add_paths(entries);
                continue;
            }
            add_paths(discover_extensions_in_dir(std::path::Path::new(&resolved)));
            continue;
        }
        // 文件或不存在的路径：原样加入，由 `load_extension` 在导入阶段报错。
        add_paths(vec![resolved]);
    }

    load_extensions(&all_paths, &resolved_cwd, event_bus, None).await
}
