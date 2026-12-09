# W20-S18c 结果报告

依据 `reports/crate-pm-audit/kiana-hooks.md` 与《KIANA_MASTER_PRD_v2》§15.3 Pack 0.3 和 §15.4 的 `kiana-hooks` 条目，完成切片写入边界内的整改。

| 条目 | 实现与回归覆盖 |
| --- | --- |
| `PM-01` | 五种按工具名匹配的事件都支持大小写不敏感的精确名称、`\|` 列表和正则，沿用 `*` 和 `.*` 的全匹配规则。`Glob` 与 `find`、`ApplyPatch` 与 `apply_patch`、`WebFetch` 与 `web_fetch`、`MultiEdit` 与 `multi_edit`、`NotebookEdit` 与 `notebook_edit` 可双向匹配。`Bash`、`Edit`、`Write`、`Read`、`Grep` 和 `Task` 通过大小写规则兼容。非工具事件保留原有大小写规则。同一处理器命中多个别名时只调度一次。测试覆盖官方 `Edit\|Write` 首例、别名、正则、通配和实际派发。 |
| `PM-05` | HTTP 保留 `if`、`once` 与 `statusMessage` 的现有运行语义。配置中的三项必须分别为字符串、布尔值和字符串，显式 `null` 会报错。HTTP 保持同步，出现 `async` 或 `asyncRewake` 即拒载，包括值为 `false` 或 `null`。回环 HTTP 测试验证仅符合 `if` 的事件才发送请求、`once` 在成功后才消耗且状态文本可读。另一回归测试验证无效、空值和拼错的 `if` 以及不支持的异步字段均导致零请求。 |
| `PM-06` | 未知事件、类型和字段在有相近拼写时给出 `Did you mean` 建议，诊断正文包含配置路径与修复办法。无效处理器或 matcher 组会被跳过，独立的有效条目仍可加载。过去被忽略的额外字段现在也会触发该行为。诊断补充了超时单位与可复制的 JSON 修复、项目来源信任命令、内容审批位置和 HTTP 请求头环境变量白名单提示。带点号的未知字段可以准确定位，且不会误报为待审批。 |
| `PM-08` | 更新 [Hook 指南](../../hooks.md) 与 crate Rustdoc，覆盖 matcher、HTTP 字段、审批哈希及 `/hooks` 的现行行为。测试严格解析指南中的 JSON 配置，并验证首例匹配实际工具名 `edit` 和 `write`。 |

`kiana config explain hooks` 与配置校验提示仍指向旧版 [CLI Hook 指南](../../guide/hooks.md)。[CLI 链接](../../../crates/kiana-coding-agent/src/cli/settings_command.rs#L640)、[校验提示链接](../../../crates/kiana-config/src/settings/validation_tips.rs#L9)及旧版指南均在切片写入边界之外。

为通过 `--all-targets -D warnings`，缩小了现有 prompt hook 测试中互斥锁守卫的生命周期，使它在后续异步调用前释放。

## 验收

所有 Cargo 命令均设置 `CARGO_INCREMENTAL=0`、空的 `RUSTC_WRAPPER`、`CARGO_TARGET_DIR=/data/cargo-target` 和 `CARGO_BUILD_JOBS=2`。Clippy 和 nextest 使用 `--locked`，nextest 使用 4 个测试线程。

| 命令 | 退出码 | 实测结果 |
| --- | --- | --- |
| `cargo fmt -p kiana-hooks -- --check` | 0 | 通过。 |
| `cargo clippy --locked -p kiana-hooks --all-targets -- -D warnings` | 0 | 全部目标通过。 |
| `cargo nextest run --locked -p kiana-hooks --test-threads 4 --status-level fail` | 0 | 152 项全部通过，0 项跳过。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 全仓检查通过。单独运行同一检查器核查 `kiana-hooks` 的 28 个生产 Rust 文件，ratchet 和 serde 均为 0 项违规。 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 全仓新增违规为 0。JSON 结果中的完整违规列表在 `crates/kiana-hooks/` 下为 0 项。 |
| `python3 scripts/check_architecture.py --check-docs` | 0 | 通过。 |

本次仓库写入限于 `crates/kiana-hooks/` 的源码和测试、`docs/hooks.md` 及本报告。验收前后的根 `Cargo.toml`、`Cargo.lock`、`crates/kiana-hooks/Cargo.toml` 和 `.config/arch-ratchet.json` 的 SHA-256 一致。Git 命令仅用于只读核查。
