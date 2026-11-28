## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖；根与各 crate 的 `Cargo.toml`、`Cargo.lock` 必须零改动。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`。若新增代码有格式差异，手动按
   rustfmt 风格修正；`kiana-resources` 若存在**开工前就有的**基线差异，不得顺手格式化别的文件。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；不得放宽既有断言；不得改测试超时。
   本切片唯一允许的既有断言改动是 AC07 的项目 `AGENTS.md` 由 `any` 改为 `!any`（增强）。
5. **`schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、`spec/`、
   `reference_project/` 零改动**。
6. **只改下列文件**：
   - `crates/kiana-resources/src/loader/context_files.rs`（3 参入口、2 参委托、文档注释）
   - `crates/kiana-resources/src/loader/mod.rs`（第 24 步传信任值、该处注释）
   - `crates/kiana-resources/tests/resource_loader.rs`（AC07 翻转、AC08 新测试与导入）
   - `docs/plans/slices/WP07-S3_result.md`（新建，结果报告）
   `git diff --stat` 应只出现上述前三个文件；不得顺手格式化、不得改无关内容。
7. **JSON 与协议**：本切片不写磁盘 JSON、不发模型 JSON、不改协议；不引入 `serde_json` 序列化。
8. **单线程约束**：不新增 `spawn` / 线程 / `Send` 改造；AC08 用普通 `#[test]`，既有
   `#[tokio::test(flavor = "current_thread")]` 保持原样。
9. **取消语义**：本切片不新增异步等待点；不引入超时替代取消。
10. **注释语言**：简体中文注释与文档；测试名、错误码、标识符保持英文。不得新增
    「TS 源：...」式历史溯源注释；既有行原样保留。
11. **测试隔离**：不得用 `std::env::set_var` 改进程环境变量；不得读写真实 `~/.kiana` 或
    `/etc/kiana` 的内容做断言；全部用 `TestDirs` 临时目录与唯一文件名。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-resources
cargo check -p kiana-coding-agent -p kiana-interactive
cargo nextest run -p kiana-resources -E 'test(/should_skip_project_resources_that_require_trust_when_project_is_not_trusted|trusted_context_file_loading_matches_the_legacy_two_arg_entry/)'
cargo nextest run -p kiana-resources -E 'test(/should_skip_project_resources_that_require_trust|should_discover_system_md_from_cwd_kiana|should_discover_append_system_md|should_load_user_extensions_before_trust_and_reuse_them_after_trust_resolves|should_apply_project_built_in_extension_overrides_after_trust_resolves/)'
cargo nextest run -p kiana-resources
cargo clippy -p kiana-resources
cargo fmt --check -p kiana-resources
git diff --stat -- Cargo.toml Cargo.lock schemas
git diff --stat
git diff --check
git status --porcelain
```

期望：

- 两个 `cargo check` 退出 0（第二个证明 SDK 导出与下游 crate 不受影响）。
- 定向 nextest 恰好运行 2 个用例、2 个通过（记录 `Summary ... 2 tests run: 2 passed`）。
- 信任相关回归筛选至少命中 5 个用例且全绿（`SYSTEM.md` / `APPEND_SYSTEM.md` / 扩展信任
  两类既有门禁不回归）。
- `cargo nextest run -p kiana-resources` 全绿；若有个别已知时序 flake，重跑一次确认并在报告
  如实记录测试名与两轮结果。
- `cargo clippy -p kiana-resources` 退出 0；warning 数量与开工前基线一致，不新增 warning，
  不得用 `#[allow(...)]` 压制新增告警。
- `cargo fmt --check -p kiana-resources`：**开工前先跑一次记录基线文件清单与差异数**；
  改动后再跑，退出码可为 1（基线差异仍在），但报告必须给出两轮输出对比，证明三个被改文件
  没有新增格式差异；若有，手动修正并复跑。
- `git diff --stat -- Cargo.toml Cargo.lock schemas` 无输出。
- `git diff --stat` 只出现三个代码/测试文件（外加结果报告为未跟踪）。
- `git diff --check` 退出 0（无空白错误）。
- `git status --porcelain` 与开工状态相比只增加本切片条目；不得出现 `*.snap.new`。

已知环境限制：全量 workspace nextest 的 daemon/socket 限制不在本切片范围内。

## 报告要求（写入 `docs/plans/slices/WP07-S3_result.md`）

六节，简体中文：

1. **目标达成**：AC07、AC08、D8 逐条对照——3 参签名、2 参委托、未受信早返回位置、loader
   第 24 步传值、两个测试名与断言口径；说明 AC03（resources 侧常量绑定）已由 S1 覆盖、本切片
   保持原样。
2. **改动清单**：逐文件给出位置（函数名或行号区间）、增删行数、改动摘要；文档注释改动逐条
   列出文件:行、原文与改后。
3. **验证输出**：上面每条命令的退出码与关键输出（两个 check、定向 nextest Summary、信任回归
   筛选命中数与 Summary、全量 kiana-resources Summary、clippy 结论、fmt 两轮基线对比、
   `git diff --stat` 范围）。
4. **与任务书的偏差**：实际实现与任务书要求不同的地方及原因；没有则写「无」。
5. **未做/偏离**：明确列出未覆盖内容（headless warning 归 S4、文档归 S8、指令缓存归 WP12、
   `index.rs`/`sdk_exports.rs` 未改的原因）与发现的后续建议（只记录，不改）。
6. **风险**：2 参入口默认受信对既有 SDK 调用方的影响；未受信时全局文件仍加载导致的项目/全局
   指令混载窗口；技能、hooks 等项目资源门禁尚未对齐的窗口期。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更 fail-closed、
更少承诺）的一种并在报告第 4 节记录。
