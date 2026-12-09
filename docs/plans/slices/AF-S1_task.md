# Slice `AF-S1`: 落地 7 层 KV-Cache 友好 System Prompt 架构、5 套互斥模式基座与双层锁 `RoleCharter`

## 1. 严格边界与禁令
- **唯一可修改路径**：
  - `crates/kiana-resources/src/system_prompt.rs`（及必要拆分子模块 `crates/kiana-resources/src/system_prompt/**`）
  - `crates/kiana-resources/src/agents/**`（新建角色模板加载器）
  - `crates/kiana-resources/src/lib.rs`、`crates/kiana-resources/src/index.rs`（仅导出）
  - `crates/kiana-resources/tests/**`
  - `crates/kiana-session/src/role_charter.rs`（新建）
  - `crates/kiana-session/src/work_pm_v2/roles.rs`
  - `crates/kiana-session/src/lib.rs`（仅导出）
  - `crates/kiana-session/tests/**`
  - `docs/plans/slices/AF-S1_result.md`
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate；禁止任何 `git` 写操作；严守 `check_architecture.py --check-ratchet`（新文件 ≤ 600 行、单函数 ≤ 120 行）与生产路径 0 `serde_json::to_string`。
- **权威依据**：
  - `docs/specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md` §4.3、§4.4、§5
  - `.kiana/agents/*.md`（`U0-S2` 模板规范）

## 2. 核心交付清单
1. **扩展 `kiana-resources/src/system_prompt.rs` 为 7 层 `DYNAMIC_BOUNDARY` 分层组装（兼容既有调用方与测试）**：
   - 新增 `PromptMode`：`AgentPrecision`、`WorkMasterPm`、`WorkSubPm`、`IndependentVerifier`（与旧默认构造完全向后兼容）；
   - 落地规格 §5.2 的 5 套核心基座模板：`truth_and_cockpit`、`agent_precision`、`work_master_pm`、`work_sub_pm`、`independent_verifier`（锁定不可覆写）；
   - 严格保证 `DYNAMIC_BOUNDARY` 之上的静态前缀段（`mode_contract` / `truth_and_cockpit` / `tools` / `rules` / `docs`）跨轮字节完全一致，之下按 `role_template` → `role_charter` → `workflow_node` → `addendum` → `project_context` → `skills` → `cwd` → `git_status` → `memory` → `planning` → `docs_paths` 顺序拼装，并输出每段 Token 估算供 Context X-Ray 白盒展示；
   - 新增 `crates/kiana-resources/src/agents/` 加载器：支持解析 `.kiana/agents/*.md` 与兼容导入 `.claude/agents/*.md`（YAML frontmatter + 正文），支持热重载。
2. **落地双层锁 6 字段 `RoleCharter`（`crates/kiana-session/src/role_charter.rs`）与更新 `work_pm_v2/roles.rs`**：
   - 定义 `RoleCharter`（`charter_id`, `issued_by`, `base_template`, `domain_expertise`, `mission`, `project_standards`, `watch_outs`, `frozen_interfaces`, `deliverable_and_checks`, `overrides`）；
   - 宿主硬校验（`validate_role_charter`）：① 总估算 Token ≤ 400 硬帽（防文学废话）；② `overrides` 工具集 / `write_scope` / 权限模式 / 预算严格满足子集收窄（`child ⊆ parent`），越权 100% 拒绝并返回结构化错误；③ 目标为 `IndependentVerifier` 时严禁注入削弱验收或跳过验证的覆写指令；
   - 更新 `work_pm_v2/roles.rs` 使 `MasterPm`/`SubPm`/`Scout`/`Builder`/`Verifier` 消费新模式基座与 `RoleCharter`。
3. **全面单测（覆盖 `MAW-09` 与 `MAW-10` 核心断言）**：
   - 5 轮动态上下文变化下 `DYNAMIC_BOUNDARY` 以上前缀 SHA-256 100% 稳定；
   - 隐藏工具 0 泄漏进 System Prompt；
   - 越权 `write_scope`/放宽工具/超 400 tokens/削弱 Verifier 的 `RoleCharter` 全部被硬拒。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-resources -p kiana-session -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-resources -p kiana-session --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-resources -p kiana-session --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
将完整实现与实测结果写入 `docs/plans/slices/AF-S1_result.md`。
