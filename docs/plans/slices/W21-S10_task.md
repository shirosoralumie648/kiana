# Slice `W21-S10`: `kiana-session` PRD Stage 0 止血、空壳清零与 CPO 红线归零（`PM-01/04/05/06` + 0 CPO 红线）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-session/**` 与结果报告 `docs/plans/slices/W21-S10_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-session.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.2–15.4 `kiana-session` 行。

## 2. 核心整改清单（`PM-01/04/05/06` + 清零 `kiana-session` 全部 9 处 CPO 静态红线）
1. **`PM-01` [Must-Have] 收敛高频 `/work` 并彻底清零全部 `"not connected"` 空壳命令 + `/work create` 自动聚焦**：
   - 修复 `panel_commands.rs` 等位置所有返回 `"/work ... is not connected in this session."` 的 10 个空壳子命令（接通真实 WorkStore / 只读摘要或收敛到真实已支持的命令集并给出清晰帮助，**0 处 `"not connected"` 占位**！）；
   - 简单单轮问答保持隐形托管（不强迫用户先建 Work）；执行 `/work create` 后自动设为当前聚焦 Work，避免用户还要手工再敲一次切换命令。
2. **`PM-04` [Quick-Win] 修复 `/plan` 强制空格导致中文无空格指令报 Usage 错误**：
   - 修复 `/plan 重构登录模块` 这类无空格中文目标被误拒为缺少参数的缺陷（按非空文本语义解析而非强要求含空格）。
3. **`PM-05` [Quick-Win] 清除 13 位裸毫秒时间戳与 `"dropped thinking blocks=0"` 弹窗**：
   - 将人类可读面板中的 13 位毫秒时间戳改为易读相对/ISO 格式；移除 `agent_session/request.rs:458` 暴露给用户的 `"dropped thinking blocks={dropped}"` 内部调试弹窗。
4. **`PM-06` [Quick-Win] 无参默认态与 `/cost` 亚美分精度**：
   - 为 `/worktree`、`/ide` 等高频命令补充无参默认状态查询与可复制指引；将 `/cost` 费用展示升级为支持 4 位小数（如 `$0.0042`），不再把亚美分账单误显为 `$0.00`。
5. **清零 `crates/kiana-session/src/**` 全部 9 处 CPO 静态红线命中**：
   - 清除 `agent_session/builtin_tools/read_options.rs:14`、`plan_state.rs:147`、`tool_policy.rs:755`、`memory_wiring.rs:1808`、`subagent/nested_scope/execute.rs:85` 中的裸 `eprintln!`；
   - 清除 `request.rs:458`（`dropped thinking blocks`）、`panel_commands.rs:478`（`not connected`）、`work_d4/approval_v3.rs:491` & `work_d4/trust.rs:224`（内部里程碑代号 `WP04`）；
   - 验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-session/` 违规数为 **0**！

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-session -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-session --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-session --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
