//! 写合同：读取回执、写前版本注入、冲突重读与差异展示。
//!
//! 合同来自服务器配置条目里的可选键 `writeContracts`（未知键保留在 `extra` 中）。
//! 本模块只做进程内、会话内的事：记录读取回执、在条件写前注入读取时的版本、
//! 识别冲突后自动重读一次并展示差异；不新增遥测上传，也不绕过宿主的写确认流程。
//!
//! 实现按职责拆成子模块：`contract`（声明格式与解析）、`receipts`（回执与指标）、
//! `guard`（写前检查与回执捕获）、`conflict`（冲突重读）、`outcomes`（写结果标注）、
//! `diff`（提示与差异）、`detect`（冲突识别）。

mod conflict;
mod contract;
mod detect;
mod diff;
mod guard;
mod outcomes;
mod receipts;

pub(in crate::builtins::mcp) use contract::{
    ConflictRule, DIAGNOSTIC_PREFIX, RevisionSource, WriteContract, WriteMode,
    parse_write_contracts,
};
pub(in crate::builtins::mcp) use guard::{WriteCall, WriteGuard, WritePreparation};
pub(in crate::builtins::mcp) use receipts::WriteReceipts;

#[cfg(test)]
mod tests;
