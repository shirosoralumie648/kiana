//! 共用测试工具箱：临时目录、环境变量守卫、假模型、假终端和可拨快的时钟。
//!
//! 这个 crate 只能被 `[dev-dependencies]` 引用（`scripts/check_architecture.py` 的 DAG 检查会拦）。
//! 新测试先用这里现成的助手，不要另写一份；同一种夹具在仓库里只留一份。
//!
//! - [`temp`]：临时用户目录和项目（[`TempProject`](temp::TempProject)）。
//! - [`env`](mod@env)：进程级环境变量守卫（[`EnvGuard`](env::EnvGuard)、[`lock`](env::lock)）。
//! - `model`：按脚本回话、断流、限流的假模型（faux 薄封装 + 走真实 HTTP/重试路径的 `ScriptedProvider`，需 `model` feature）。
//! - [`terminal`]：只记字节流的假终端与可见行提取（#528 的屏幕观察接口也留在这里）。
//! - [`clock`]：暂停/推进 tokio 虚拟时间的薄封装。
//!
//! 依赖保持轻：`[dependencies]` 只有 `tempfile`、`tokio`、`futures-core`、`tokio-util`，`kiana-ai` 在 `model` feature 后面。

pub mod clock;
pub mod env;
#[cfg(feature = "model")]
pub mod model;
pub mod temp;
pub mod terminal;
