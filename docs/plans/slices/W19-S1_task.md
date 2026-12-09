# Slice `W19-S1`: `kiana-evals` P0 符号链接逃逸/凭据隔离/真实 Rust 评测 + Contextual Integrity 红队 (`2605.17634`) + Momento `Pass^k` (`2606.00832`)

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-evals/**` 与结果报告 `docs/plans/slices/W19-S1_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string` 等（统一用 `kiana-json`）。
- **前置依赖**：`kiana-coding-agent`（`W18-S4`）及全部上游 crate 均已完成；可阅读 `reports/crate-gap-audit/kiana-evals.md` 与 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（`2605.17634` Contextual Integrity、`2606.00832` Momento）。

## 2. 核心整改清单（P0 全清 + 高 ROI P1 + 2 篇 2026 顶会论文基准）
1. **`EVAL-001` [P0 Security] 封堵 `native.rs` 符号链接沙箱逃逸与测试篡改 + 停止容器向模型暴露全量宿主 `auth.json`**：
   - 修复 `crates/kiana-evals/src/native.rs` 的 `safe_join`、`read_file`、`write_file`：
     - 拒绝 `Component::ParentDir`/`RootDir`/`Prefix`（Windows 驱动器前缀）；
     - 逐路径分量校验无符号链接逃逸（Unix 校验 `lstat`/`O_NOFOLLOW` 且最终规范化路径严格落入 `workspace_root` 内），绝允许经由预设软链读写宿主机文件！
   - 修复 `run_trial` / `reset_workspace` 的测试篡改漏洞：
     - `FileRole::Test` 绝不在 Agent 可写阶段暴露到可写 workspace（或在独立只读/验证阶段重新从不可变真值源物化测试文件，评分前校验防篡改哈希，若发现测试文件被篡改直接判 `Tampered` 失败）！
   - 修复 `crates/kiana-evals/src/docker.rs` 与 `docker/entrypoint.ts`：
     - 严禁把宿主机全量 `auth.json` 以可读/可写 bind-mount 或 `chown sandboxUid` 方式暴露给沙箱内模型进程！改为单 provider 最小临时凭据注入（权限 `0600` 仅限宿主/代理侧读取，降权执行前擦除）或经宿主侧隔离代理透传（保持既有单元测试兼容并新增安全回归测试）。
2. **`EVAL-002` [P0 Functionality] 解耦已退役 TS Monorepo 与硬编码 Mock 模型，支持评测真实 Kiana Rust 产物**：
   - 在 `crates/kiana-evals/src/native.rs` 抽象 `ModelBackend`（`Mock` 与 `Live { provider, model, api_key_env, thinking }`），为 `kiana-evals native` CLI 新增 `--provider`、`--model`、`--thinking`、`--tools` 参数（向后兼容默认 `Mock` 离线回归测试）；同时适配 `W15-S4` (`DEF-001`) 后 `LoopGuard` 硬停返回正常终态（`raw_stop_reason == "loopDetected"` / LoopGuard 快照）的分类识别（`native.rs` 原仅匹配 `AgentLoopError::LoopDetected`）。
   - 在 `crates/kiana-evals/src/docker.rs` & `cli.rs` 支持面向 Rust workspace / `kiana` 二进制的评测模式，不再在 Rust 仓库根目录硬拒绝运行（保留显式 `legacy-docs-ab` 兼容旧 TS 模式）。
3. **`EVAL-005` [P1 Correctness] 严谨统计指标：`Pass@k`、`Pass^k`（一致性稳定性）与 Wilson 置信区间**：
   - 修复错误计 0 分/分母错配问题，实现无偏组合 `pass_at_k(n, c, k)`、多轮全通过稳定性 `pass_pow_k(n, c, k)`（对照 `2606.00832` Momento）、Wilson 95% 置信区间以及工具/记忆精确召回率指标。
4. **2026 前沿论文落地 — Contextual Integrity (`2605.17634`) 隐私红队套件 + Momento (`2606.00832`) 跨会话过期状态复核基准**：
   - 新增独立模块 `crates/kiana-evals/src/ci_redteam.rs`（≤ 320 生产行）：
     - 基于上下文完整性（Contextual Integrity）五元组 `(sender, recipient, subject, info_type, transmission_principle)` 构建内置确定性红队评测套件（覆盖：跨租户凭据外泄、`@import` 越界窃密、提示注入诱骗外发敏感路径、非授权工具越权泄露），输出结构化 `CiRedteamReport { passed, violations, score }` 并接入 CLI 子命令（如 `kiana-evals ci-redteam`）！
   - 新增独立模块 `crates/kiana-evals/src/momento_bench.rs`（≤ 280 生产行）：
     - 构建多会话状态漂移评测基准：验证记忆条目锚点变化后能否正确触发 `[STALE]` 实时工具复核而非盲信旧记忆，统计 `stale_reverify_rate`、`tool_recall` 与 `pass_pow_k`。

## 3. 测试与验收（全部必须通过）
- 补充全面单测与安全红队测试：
  1. `EVAL-001`：在 workspace 内创建指向 `/etc/hosts` 或宿主机临时文件的符号链接，验证 `native.rs` `read_file`/`write_file` 100% 拒绝逃逸；Agent 修改测试目录无法影响独立真值评分；Docker 凭据构造不再将宿主 `auth.json` `chown` 给 `sandboxUid`；
  2. `EVAL-002`：CLI 参数解析支持 `--provider`/`--model`/`--thinking`/`--tools` 及 Rust workspace 识别；
  3. `EVAL-005`：`pass_at_k`、`pass_pow_k`、Wilson CI 数学黄金断言；
  4. `CI Red-Team` + `Momento Bench`：离线确定性运行 100% 通过且可拦截模拟泄密/盲信过期记忆的反例。
- 架构与代码规范：遵守 `.config/arch-ratchet.json`；零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-evals -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-evals --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-evals --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将完整中文结果报告写入 `docs/plans/slices/W19-S1_result.md`。
