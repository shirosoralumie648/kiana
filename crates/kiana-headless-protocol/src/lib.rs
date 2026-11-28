//! Kiana headless CLI 与 SDK 共享的轻量协议层。
//!
//! 本 crate 严格保持叶子定位：只依赖 `kiana-json`/`serde`/`tokio`/`thiserror`/`indexmap`，
//! 不依赖 `kiana-ai`、`kiana-session`、`kiana-tools` 或 `kiana-coding-agent`。
