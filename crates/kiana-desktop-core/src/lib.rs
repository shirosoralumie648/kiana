//! Kiana 桌面端核心库（`Send`，不依赖 `tauri`）。
//!
//! 承载 WP22/WP23 的跨进程 `HostLink`、sidecar 监管、`desktop.json` 持久化、
//! 协议快照/增量回放、结构化 `UiError`、幂等键、深链 5 态校验以及 R8/R9 更新验签与回滚。
