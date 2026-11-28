## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖；根与各 crate 的 `Cargo.toml`、`Cargo.lock` 必须
   零改动。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`。若新增代码有格式差异，
   手动按 rustfmt 风格修正；不得顺手格式化无关文件。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；不得放宽既有断言；不得改测试
   超时。本切片只新增 2 个测试与 2 个 pub/pub(crate) 函数。
5. **只改下列文件**：
   - `crates/kiana-coding-agent/src/cli/project_trust.rs`（`auto_trust_candidate` + import +
     1 个单测）
   - `crates/kiana-coding-agent/src/app.rs`（调用替换 + import + 死分支简化，共 3 处）
   - `crates/kiana-interactive/src/interactive_mode/render.rs`（banner 文案提取 + 1 个测试
     模块）
   - `docs/plans/slices/WP07-S7_result.md`（新建，结果报告）

   `git diff --name-only` 应只出现上述 3 个源文件；`docs/guide/**`、`schemas/`、
   `ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、`spec/`、`reference_project/`、
   `docs/plans/plan/` 零改动。
6. **JSON 规则**：本切片不产生新的磁盘/模型/协议 JSON，不涉及 `kiana-json`。
7. **单线程约束**：不新增线程、不改 `LocalSet`/`spawn_local` 结构。
8. **取消语义**：本切片不改异步路径，不涉及 `CancellationToken`。
9. **文案语言**：注释与报告用简体中文；标识符、测试名、断言文案用英文。不得新增
   「TS 源：...」式历史溯源注释；banner 与 warning 文案保持英文原文逐字不变。
10. **测试隔离**：新增测试只用 `tempfile::TempDir` 与 `std::fs`；不得用
    `std::env::set_var` 改进程环境变量；不得读写真实 `~/.kiana` 或 `/etc/kiana`；
    不得依赖网络、socket、真实二进制。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-coding-agent -p kiana-interactive
cargo nextest run -p kiana-coding-agent -E 'test(auto_trust_candidate_requires_no_trust_requiring_resources)'
cargo nextest run -p kiana-coding-agent -E 'test(/trust_store_read_error_aborts_startup_instead_of_warning|trust_store_write_error_aborts_startup|untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode|approve_flag_loads_project_instructions_without_warning|no_approve_overrides_stored_trust_true|help_and_list_models_never_print_the_untrusted_warning|approve_flag_skips_corrupt_trust_store|agents_only_project_reads_trust_store_and_aborts_on_corrupt_file/)'
cargo nextest run -p kiana-coding-agent -E 'test(should_warn_untrusted_project_follows_the_decision_table)'
cargo nextest run -p kiana-interactive -E 'test(/formats_untrusted_project_banner_verbatim|interactive_mode_reload|interactive_mode_config_reload/)'
cargo clippy -p kiana-coding-agent -p kiana-interactive
cargo fmt --check -p kiana-coding-agent -p kiana-interactive
grep -c 'auto_trust_candidate' crates/kiana-coding-agent/src/app.rs
grep -c '!has_trust_requiring_project_resources(&session_cwd)' crates/kiana-coding-agent/src/app.rs
git diff --stat -- Cargo.toml Cargo.lock schemas
git diff --name-only
git diff --check
git status --porcelain
```

期望：

- `cargo check` 两个 crate 均退出 0。
- AC24 单测恰好 1 个全绿。
- 信任 e2e 回归组 8 个全绿；若某条因沙箱限制（无法 spawn、端口、HOME 权限等）失败，
  逐条记录测试名与完整错误文本并标注「已知环境限制」，不得修改测试或生产逻辑来绕过。
- AC18 决策表单测 1 个全绿。
- interactive 定向组全绿并记录命中数与耗时；其中 `formats_untrusted_project_banner_verbatim`
  必须在沙箱通过（不依赖终端/网络）。若 `interactive_mode_reload`/`interactive_mode_config_reload`
  因环境无法运行，记录具体错误，不得改测试。
- `cargo clippy` 退出 0；两个 crate 的 warning 数不高于开工基线（开工先各跑一次记录），
  不新增 warning，不得用 `#[allow(...)]` 压制新增告警。
- `cargo fmt --check`：**开工前先跑一次记录基线**；改动后再跑，报告给出两轮对比；
  若有新增格式差异，手动修正并复跑。
- 两条 `grep -c` 输出必须分别是 `1` 与 `0`。
- `git diff --stat -- Cargo.toml Cargo.lock schemas` 无输出。
- `git diff --name-only` 只出现 3 个源文件（结果报告为未跟踪，不在 diff 中）。
- `git diff --check` 退出 0。
- `git status --porcelain` 与开工状态相比只增加本切片条目；不得出现 `*.snap.new`。

**已知环境限制**：`kiana-coding-agent` 的 e2e 会启动真实二进制；沙箱不允许 bind 端口
或原样继承 HOME 时可能失败，照实记录错误文本并标注「已知环境限制」。本切片新增的
2 个测试（`auto_trust_candidate_requires_no_trust_requiring_resources` 与
`formats_untrusted_project_banner_verbatim`）都不依赖 socket/真实二进制，必须在沙箱内
通过；若它们失败，属于真实实现/测试问题，必须修复。

## 报告要求（写入 `docs/plans/slices/WP07-S7_result.md`）

六节，简体中文：

1. **目标达成**：AC24 四段单测逐条对照；AC25 banner 逐字测试与 AC18 复跑结果；死代码
   分支清理的等价性推导（从 `should_resolve_project_trust` 定义推出到达 else 时
   `has_trust_requiring_resources == false`，再推出原表达式恒 `true`）；既有信任 e2e
   回归组结果。
2. **改动清单**：逐文件给出位置（行号区间）、增删行数、改动摘要；贴出
   `auto_trust_candidate` 与 `format_untrusted_project_banner` 的最终实现。
3. **验证输出**：上面每条命令的退出码与关键输出（check、两个新单测 Summary、e2e 回归组
   Summary、AC18 Summary、interactive 定向组 Summary、clippy 两轮基线对比、fmt 两轮
   基线对比、两条 grep 实际输出、`git status --porcelain` 开工/收尾对比）。
4. **与任务书的偏差**：实际实现与任务书要求不同的地方及原因；没有则写「无」。
5. **未做/偏离**：明确列出未覆盖内容（S8 的文档更新、AC09 回归、七 crate 全量门禁）与
   发现的后续建议（只记录，不改）。
6. **风险**：`auto_trust_candidate` 只出现一次对 app.rs 注释用词的约束；banner 测试把
   `.kiana` 写死、依赖 `CONFIG_DIR_NAME` 当前值；死代码清理依赖
   `should_resolve_project_trust` 定义不变（未来新增分支需重审该 else）。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更 fail-closed、
更少承诺）的一种并在报告第 4 节记录。
