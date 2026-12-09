//! Compiled module handles and profile selection.

use std::sync::{Arc, OnceLock};

use tokio::sync::Mutex;
use wasmtime::{Engine, Module};

use super::{CodemodeWasmError, LoadResult, prepare_profile};

/// 一个句柄用哪一档 wasm 栈预算（见 [`super::shared_engine`] 与 `inline_engine`）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StackProfile {
    /// worker 后端：复现 TS 的 Node worker 线程（默认 4 MB 原生栈）。
    Default,
    /// inline/remote 后端：复现 TS 把 VM 跑在调用线程上的情形（Node 主线程约 1 MB）。
    Inline,
}

impl StackProfile {
    pub(super) fn engine(self) -> &'static Engine {
        match self {
            Self::Default => super::shared_engine(),
            Self::Inline => super::inline_engine(),
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn cache_name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Inline => "inline",
        }
    }
}

struct ModuleSource {
    bytes: Arc<[u8]>,
    cache: bool,
    inline: OnceLock<Arc<Module>>,
    inline_fill: Arc<Mutex<()>>,
}

/// A shareable QuickJS module paired with its original Wasmtime engine.
/// The inline variant is prepared lazily from the same Wasm source.
#[derive(Clone)]
pub struct CodemodeWasmModule {
    source: Arc<ModuleSource>,
    module: Arc<Module>,
    profile: StackProfile,
}

impl CodemodeWasmModule {
    pub(super) fn new(bytes: Arc<[u8]>, default: Arc<Module>, cache: bool) -> Self {
        Self {
            source: Arc::new(ModuleSource {
                bytes,
                cache,
                inline: OnceLock::new(),
                inline_fill: Arc::new(Mutex::new(())),
            }),
            module: default,
            profile: StackProfile::Default,
        }
    }

    pub(crate) async fn with_inline_stack(&self) -> LoadResult {
        if self.profile == StackProfile::Inline {
            return Ok(self.clone());
        }
        let fill = Arc::clone(&self.source.inline_fill).lock_owned().await;
        let module = if let Some(module) = self.source.inline.get() {
            Arc::clone(module)
        } else {
            let source = Arc::clone(&self.source);
            tokio::task::spawn_blocking(move || {
                let _fill = fill;
                let module =
                    prepare_profile(StackProfile::Inline, &source.bytes, source.cache, || {})?;
                let _ = source.inline.set(Arc::clone(&module));
                Ok(module)
            })
            .await
            .map_err(|error| CodemodeWasmError::new(error.to_string()))??
        };
        Ok(Self {
            source: Arc::clone(&self.source),
            module,
            profile: StackProfile::Inline,
        })
    }

    /// 这一档用的 Engine（`Store`/`Linker` 必须用它，Module 也只能在它上面实例化）。
    pub(crate) fn engine(&self) -> &'static Engine {
        self.profile.engine()
    }

    /// 这一档的 `wasmtime::Module`。
    pub(crate) fn module(&self) -> Arc<Module> {
        Arc::clone(&self.module)
    }
}

impl std::fmt::Debug for CodemodeWasmModule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CodemodeWasmModule")
    }
}
