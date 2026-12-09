use std::rc::Rc;
use std::sync::Arc;

use kiana_core::event_bus::EventBus;
use kiana_core::paths::{PathInputOptions, resolve_path};
use kiana_core::timings::{TimingLabel, time};
use kiana_ext_api::types::{Extension, ExtensionApi, ExtensionRuntime};
use rquickjs::{Exception, Function, Object, Persistent, Promise, Value};

use crate::engine::{EngineResult, JsEngine};

use super::ApiCapabilityPolicy;
use super::api_entry::ApiEntry;
use super::api_events::next_entry_id;
use super::factory_cache::{self, ExtensionCacheToken};
use super::host_object::build_host_object;
use super::installation::{js_error_message, loader_for_engine};
use super::js_callbacks::JsCallback;
use super::js_promises::await_js_promise;
use super::live_extensions::register_live_extension;
use super::loader_messages::{failed_load_message, invalid_factory_message};
use super::runtime_state::shared_of;
use super::rust_api::{LoaderExtensionApi, create_extension};

/// 缓存里的 JS 工厂：模块体已执行过，只剩默认导出函数。
struct CachedJsFactory {
    callback: JsCallback,
}

impl Drop for CachedJsFactory {
    fn drop(&mut self) {
        // `clear_extension_cache()` / cwd 变化 / 进程退出都会丢弃缓存项；TS 靠 GC 回收函数，
        // Rust 必须在引擎持久槽里显式移除（否则每次 reload 泄漏一个 `Persistent`）。
        self.callback.release();
    }
}

// ===========================================================================
// 模块导入与工厂调用
// ===========================================================================

/// `loadExtensionModule` 的 Rust 形态：求值入口模块并取默认导出函数。
///
/// 缓存命中时**不重新执行模块体**（复用缓存的函数）；模块没有有效默认导出时
/// 返回 `None` 且不写缓存。
struct LoadedFactory {
    callback: JsCallback,
    /// 工厂来自缓存（持久槽由 `CachedJsFactory` 持有，不能在这里释放）。
    cached: bool,
}

/// 导入扩展入口模块并取默认导出函数；缓存命中时不重新执行模块体。
///
/// `Ok(None)` 表示模块已求值但没有函数形式的默认导出（此时不写缓存）；`Err` 是导入 /
/// 求值失败的文本（调用方会加 `Failed to load extension: ` 前缀）。
async fn load_extension_module(
    engine: &JsEngine,
    resolved_path: &str,
    cache_token: Option<&ExtensionCacheToken>,
) -> Result<Option<LoadedFactory>, String> {
    // 缓存命中：直接复用模块的默认导出函数，既不重新执行模块体，也不新增持久槽。
    if let Some(cached) = factory_cache::get_cached::<CachedJsFactory>(cache_token, resolved_path) {
        return Ok(Some(LoadedFactory {
            callback: cached.callback,
            cached: true,
        }));
    }

    let Some(loader) = loader_for_engine(engine) else {
        return Err("extension loader is not installed".to_string());
    };

    if resolved_path.contains("?v=") {
        return Err("Reserved extension module name".into());
    }
    let name = engine.scoped_module_name(resolved_path);
    let prepared = loader.prepare_extension_graph(name).await?;
    if engine.shutdown_token().is_cancelled() {
        return Err("Extension runtime was shut down".into());
    }

    let evaluated = engine.with_js_factory_deadline(
        |ctx| -> EngineResult<(Persistent<Promise<'static>>, Persistent<Object<'static>>)> {
            let module = loader.declare_prepared(&ctx, prepared)?;
            let (module, promise) = module.eval()?;
            let namespace = module.namespace()?;
            Ok((
                Persistent::save(&ctx, promise),
                Persistent::save(&ctx, namespace),
            ))
        },
    );
    loader.clear_preloaded();
    let (promise, namespace) = match evaluated {
        Ok(evaluated) => evaluated,
        Err(error) => return Err(js_error_message(engine, error)),
    };
    if let Err(error) = await_js_promise(engine, promise).await {
        return Err(error.message);
    }

    let callback = engine.with_js(|ctx| -> EngineResult<Option<JsCallback>> {
        let namespace = namespace.restore(&ctx).map_err(|error| {
            rquickjs::Error::new_from_js_message("module", "object", error.to_string())
        })?;
        let default: Value<'_> = namespace.get("default")?;
        let Some(function) = default.as_function().cloned() else {
            return Ok(None);
        };
        Ok(Some(JsCallback::new(&ctx, function)))
    });
    let callback = match callback {
        Ok(callback) => callback,
        Err(error) => return Err(js_error_message(engine, error)),
    };
    let mut stored_in_cache = false;
    if let Some(callback) = callback {
        // 只有 token 仍有效时才构造缓存项：`CachedJsFactory::drop` 会释放持久槽，临时构造
        // 后立刻丢弃会把刚登记的回调删掉。
        if factory_cache::is_current_cache_token(cache_token) {
            factory_cache::put_cached(
                cache_token,
                resolved_path,
                Rc::new(CachedJsFactory { callback }),
            );
            stored_in_cache = true;
        }
    }
    Ok(callback.map(|callback| LoadedFactory {
        callback,
        // 缓存持有同一个持久槽；本次加载结束后不能释放。
        cached: stored_in_cache,
    }))
}

/// 用后释放未缓存的工厂回调（TS 靠 GC；Rust 的持久槽必须显式移除）。
struct FactoryRelease {
    callback: JsCallback,
}

impl Drop for FactoryRelease {
    fn drop(&mut self) {
        self.callback.release();
    }
}

/// 执行一个 JS 工厂：建 `kiana` 对象、调用工厂、等待 Promise、commit / discard。
#[allow(clippy::too_many_arguments)]
async fn initialize_js_extension(
    engine: &JsEngine,
    factory: JsCallback,
    factory_cached: bool,
    capabilities: ApiCapabilityPolicy,
    extension_path: &str,
    resolved_path: &str,
    cwd: &str,
    event_bus: Arc<dyn EventBus>,
    runtime: Arc<ExtensionRuntime>,
) -> Result<Extension, String> {
    // 阶段：建 ApiEntry（loading）→ 在工厂 deadline 内建 host / `kiana` 对象并调用工厂 →
    // 把返回值统一包成 Promise 等待 → `commit()`（失败走 `discard()`）→ 登记 live 表。
    let extension = create_extension(extension_path, resolved_path);
    let shared = shared_of(&runtime);
    let entry_id = next_entry_id();
    let entry = ApiEntry::new(
        extension,
        Arc::clone(&runtime),
        entry_id,
        shared,
        event_bus,
        cwd.to_string(),
    );
    entry.set_js_capabilities(capabilities);
    // 未缓存的工厂在本次调用后不再需要；函数已在下面 `with_function` 里同步调用完成。
    // 注意 `then_some` 会**先**构造 `FactoryRelease`（随后立即 Drop 并释放回调）；
    // 必须用惰性的 `then`。
    let _release_factory = (!factory_cached).then(|| FactoryRelease { callback: factory });

    // 工厂加载的同步段使用 10 s 的 FACTORY_DEADLINE（设计文档 §2.7），而不是普通
    // `with_js` 的 100 ms 看门狗。
    let call = engine.with_js_factory_deadline(
        |ctx| -> EngineResult<Option<Persistent<Promise<'static>>>> {
            let host = build_host_object(&ctx, Rc::clone(&entry), entry_id)?;
            let api_object: Object<'_> = ctx.globals().get("__kiana_api")?;
            let make: Function<'_> = api_object.get("makeApi")?;
            let api: Value<'_> = make.call((host, extension_path))?;
            let value = factory
                .with_function(&ctx, |_ctx, function| function.call::<_, Value<'_>>((api,)))
                .map_err(|error| Exception::throw_message(&ctx, &error.message))??;
            // TS 的 `await factory(load.api)` 会 assimilate **任意 thenable**。只检查
            // `as_promise()` 会把 `{ then(resolve, reject) {...} }` 当同步成功；这里统一走
            // `Promise.resolve(value)`（普通值也在下一个 microtask 完成，与 `await` 一致）。
            let promise_object: Object<'_> = ctx.globals().get("Promise")?;
            let resolve: Function<'_> = promise_object.get("resolve")?;
            // `Promise.resolve` 需要 `this` 是构造函数（裸调用会抛 TypeError）。
            let promise: Promise<'_> =
                resolve.call((rquickjs::function::This(promise_object), value))?;
            Ok(Some(Persistent::save(&ctx, promise)))
        },
    );

    let promise = match call {
        Ok(promise) => promise,
        Err(error) => {
            let message = js_error_message(engine, error);
            entry.discard();
            return Err(message);
        }
    };
    if let Some(promise) = promise
        && let Err(error) = await_js_promise(engine, promise).await
    {
        entry.discard();
        return Err(error.message);
    }
    if let Err(message) = entry.commit() {
        entry.discard();
        return Err(message);
    }
    register_live_extension(&entry);
    time(
        &format!("{extension_path} factory"),
        TimingLabel::Extensions,
    );
    Ok(entry.extension.borrow().clone())
}

/// panic payload → 文本（`&str` / `String` / 其它）。
fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic".to_string()
    }
}

/// 执行一个 Rust 工厂（`ExtensionFactory`）：panic 视为 TS 的 throw。
pub(super) async fn initialize_rust_extension(
    factory: kiana_ext_api::types::ExtensionFactory,
    extension_path: &str,
    resolved_path: &str,
    cwd: &str,
    event_bus: Arc<dyn EventBus>,
    runtime: Arc<ExtensionRuntime>,
) -> Result<Extension, String> {
    use futures::FutureExt;

    // 阶段与 JS 版相同（建 entry → 调工厂 → commit/discard → 登记 live）；工厂是 Rust
    // 闭包，下面的两层 catch_unwind 分别对应「建 future 时 panic」与「future 轮询时 panic」。
    let extension = create_extension(extension_path, resolved_path);
    let shared = shared_of(&runtime);
    let entry_id = next_entry_id();
    let entry = ApiEntry::new(
        extension,
        Arc::clone(&runtime),
        entry_id,
        shared,
        event_bus,
        cwd.to_string(),
    );
    // `ExtensionFactory` 的冻结签名要求 `Arc<dyn ExtensionApi>`；该 trait 无 `Send`/`Sync` 超 trait
    //（`kiana-ext-api` 的文档：实现跑在单线程 LocalSet 上）。
    #[allow(clippy::arc_with_non_send_sync)]
    let api: Arc<dyn ExtensionApi> = Arc::new(LoaderExtensionApi::new(Rc::clone(&entry), entry_id));
    // TS 的 `await factory(load.api)` 把**同步 throw** 和 future 的 rejection 放进同一个
    // try/catch；Rust 的工厂可能在返回 future 之前 panic，因此两层都要兜住。
    let future = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| factory(api))) {
        Ok(future) => future,
        Err(payload) => {
            entry.discard();
            return Err(panic_payload_message(payload.as_ref()));
        }
    };
    let outcome = std::panic::AssertUnwindSafe(future).catch_unwind().await;
    if let Err(payload) = outcome {
        entry.discard();
        return Err(panic_payload_message(payload.as_ref()));
    }
    if let Err(message) = entry.commit() {
        entry.discard();
        return Err(message);
    }
    register_live_extension(&entry);
    time(
        &format!("{extension_path} factory"),
        TimingLabel::Extensions,
    );
    Ok(entry.extension.borrow().clone())
}

/// 单条路径的加载结果（与 TS 的 `{ extension, error }` 对应）。
pub(super) struct SingleLoad {
    pub(super) extension: Option<Extension>,
    pub(super) error: Option<String>,
}

pub(super) async fn load_extension(
    engine: &JsEngine,
    extension_path: &str,
    cwd: &str,
    event_bus: Arc<dyn EventBus>,
    runtime: Arc<ExtensionRuntime>,
    cache_token: Option<&ExtensionCacheToken>,
) -> SingleLoad {
    // 单条路径的完整流水线：解析路径 → 模块导入（缓存命中时跳过模块体）→ 执行工厂。
    // 失败折算成一条 `SingleLoad { extension: None, error }`：导入 / 工厂错误加
    // `Failed to load extension: ` 前缀，缺默认导出用固定的 `Extension does not export …`。
    let resolved_path = resolve_path(
        extension_path,
        cwd,
        &PathInputOptions {
            normalize_unicode_spaces: true,
            ..PathInputOptions::default()
        },
    );

    let factory = match load_extension_module(engine, &resolved_path, cache_token).await {
        Ok(factory) => factory,
        Err(message) => {
            return SingleLoad {
                extension: None,
                error: Some(failed_load_message(&message)),
            };
        }
    };
    time(
        &format!("{extension_path} module import"),
        TimingLabel::Extensions,
    );

    let Some(factory) = factory else {
        return SingleLoad {
            extension: None,
            error: Some(invalid_factory_message(extension_path)),
        };
    };

    let Some(loader) = loader_for_engine(engine) else {
        return SingleLoad {
            extension: None,
            error: Some(failed_load_message("extension loader is not installed")),
        };
    };
    match initialize_js_extension(
        engine,
        factory.callback,
        factory.cached,
        loader.api_capabilities(),
        extension_path,
        &resolved_path,
        cwd,
        event_bus,
        runtime,
    )
    .await
    {
        Ok(extension) => SingleLoad {
            extension: Some(extension),
            error: None,
        },
        Err(message) => SingleLoad {
            extension: None,
            error: Some(failed_load_message(&message)),
        },
    }
}
