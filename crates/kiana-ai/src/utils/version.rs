//! `utils/version.ts`——`@earendil-works/kiana-ai` 的包版本。
//!
//! TS 侧这个常量由 `scripts/sync-versions.js` 与 `packages/ai/package.json` 的 `version`
//! 保持同步，值是**字面量**（不是运行时读文件）。Rust 侧保留同一字面量，供 AI 客户端的
//! detailed `User-Agent`（`kiana/1.4.0 (...)`，见 `utils/identity.rs`）和虚拟模块使用。
//! 它不是产品版本：`kiana --version` 使用 `kiana_core::config::VERSION`。
//!
//! 决策（`ARCHITECTURE.md` §8 第 24 条 / GAPS G5.1）：本常量**不做构建期注入**，也不读
//! `CARGO_PKG_VERSION`（workspace 版本是 `0.1.0`）。发布前由 CI 校验本常量等于
//! `packages/ai/package.json` 的 `version`；AI 包版本变化时同步改这一行。
//!
//! # 修改影响
//!
//! 本常量经 crate 根与 [`crate::index`] 再导出，并参与 detailed `User-Agent`
//! （`utils/identity.rs` 的 `kiana/{version} (...)`）与扩展虚拟模块
//! `@earendil-works/kiana-ai` 的 `KIANA_AI_VERSION`。产品版本展示使用独立的
//! `kiana_core::config::VERSION = env!("CARGO_PKG_VERSION")`，两者无需一起升级；本常量只与
//! `packages/ai/package.json` 对齐。`tests/identity.rs` 的
//! `keeps_the_version_constant_in_sync_with_package_json` 逐字锁定当前值 `"1.4.0"`，
//! 因此改这一行会让该测试失败——这是有意的守卫。
//!
//! TS: `utils/version.ts#KIANA_AI_VERSION`

/// `KIANA_AI_VERSION`：`packages/ai/package.json` 的 `version`（1.4.0）。
pub const KIANA_AI_VERSION: &str = "1.4.0";
