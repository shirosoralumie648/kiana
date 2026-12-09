use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use rquickjs::loader::{ImportAttributes, Resolver};
use rquickjs::{Ctx, Error, Result};

use super::preparation::ModuleReadPolicy;
use super::transpile;

/// 带 §3.4 严格去缓存的 `Resolver` 装饰器。
///
/// 默认（关闭）时透明转发。开启时：若导入者模块名带 `?v=<generation>-<seq>`（入口名），
/// 且内层解析出的是**绝对文件路径**（不是虚拟键、`node:`、`data:`，也不带 query），则把同一个
/// query 加到解析结果上。效果：入口的整棵文件依赖图按代重新执行，而 QuickJS 的模块表仍按
/// 解析结果去重（同一张图内共享单实例）。
///
/// 只在解析阶段改名才能同时满足「整图重跑」和「图内单实例」：在 `Loader::load` 里改名会让
/// QuickJS 找不到已声明的模块（查表用的是解析结果），每个 importer 各造一份重复定义。
///
/// # 环回入口（review finding 2）
///
/// 默认模式下来自某个版本化入口（`<path>?v=<gen>-<seq>`）的解析结果会记住「干净路径 → 带
/// query 的名字」。当依赖图里某个模块又导入回入口本身（`a → b → a`）时，返回入口已声明的
/// 版本化名字，QuickJS 因此复用同一个模块实例（jiti 在一个 jiti 实例内同样只执行一次）。
/// 没有这层映射时，`a?v=1-1` 与 `./a.ts` 是两个模块表条目，入口体会执行两次。
///
/// 支持任意 `Resolver` 装饰；入口的 `Module::declare` 名字必须带 `?v=`（门面用
/// `JsEngine::scoped_module_name`），解析入口的静态导入时 `base` 就是该名字。
#[derive(Debug, Clone)]
pub struct ScopedResolver<R> {
    /// 被装饰的解析器；每次解析先交给它，错误原样上抛。
    inner: R,
    /// `KIANA_EXT_STRICT_NOCACHE=1`（见 [`STRICT_NOCACHE_ENV`]）时为真。
    strict: bool,
    /// 干净绝对路径 → 当前代已声明的版本化模块名。
    entries: HashMap<String, String>,
    pub(super) module_access: Rc<RefCell<ModuleReadPolicy>>,
    pub(super) watchdog: Option<std::sync::Arc<crate::engine::limits::InterruptState>>,
}

impl<R> ScopedResolver<R> {
    /// 包装 `inner`；`strict` 对应 `KIANA_EXT_STRICT_NOCACHE=1`。
    pub fn new(inner: R, strict: bool) -> Self {
        Self {
            inner,
            strict,
            entries: HashMap::new(),
            module_access: Rc::default(),
            watchdog: None,
        }
    }

    /// 已记住的入口映射（诊断/测试用）：干净路径 → 版本化名字。
    pub fn entry_aliases(&self) -> &HashMap<String, String> {
        &self.entries
    }

    /// 内层 resolver 的只读引用。
    pub fn inner(&self) -> &R {
        &self.inner
    }

    /// 内层 resolver 的可变引用。
    pub fn inner_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// 取回内层 resolver。
    pub fn into_inner(self) -> R {
        self.inner
    }

    /// 严格开关。
    pub fn is_strict(&self) -> bool {
        self.strict
    }
}

impl<R: Resolver> Resolver for ScopedResolver<R> {
    fn resolve<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        attributes: Option<ImportAttributes<'js>>,
    ) -> Result<String> {
        let watchdog = self.watchdog.clone();
        let _pause = watchdog.as_ref().map(|watchdog| watchdog.pause());
        let resolved = self.inner.resolve(ctx, base, name, attributes)?;
        if self.module_access.borrow().is_restricted()
            && Path::new(&resolved).is_absolute()
            && resolved.contains("?v=")
        {
            return Err(Error::new_resolving_message(
                base,
                name,
                "Reserved extension module name",
            ));
        }
        let resolved = self.scoped_name(base, resolved);
        if !self
            .module_access
            .borrow_mut()
            .allow_dependency(base, &resolved)
        {
            return Err(Error::new_resolving_message(
                base,
                name,
                "Extension capability denied module read",
            ));
        }
        Ok(resolved)
    }
}

impl<R> ScopedResolver<R> {
    fn scoped_name(&mut self, base: &str, resolved: String) -> String {
        if let Some(query) = version_query(base) {
            // 入口（或严格模式下的任意文件模块）以版本化名字出现在 `base`：记住它的干净路径。
            let clean = transpile::module_path(base);
            if Path::new(clean).is_absolute() {
                self.entries.insert(clean.to_string(), base.to_string());
            }
            // 严格模式：只给**绝对文件路径**追加 query。虚拟键、`node:`、`data:` 与已经带
            // query 的结果保持原样（它们不是按代重新求值的文件模块）。
            if (self.strict || self.module_access.borrow().is_restricted())
                && version_query(&resolved).is_none()
                && Path::new(&resolved).is_absolute()
            {
                return format!("{resolved}?{query}");
            }
        }
        // 依赖图环回入口：用入口已声明的版本化名字，复用同一个模块实例。
        if version_query(&resolved).is_none()
            && let Some(entry) = self.entries.get(&resolved)
        {
            return entry.clone();
        }
        resolved
    }
}

/// `name` 里的 `?v=<generation>-<seq>` query（返回值形如 `"v=3-7"`）。
///
/// 只认 loader 自己的缓存键：普通文件名里的 `?`（unix 合法字符）不参与。
pub(super) fn version_query(name: &str) -> Option<&str> {
    let (_, query) = name.split_once('?')?;
    query.starts_with("v=").then_some(query)
}
