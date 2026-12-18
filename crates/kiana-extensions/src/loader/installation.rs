use std::cell::RefCell;
use std::rc::{Rc, Weak as RcWeak};

use rquickjs::Object;

use crate::engine::{EngineResult, JsEngine, JsErrorKind, take_exception};

use super::api_events::{API_ENTRIES, JS_SUBSCRIPTIONS, release_generation_subscriptions};
use super::host_actions::handle_set_model;
use super::host_exec::handle_exec;
use super::js_callbacks::{current_engine, register_current_engine, unregister_current_engine};
#[cfg(feature = "tui")]
use super::js_renderers::{RENDERER_REGISTRY, release_generation_renderers};
use super::loader_impl::{ExtensionLoader, LoaderConfig};
use super::project_trust::{DIALOG_TOKENS, PROJECT_TRUST_UI_HANDLERS, handle_project_trust_ui};
use super::provider_oauth::{clear_oauth_ui_handlers, handle_oauth_ui};
use super::resolver::{ModuleResolver, ResolverOptions};

// ===========================================================================
// 安装（`js/api.js` + 模块 loader 接线）
// ===========================================================================

/// `js/api.js` 源。
const API_JS: &str = include_str!("../../js/api.js");

thread_local! {
    /// 当前引擎的模块 loader（`load_extensions` 的模块导入入口）；与引擎成对登记。
    static CURRENT_LOADERS: RefCell<Vec<(RcWeak<JsEngine>, ExtensionLoader)>> =
        const { RefCell::new(Vec::new()) };
}

/// 安装扩展加载器与 `js/api.js`（幂等）。
///
/// 顺序（`docs/wiki/reference/spec/design-extension-runtime.md` §9.2）：`install_intl` → `engine::install`
/// （prelude）→ `js_host::install`（Node 全局）→ 本函数 → `virtual_modules::install`。
/// 本函数把 [`ExtensionLoader`] 装到引擎的 runtime 上（`Runtime::set_loader` 只有一份），
/// 并把 `js/api.js` 求值进全局；`virtual_modules::install` 的导入环需要这个 loader 已就位，
/// 因此本函数**先于**它调用（虚拟模块的源在这里登记，`virtual_modules::install` 会重复登记，
/// 幂等）。
///
/// 参数是 `Rc<JsEngine>`：回调闭包只保存 `u64` id，真正的 `Persistent` 寄存在引擎的持久槽里；
/// 引擎地址必须稳定（`Rc` 在堆上），否则线程本地的登记会悬垂。调用方在**本代存活期间**持有
/// 同一个 `Rc`（当前由 `crate::Generation` 在装配时建立；登记本身是 `Weak`）；`/reload`
/// 销毁旧代后引擎随之释放。
///
/// 具体安装内容：虚拟模块源码登记、`ExtensionLoader`（模块解析 + TS 转译）、`js/api.js`
/// 求值，以及四个 host kind（`loader.setModel` / `loader.exec` / `loader.projectTrustUi` /
/// `loader.oauth`）。
///
/// 必须在 `with_js` 之外调用。同一引擎重复调用是 no-op（只把它恢复为当前引擎）；新引擎
/// 调用会登记为当前引擎。线程上已有存活引擎时（同一线程的第二个宿主），不清空全局扩展
/// 登记——那些条目属于仍在运行的引擎（TS 的多个 `ResourceLoader` 互不影响）。只有登记的
/// 存活引擎为空时（装配第一代 / 上一代已全部销毁）才清理残留（旧一代的回调随其 `Drop`
/// 清理，调用方应先 `invalidate` 并按 §2.8 销毁旧代）。
pub fn install(engine: Rc<JsEngine>) -> EngineResult<()> {
    install_with_host_config(engine, &super::js_host::JsHostConfig::default())
}

/// Install the loader with capabilities already approved by the embedding host.
pub fn install_with_host_config(
    engine: Rc<JsEngine>,
    config: &super::js_host::JsHostConfig,
) -> EngineResult<()> {
    if is_installed(&engine) {
        register_current_engine(&engine);
        return Ok(());
    }
    let loader = prepare_install(&engine, config)?;
    publish_install(&engine, loader);
    Ok(())
}

pub(crate) fn prepare_install(
    engine: &JsEngine,
    config: &super::js_host::JsHostConfig,
) -> EngineResult<ExtensionLoader> {
    // 虚拟模块的源先登记到引擎（幂等；`virtual_modules::install` 也会做）。
    crate::virtual_modules::register_module_sources(engine)?;
    let virtual_fs = crate::virtual_modules::virtual_fs();
    let loader = ExtensionLoader::new(LoaderConfig::new(virtual_fs));
    loader.set_api_capabilities(super::ApiCapabilityPolicy::from_js_host(config));
    if !config.is_trusted_compatibility() {
        loader.restrict_module_reads(config.capabilities.clone());
    }
    for (name, source) in engine.module_sources() {
        // TypeBox imports resolve through VirtualFs, including cycles. Adding
        // the same files to declare_all compiles transitive imports again.
        // Keep the public re-export shims and any differing host source.
        if name.starts_with("typebox/build/") && virtual_fs.lookup(&name) == Some(source.as_bytes())
        {
            continue;
        }
        loader.register_source(name, source);
    }
    loader.install_on(
        engine,
        ModuleResolver::new(ResolverOptions {
            extension_dir: None,
            virtual_fs,
        }),
    );
    engine.with_js(|ctx| -> EngineResult<()> {
        loader.install(&ctx)?;
        Ok(())
    })?;
    engine.eval_script::<()>(API_JS, "<api.js>")?;
    engine.register_host_kind("loader.setModel", handle_set_model);
    engine.register_host_kind("loader.exec", handle_exec);
    engine.register_host_kind("loader.projectTrustUi", handle_project_trust_ui);
    engine.register_host_kind("loader.oauth", handle_oauth_ui);
    Ok(loader)
}

pub(crate) fn publish_install(engine: &Rc<JsEngine>, loader: ExtensionLoader) {
    let replacing_last = current_engine().is_none();
    // 只在「登记里已无存活引擎」时清表：同线程还有另一个宿主时，这些条目属于它，
    // 清掉会破坏仍在运行的扩展（见上方文档）。
    if replacing_last {
        JS_SUBSCRIPTIONS.with(|subscriptions| subscriptions.borrow_mut().clear());
        API_ENTRIES.with(|entries| entries.borrow_mut().clear());
        #[cfg(feature = "tui")]
        RENDERER_REGISTRY.with(|registry| registry.borrow_mut().clear());
        PROJECT_TRUST_UI_HANDLERS.with(|handlers| handlers.borrow_mut().clear());
        clear_oauth_ui_handlers();
        DIALOG_TOKENS.with(|tokens| tokens.borrow_mut().clear());
    }

    register_current_engine(engine);
    CURRENT_LOADERS.with(|cell| {
        let mut loaders = cell.borrow_mut();
        loaders.retain(|(weak, _)| {
            weak.upgrade()
                .is_some_and(|candidate| !Rc::ptr_eq(&candidate, engine))
        });
        loaders.push((Rc::downgrade(engine), loader));
    });
}

pub(crate) fn uninstall(engine: &Rc<JsEngine>) {
    let owner = engine.context_id();
    release_generation_subscriptions(owner);
    #[cfg(feature = "tui")]
    release_generation_renderers(owner);
    unregister_current_engine(engine);
    let _ = CURRENT_LOADERS.try_with(|cell| {
        cell.borrow_mut().retain(|(weak, _)| {
            weak.upgrade()
                .is_some_and(|candidate| !Rc::ptr_eq(&candidate, engine))
        });
    });
}

/// `js/api.js` 是否已安装（`globalThis.__kiana_api` 存在）。
pub fn is_installed(engine: &JsEngine) -> bool {
    engine.with_js(|ctx| {
        matches!(
            ctx.globals().get::<_, Option<Object>>("__kiana_api"),
            Ok(Some(_))
        )
    })
}

pub(super) fn loader_for_engine(engine: &JsEngine) -> Option<ExtensionLoader> {
    CURRENT_LOADERS.with(|cell| {
        cell.borrow()
            .iter()
            .rev()
            .find(|(weak, _)| {
                weak.upgrade()
                    .is_some_and(|candidate| std::ptr::eq(candidate.as_ref(), engine))
            })
            .map(|(_, loader)| loader.clone())
    })
}

/// 把 `rquickjs::Error` 物化成 TS 的 `error.message` 文本。
pub(super) fn js_error_message(engine: &JsEngine, error: rquickjs::Error) -> String {
    if matches!(error, rquickjs::Error::Exception) {
        engine
            .with_js(|ctx| take_exception(&ctx, JsErrorKind::Host))
            .message
    } else {
        error.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExtensionHost, loader::loader_impl::ModuleKind};

    #[tokio::test(flavor = "current_thread")]
    async fn typebox_uses_the_virtual_files_once_per_host_generation() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut host = ExtensionHost::new().unwrap();
                for generation in 0..2 {
                    if generation == 1 {
                        host.reload().unwrap();
                    }
                    let engine = host.engine();
                    let loader = loader_for_engine(engine).unwrap();
                    assert!(loader.source("typebox").is_some());
                    for name in [
                        "typebox/build/index.mjs",
                        "typebox/build/compile/index.mjs",
                        "typebox/build/value/index.mjs",
                    ] {
                        assert_eq!(
                            loader.prepare(name).unwrap().kind(),
                            ModuleKind::VirtualFile
                        );
                    }
                    let same = engine.with_js(|ctx| {
                        ctx.eval::<bool, _>(
                            r#"const box = globalThis.__kiana_virtual;
                           box.typebox.Type === box["@sinclair/typebox"].Type &&
                           box.typebox.Type === box["@earendil-works/kiana-ai"].Type &&
                           box.typebox.Type.String().type === "string""#,
                        )
                    });
                    assert!(same.unwrap());
                }
            })
            .await;
    }
}
