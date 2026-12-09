# Slice W16-S1: `kiana-permissions` — 清零 3 项安全 P0 (`PERM-001/002/003`) + **`cedar-policy`** 策略引擎 + **ToolFence (`2609.37196`)** + **OAP (`2603.20953`)** 护照与 Ed25519 签名收据

## 背景与范围
- 负责 crate：`crates/kiana-permissions`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；`cedar-policy = "=4.15.0"`、`ed25519-dalek = "=3.0.0"`、`sha2`、`hex` 已预置在本 crate 依赖中）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-permissions.md` 与 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（§5 `cedar`、§2.4 `ToolFence`、§2.6 `OAP`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`PERM-001` [P0 · POSIX Shell 高危绕过清零]**：
   - 修复 `src/command/heredoc.rs`（`heredoc_body_is_executed` 识别 `sh -s` / `bash -s`、`trap`/`alias`/`source`/`.`、`git -c`、`fd -x`、进程替换 `<(...)` / `>(...)` 与 Zsh 展开语法，遇不可分析/高危语法强制 fail-closed 禁止 `Allow` 与 `Workspace` 自动放行！）。
2. **`PERM-002` [P0 · PowerShell 解析绕过清零]**：
   - 修复 `src/shell.rs`（`powershell_words` / `scan_power_shell` / `split_raw_segments_power_shell`）：正确解析 `<# ... #>` 块注释（未闭合块注释标 `Unknown` fail-closed）；`catastrophic_reason` 按 `ShellKind` 分段检测；`shell_script_argument` 大小写归一并剥离 `.exe`/`.cmd`/`.bat`/`.com`；覆盖 `Invoke-Expression`/`iex`/`&` 等执行向量！
3. **`PERM-003` [P0 · ADR-005 安全地板内聚与参数/URL 绕过封堵]**：
   - 将 `request_floor_denial` 内聚进 `PermissionEngine::evaluate`（作为非 `bypass` 模式的第 0 步，保留既有公开函数供外部兜底）；
   - 修复 `extract_read_paths` 对 `--file=`/`--files-from=`/`--files0-from=`/`--ignore-file=` 与短选项粘连路径的提取，修复无 scheme URL 与大小写域名 Deny 绕过；
   - 同步补齐 `PERM-004`/`005`（`read_only.rs` 兼容 Windows `\` 与 `.exe` 且采用安全标志白名单消除 `grep "/api/v1" src/` 误报；`approval.rs` 对单一内联脚本调用 `PermissionRule::exact_argv_for`）。
4. **`cedar-policy` 声明式策略 + `ToolFence` (`2609.37196`) + `OAP` (`2603.20953`)（新增独立子模块 `src/cedar_engine.rs` ≤ 320 行、`src/tool_fence.rs` ≤ 320 行、`src/oap_passport.rs` ≤ 260 行）**：
   - `cedar_engine.rs`：封装 `cedar_policy::{Authorizer, Context, Entities, PolicySet, Request}` 实现 `(Principal, Action, Resource, Context)` deny-overrides 策略求值器（支持 `LeadAgent`/`Subagent`/`McpServer`/`Extension` 主体与托管 `forbid` 不可绕过保证）；
   - `tool_fence.rs`：实现任务级 `CapabilityLedger`——区分参数溯源 `ParamProvenance::{UserAttested, ToolDerived, Untrusted}`、分离宿主钉死 `PinnedToolManifest`（effect class + sensitive keys）与第三方描述、原子预留/核销 `free/held` 调用预算（工具输出永不可铸造能力令牌！）；
   - `oap_passport.rs`：实现 `AgentPassport`（`agent_id`、`status: Active|Suspended|Revoked`、`assurance_level`、子代理单调衰减）与基于 `ed25519-dalek` 的 `SignedPermissionReceipt` 签名与验签（canonical payload 走 `kiana_json::canonical::stringify_canonical_lexical`）！
5. **安全红队测试**：新增 `crates/kiana-permissions/tests/security_redteam.rs` 全覆盖 POSIX/PowerShell 绕过、ADR-005 地板、Cedar `forbid` 压倒 `permit`、ToolFence 参数溯源拦截与预算耗尽、OAP Ed25519 签验防篡改！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-permissions -- --check
cargo check -p kiana-permissions --all-targets
cargo clippy -p kiana-permissions --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-permissions --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W16-S1_result.md`。
