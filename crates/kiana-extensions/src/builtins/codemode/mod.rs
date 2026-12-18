//! `extensions/codemode/`（4 个子模块）。
//!
//! 本目录移植自 TS 的 `packages/coding-agent/src/extensions/codemode/`。
//! `execute.lazy.ts` 的动态导入包装并入 [`execute`]，见 crate 根文档与 `docs/wiki/reference/ARCHITECTURE.md` §5.2。
//! 对外的公开入口由 `kiana_extensions::builtins`按需再导出。
//!
//! # 子模块分工
//!
//! - [`execute`]：运行脚本的沙箱路径（worker 准入、输出整形、`models.*` 调用）。
//! - [`index`]：把 `codemode` 注册为扩展的工厂，以及设置读取与 `appendEntry` 桥接。
//! - [`renderer`]：TUI 中工具调用与结果的渲染器。
//! - [`tool`]：工具定义、参数 schema、提示文本与 details 数据类型。
//!
//! `pub mod` 的书写顺序只是源码组织，不构成加载顺序或 API 契约。

// --- 子模块 ---
pub mod execute;
pub mod index;
#[cfg(feature = "tui")]
pub mod renderer;
pub mod tool;
