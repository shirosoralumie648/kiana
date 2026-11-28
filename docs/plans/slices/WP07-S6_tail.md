## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖；根与各 crate 的 `Cargo.toml`、`Cargo.lock` 必须零改动。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`。若新增代码有格式差异，手动按
   rustfmt 风格修正；不得顺手格式化无关文件。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；不得放宽既有断言；不得改测试超时。
   本切片只新增测试与一个 helper。
5. **生产代码零改动**：`crates/kiana-config/src/**` 不得有任何 diff；`schemas/`、
   `ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、`spec/`、
   `reference_project/`、`docs/plans/plan/` 同样零改动。
6. **只改下列文件**：
   - `crates/kiana-config/tests/project_trust.rs`（6 个测试 + `project_agents_only` helper，
     追加；不得改既有内容）
   - `docs/plans/slices/WP07-S6_result.md`（新建，结果报告）
   `git diff --name-only` 应只出现测试文件；不得顺手格式化、不得改无关内容。
   `crates/kiana-config/tests/trust_manager.rs` 与 `tests/fixtures/trust/` 零改动。
7. **JSON 规则**：本切片无生产 JSON 输出；`trust.json` 字节断言读取生产写盘结果，
   不得自行序列化或格式化后比较。
8. **单线程约束**：不新增线程；测试沿用既有形式（`#[tokio::test]` 用默认 current_thread
   运行时）。
9. **取消语义**：本切片无生产代码，不涉及。
10. **文案语言**：注释与报告用简体中文；标识符、测试名、断言文案用英文。不要新增
    「TS 源：...」式历史溯源注释；可引用 AC 编号。
11. **测试隔离**：不得用 `std::env::set_var` 改进程环境变量（`trust_manager.rs` 的
    `ENV_LOCK`/`HomeGuard` 本切片不用）。全部用 `TempDir`；不得读写真实 `~/.kiana`
    或 `/etc/kiana`。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-config
cargo nextest run -p kiana-config -E 'test(/agents_only_project_follows_the_seven_step_order|stored_decision_wins_over_defaults_for_agents_only_projects|inherits_parent_decision_and_trust_parent_writes_parent_removing_child|session_only_selection_leaves_no_trust_file|trust_file_bytes_stay_stable_after_persisted_trust|extension_event_applies_and_remembers_for_agents_only_projects/)'
cargo nextest run -p kiana-config -E 'test(/ui_selection_saves_updates|formats_the_project_trust_prompt_verbatim|builds_project_trust_options_in_order|renders_trust_json_matching_ts_golden_fixtures/)'
cargo nextest run -p kiana-config
cargo clippy -p kiana-config
cargo fmt --check -p kiana-config
git diff --stat -- Cargo.toml Cargo.lock schemas
git status --porcelain crates/kiana-config/tests/fixtures/trust
git diff --name-only
git diff --check
git status --porcelain
```

期望：

- `cargo check` 退出 0。
- 定向新用例恰好 6 个全绿；AC23 回归组恰好 4 个全绿。
- `cargo nextest run -p kiana-config` 全量记录结果。本环境沙箱不能创建 socket，
  已知 21 个 wiremock 用例失败（`model_catalog_protocol` 1、`radius` 4、
  `remote_catalog_provider` 16，均为
  `Failed to bind an OS port for a mock server.: Os { code: 1, ... Operation not permitted }`）；
  另有既有 `config_audit::audit_failure_does_not_fail_the_write` 偶发锁释放时序失败，
  单独复跑应通过。逐条核对失败仍全部是上述两类；**本切片新增的 6 个用例不得出现在
  失败列表**。既有慢用例 `concurrent_setters_are_never_dropped_from_the_write_queue`
  约 150 秒，属正常。
- `cargo clippy` 退出 0；warning 数量不高于开工基线，不新增 warning，
  不得用 `#[allow(...)]` 压制新增告警。
- `cargo fmt --check`：**开工前先跑一次记录基线**；改动后再跑，报告给出两轮对比；
  若有新增格式差异，手动修正并复跑。
- `git diff --stat -- Cargo.toml Cargo.lock schemas` 无输出。
- `git status --porcelain crates/kiana-config/tests/fixtures/trust` 无输出。
- `git diff --name-only` 只出现 `crates/kiana-config/tests/project_trust.rs`
  （结果报告为未跟踪）。
- `git diff --check` 退出 0。
- `git status --porcelain` 与开工状态相比只增加本切片条目；不得出现 `*.snap.new`。

**已知环境限制**：`kiana-config` 全量中的 socket 失败照实记录测试名与
`Operation not permitted` 错误文本并标注“已知环境限制”；不得修改 wiremock 夹具、
MockServer 调用或把用例 `#[ignore]`。本切片新增的 6 个测试都不依赖 socket，
必须在沙箱内通过；若其中任何一个在沙箱内失败，属于真实实现/测试问题，必须修复。

## 报告要求（写入 `docs/plans/slices/WP07-S6_result.md`）

六节，简体中文：

1. **目标达成**：AC10、AC11、AC12、AC13、AC14 逐条对照——测试文件、测试名、夹具与断言
   口径；说明 AC12 三段的 store 状态与顺序为什么必须如此（段 2 空白 store + Ask，
   段 1/3 Always + 无 UI），以及 AC13 两个分支为什么各自独立 `TempDir`。
2. **改动清单**：逐文件给出位置（行号区间）、增删行数、改动摘要；新增测试列出测试名与
   断言要点；贴出 `project_agents_only` 实现。
3. **验证输出**：上面每条命令的退出码与关键输出（check、定向 6 例 Summary、AC23 回归组
   Summary、`kiana-config` 全量、clippy 基线对比、fmt 两轮基线对比、
   `git diff --name-only` 范围）。
4. **与任务书的偏差**：实际实现与任务书要求不同的地方及原因；没有则写「无」。
   必须记录 `entry.decision` 按 bool 断言的计划文案偏差。
5. **未做/偏离**：明确列出未覆盖内容（S7–S8 的范围）与发现的后续建议（只记录，不改）。
6. **风险**：`normalize_cwd` 对临时目录做 canonicalize 的依赖（符号链接环境）、
   `trust.json` 字节断言对 `kiana_json` 格式的依赖、AC12 段 2 依赖七步顺序
   （若生产实现调整顺序，测试到达 UI 的路径会变化）。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更 fail-closed、
更少承诺）的一种并在报告第 4 节记录。
