## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖，`Cargo.toml` / `Cargo.lock` 必须零改动；
   新增测试只用既有 dev-dependencies（`tempfile`、`serde_json`、`chrono`、`insta` 等）。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`；若报告差异，手动按风格修正。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；既有测试只允许在同一文件的
   **新增**测试与导入，不得改动既有测试体。
5. **`schemas/` 零改动**：发布 schema 的生成字节必须与提交文件逐字节一致
   （`settings_schema_publish.rs::committed_schema_equals_generated` 必须通过）。
6. **不得改**：`crates/kiana-config/src/settings/permissions.rs`、
   `crates/kiana-interactive/src/interactive_mode/commands/permissions.rs`（除非编译/测试强制，
   且必须在报告第 4 节说明）、`crates/kiana-permissions/src/rule_parse.rs`、
   `path_glob.rs`、`request.rs`、`settings_engine` 的解析逻辑、`PermissionPolicy` 字段、
   `CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、`reference_project/`。
7. **测试不得调用 `std::env::set_var`**，不得在 `ENV_LOCK` 之外改动进程环境变量。
8. **JSON 序列化**：写入磁盘的字节必须走 `kiana_json::js_object::stringify_pretty`
   （本切片只读断言，不新增写盘代码）；不得用 `serde_json` 的 `to_string_pretty` 写盘。
9. **只改触点文件**：
   - `crates/kiana-config/src/settings/strict.rs`（`permission_rule_schema` 加 glob/domain；
     新增 `strict_permissions_schema`）；
   - `crates/kiana-config/src/settings/schema_meta.rs`（两处 Permissions 分支与 import）；
   - `crates/kiana-resources/src/skills/activation.rs`（统一解析、`allows` 签名与编译、
     模块/函数文档）；
   - `crates/kiana-permissions/src/policy.rs`（**仅新增** `compile_rule_globs`）；
   - `crates/kiana-interactive/src/components/permissions_dialog.rs`（数组解析 helper、
     build 第 1 步、imports）；
   - 测试：`crates/kiana-config/tests/settings_permissions.rs`、
     `crates/kiana-config/tests/config_schemas.rs`、
     `crates/kiana-permissions/tests/path_glob.rs`、
     `crates/kiana-resources/tests/skills_extended.rs`、
     `crates/kiana-interactive/tests/permissions_dialog.rs`；
   - `docs/plans/slices/WP04-S6_result.md`（新建，结果报告）。
   不得顺手重构、重命名、格式化无关代码；`git diff --stat` 应只出现上述文件。
10. **注释用简体中文**，写清「为什么」而非复述代码；对外文案（reason / 诊断消息）按
    任务书给定形状，英文 reason 前缀与中文诊断消息不混用。
11. **测试门禁**：`cargo nextest run -p kiana-config -p kiana-permissions -p kiana-resources -p kiana-interactive`
    必须全绿（既有测试 + 新 5 项），
    `cargo check -p kiana-config -p kiana-permissions -p kiana-resources -p kiana-interactive --tests`
    必须通过。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-config -p kiana-permissions -p kiana-resources -p kiana-interactive --tests
cargo nextest run -p kiana-config -p kiana-permissions -p kiana-resources -p kiana-interactive
cargo fmt --check -p kiana-config -p kiana-permissions -p kiana-resources -p kiana-interactive
git diff -- Cargo.lock
git status --porcelain -- schemas crates/kiana-config crates/kiana-permissions crates/kiana-resources crates/kiana-interactive
```

已知环境限制（不要试图修复、不要因此修改测试）：全量 `nextest` 的时序 flake 与 daemon 依赖
不在本切片范围内；若个别既有测试偶发失败，重跑一次确认，并在报告中如实记录。

## 报告要求（写入 `docs/plans/slices/WP04-S6_result.md`）

六节，简体中文：

1. **目标达成**：AC08 / AC09 / AC18 / AC25 逐条说明测试名、关键断言与通过情况（贴关键断言片段）。
2. **改动清单**：文件、位置（行号区间）、增删行数、改动内容。
3. **验证输出**：上面每条命令的退出码与关键输出（nextest 的
   `Summary ... N tests run: N passed`；`git status` 应显示 `schemas` 无改动）。
4. **与任务书的偏差**：必须记录以下三项（若实际实现与任务书不同，再补充）：
   - AC09 的 `Read(**)` 偏差：计划原文把它当非法样例，但 `parse_glob` 只做词法检查、
     `compile` 也接受，`Read(**)` 是合法规则；本切片改用 `Task(**)` 与
     `Read(../secret/**)` 作为 Dropped 样例，未加特判。
   - 边界键只进 strict schema、不进发布 schema：`schemas/` 不可改且发布字节必须稳定，
     所以 `input_schema` 不宣告六个边界键；managed policy 的 strict 校验认识它们。
   - PathGlob 激活从未生效的既有缺陷：激活规则不经过引擎构造、matcher 未编译；
     本切片新增 `PermissionEngine::compile_rule_globs` 并在 `allows` 中调用。
   - `crates/kiana-config/src/settings/permissions.rs` 与
     `crates/kiana-interactive/src/interactive_mode/commands/permissions.rs` 零改动的说明
     （两个 helper 签名不变）。
5. **未做/偏离**：明确列出本切片未覆盖的范围（例如 MCP 注解、Domain 运行时匹配、
   `allow/deny/ask` 之外的 settings 归并）。
6. **风险**：语义边界、兼容性、后续切片（S7 文档与全量回归）需注意的点；特别是
   面板诊断去重只按 `key_path`（不同层同一 key_path 只报第一层的 scope 前缀）。

任务书的语义口径优先于你的个人判断；若实现中发现问题书内部矛盾，选择更保守
（更 fail-closed）的一种并在报告第 4 节记录。
