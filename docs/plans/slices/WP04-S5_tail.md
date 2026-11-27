## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖，`Cargo.toml` / `Cargo.lock` 必须零改动；
   新增测试只用既有 dev-dependencies（`tempfile`、`serde_json`）。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`；若报告差异，手动按风格修正。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；既有测试文件零改动。
5. **不得改**：`crates/kiana-permissions/src/request.rs`、`parse_rule.rs`、
   `base_decision`、`paths_within_workspace`、`paths_strictly_within_workspace`、
   `PermissionPolicy` 字段、任何其它 crate、`CLAUDE.md`、`ARCHITECTURE.md`、
   `docs/implementation/`、`schemas/`、`reference_project/`。
6. **测试不得调用 `std::env::set_var`**，不得在 `ENV_LOCK` 之外改动进程环境变量。
7. **JSON 序列化**：写入诊断 `raw` 的值必须走 `kiana_json::stringify`（文件内已有
   `stringify_js_value`），不得直接用 `serde_json` 的 `to_string`/`to_string_pretty`
   写磁盘或协议输出。
8. **同步、无并发**：`evaluate` / `approval_can_persist` 保持纯同步只读，
   不引入线程、`tokio`、文件 IO、锁或 `spawn`。
9. **只改触点文件**：
   - `crates/kiana-permissions/src/policy.rs`（仅：新增三个私有字段、`build` 初始化、
     边界解析辅助函数、`evaluate` 拆分与包装、`boundary_denial`、
     `approval_can_persist` 早退、`has_boundary_keys` 扩键）；
   - `crates/kiana-permissions/tests/boundaries.rs`（新建）；
   - `docs/plans/slices/WP04-S5_result.md`（新建，结果报告）。
   不得顺手重构、重命名、格式化无关代码；`git diff --stat` 应只出现上述文件。
10. **注释用简体中文**，写清「为什么」而非复述代码；对外文案（reason / 诊断消息）按
    任务书给定形状，英文 reason 前缀与中文诊断消息不混用。
11. **测试门禁**：`cargo nextest run -p kiana-permissions` 必须全绿（既有 252 项 + 新
    5 项），`cargo check -p kiana-permissions -p kiana-session -p kiana-coding-agent --tests`
    必须通过。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-permissions -p kiana-session -p kiana-coding-agent --tests
cargo nextest run -p kiana-permissions
cargo fmt --check -p kiana-permissions
git diff -- Cargo.lock
git status --porcelain -- crates/kiana-permissions
```

已知环境限制（不要试图修复、不要因此修改测试）：`kiana-session` /
`kiana-coding-agent` 在沙箱里可能因 TCP 监听、只读目录、Bubblewrap 失败；
本切片只需保证 `kiana-permissions` 全绿，并在报告中如实记录其它 crate 的
`cargo check` 结果。

## 报告要求（写入 `docs/plans/slices/WP04-S5_result.md`）

六节，简体中文：

1. **目标达成**：AC20–AC24 逐条说明测试名、关键断言与通过情况（贴关键断言片段）。
2. **改动清单**：文件、位置（行号区间）、增删行数、改动内容。
3. **验证输出**：上面每条命令的退出码与关键输出（nextest 的
   `Summary ... N tests run: N passed`）。
4. **与任务书的偏差**：若有，逐条说明原因；无则写「无」。
5. **未做/偏离**：明确列出未覆盖的开放问题（顶层同名键 = 开放问题 1 不在本切片）。
6. **风险**：语义边界、兼容性、后续切片（S6/S7）需注意的点。

任务书的语义口径优先于你的个人判断；若实现中发现问题书内部矛盾，选择更保守
（更 fail-closed）的一种并在报告第 4 节记录。
