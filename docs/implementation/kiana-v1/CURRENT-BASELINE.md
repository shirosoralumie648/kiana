# Kiana v1 — Current Baseline

> 记录时间：2026-11-10（Asia/Shanghai）
> 记录人：Implementation Lead（本会话）
> 状态：基线核验完成；尚未修改任何源码。

## 1. Git 与源码完整性

| 项 | 观测值 | 命令 |
|---|---|---|
| 仓库 | `/home/ctyun/code/kiana` | `git rev-parse --show-toplevel` |
| 分支 | `master` | `git branch --show-current` |
| HEAD | `912471064eb65f99c6391d63cd0e09578148f8d3` | `git rev-parse HEAD` |
| 与审计基线 | **一致**（审计冻结 HEAD 同为 `9124710`） | 对比 `reports/architecture-audit/.audit-data/freeze-manifest.json` |
| commit 数 | 1（`chore: initial import ...`） | `git log --oneline` |
| tracked 文件 | 6782 | `git ls-files \| wc -l` |
| 工作树 | 干净，仅 4 个未跟踪文件 | `git status --porcelain=v1 -uall` |
| 未跟踪文件 | `docs/specs/01_KIANA_PRODUCT_SPEC.md`、`02_...`、`03_...`、`04_...` | 同上 |
| 源码基线哈希 | `sha256sum --quiet -c .../source-baseline.sha256` **exit 0**（无输出，全部匹配） | 见下 |

结论：**源码相对审计冻结树无漂移**。审计报告的 file:line 仍对应当前工作树。

## 2. Spec 路径差异（delta）

| Spec 中引用 | 实际路径 | 处理 |
|---|---|---|
| `docs/specs/kiana/01_KIANA_PRODUCT_SPEC.md` | `docs/specs/01_KIANA_PRODUCT_SPEC.md` | 以实际路径为准；不改 Spec |
| `docs/specs/kiana/02_...` / `03_...` | `docs/specs/02_...` / `03_...` | 同上 |
| `docs/specs/kiana/04_...` | `docs/specs/04_CLAUDE_MD_PROJECT_RULES.md` | 项目规则补充，尚未合并进 `CLAUDE.md`（合并需用户确认） |
| 审计 `module-maturity.json` 位于 `.audit-data/` | 实际在 `reports/architecture-audit/module-maturity.json` | 报告 00/06 已注明；按实际路径读取 |
| `reports/architecture-audit/` | 存在但被 `.gitignore` 忽略（不随公开仓库分发） | 证据保留在本机；不提交 |

## 3. 工具链与资源

| 项 | 值 |
|---|---|
| rustc | 1.99.1 (58cf8f9c3 2026-10-13) |
| cargo | 1.99.1 (5f94df478 2026-08-27) |
| cargo-nextest | 0.9.151 (6b3f99457 2026-11-02) |
| CPU / RAM | 16 vCPU / 32 GiB |
| 磁盘 `/` | 196G，已用 143G，可用 **45G**，76% |
| `target/` | 56G（已有审计构建产物） |
| 约束 | 单条重型 Cargo/Nextest 流水线；`CARGO_BUILD_JOBS=4`，nextest `--test-threads 4`；禁止 `cargo clean`/`rm -rf target`；全量 gate 前确认磁盘 |

## 4. 现场抽查（live source，2026-11-10）

以下断言在基线核验时逐条在源码中复核，均与审计报告一致：

| # | 断言 | 证据 |
|---:|---|---|
| 1 | 会话整文件重写使用截断式 `File::create` | `crates/kiana-session-core/src/session_manager.rs:5000,5007` |
| 2 | 会话 append 直接 `OpenOptions::append(true)`，无跨进程锁 | `crates/kiana-session-core/src/session_manager.rs:5088,5110` |
| 3 | 恢复修复先于 execution claim：`plan_manager_recovery` → `apply` → `begin_session` | `crates/kiana-session/src/agent_session/core_init.rs` 的 `Core::new` |
| 4 | `prepare_request` 忽略传入 `request.context`，用 `self.projection()` 重建 | `crates/kiana-session/src/agent_session/request.rs:257-283` |
| 5 | `<memory-context>` 在每轮注入并跳过持久化 | `crates/kiana-session/src/agent_session/agent_events.rs:550,crates/kiana-session/src/agent_session/run.rs:355` |
| 6 | 内建工具定义为 8 个 | `crates/kiana-tools/src/index.rs:160` |
| 7 | 产品 crate 对 `spawn_subagent*`/`AgentDefinitionLoader`/`SubagentRuntime` 零调用（排除 tests/examples） | 全仓 grep count=0 |
| 8 | `restore_checkpoint` 仅有定义 + 一个测试调用 | `crates/kiana-session/src/agent_session/recovery_api.rs:123`；`crates/kiana-session/tests/continuity_wiring.rs:320` |
| 9 | `apply_session_request_policy` 仅由 `stream_simple_stream_fn` 调用 | `crates/kiana-session/src/agent_session/helpers.rs:54`（定义 76） |
| 10 | `RequirePassed` 只约束“可判定失败”，`Unverified` 以 success 结束（测试还锁定该行为） | `crates/kiana-session/src/subagent/work.rs:459-462,1428-1430` |
| 11 | daemon 事件类型取 JSON 对象第一个键名（恒为 `"type"`） | `crates/kiana-coding-agent/src/app.rs:2689-2701` |

## 5. 本轮工作边界

- 不删除 `target`、不 force push、不 reset 用户改动、不部署外部服务、不使用真实凭据。
- 行为保真优先：改默认安全语义前先做 TS 参照实现 parity 对照并写 ADR。
- 所有新增/修改代码先写测试或与测试同批提交；证据写入 `EVIDENCE-MATRIX.md` / `TEST-LEDGER.md`。
- 没有实际运行证据的能力标记 `UNVERIFIED`。

## 6. 复现命令

```bash
cd /home/ctyun/code/kiana
git rev-parse HEAD
git status --porcelain=v1 -uall
sha256sum --quiet -c reports/architecture-audit/.audit-data/source-baseline.sha256
rustc --version && cargo --version && cargo nextest --version
df -h . && du -sh target
```

## 7. V1.1 检查点（2026-11-11，用户授权）

| 项 | 值 |
|---|---|
| 分支 | `v1.1-baseline`（从 `master` 创建；不推送、不合并） |
| 检查点提交 | `f9025641973edc92476036d89df4e6a82dff2639`（`f902564`） |
| 提交内容 | 86 个路径：52 modified + 34 added（含代码、测试、`docs/implementation|specs|research`） |
| 提交前工作区指纹 | `c8aadf53f10b2790f63e2a759642174eb4e8498e12fb287f705466ffdaf6b3ac` |
| 提交后状态 | `git status --porcelain` 为空；提交内容与已测试工作树一致 |
| 敏感信息扫描 | 文件名与内容模式（AWS key、私钥、`sk-ant-*`、`ghp_*`）均无命中 |
| 其他 worktree | `~/code/kiana-loop`（分支 `loop`，提交 `c78517c`）不属于本次交付，未触碰 |
| 悬空提交 | `4a62d00` 是 amend 前的初始导入，可作为恢复参考；不是 V1 检查点 |

**约定**：自本检查点起，所有 V1.1 测试、Review 与 Gate 证据必须记录实际 commit hash；
在检查点之前运行的 `TEST-LEDGER.md` #2–#70 绑定的是提交前工作区指纹，其内容已原样
包含在 `f902564` 中。
