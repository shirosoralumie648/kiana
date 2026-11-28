## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖；根与各 crate 的 `Cargo.toml`、`Cargo.lock` 必须零改动。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`。若新增代码有格式差异，手动按
   rustfmt 风格修正；不得顺手格式化无关文件。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；不得放宽既有断言；不得改测试超时。
   本切片只新增测试与测试内辅助结构。
5. **生产代码零改动**：`crates/kiana-config/src/**` 与 `crates/kiana-coding-agent/src/**`
   不得有任何 diff；`schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、
   `spec/`、`reference_project/`、`docs/plans/plan/` 同样零改动。
6. **只改下列文件**：
   - `crates/kiana-config/tests/trust_manager.rs`（AC20、AC26 两个测试，追加到末尾）
   - `crates/kiana-config/tests/project_trust.rs`（AC21 的 `LockOnSelectUi` 与测试）
   - `crates/kiana-coding-agent/tests/regressions_gate_fixes.rs`（AC19、AC22、AC27 三个测试）
   - `docs/plans/slices/WP07-S5_result.md`（新建，结果报告）
   `git diff --name-only` 应只出现前三个测试文件；不得顺手格式化、不得改无关内容。
7. **JSON 规则**：测试夹具里写 `trust.json` 的 `{not-json` 与空字节是规格要求的坏数据，
   用 `fs::write` 写字面量即可；不得为此新增生产序列化代码。
8. **单线程约束**：不新增线程；测试沿用既有形式（`#[test]` / `#[tokio::test]`），
   async 测试用默认 current_thread 运行时。
9. **取消语义**：本切片无生产代码，不涉及。
10. **文案语言**：注释与报告用简体中文；标识符、测试名、断言文案用英文。不要新增
    「TS 源：...」式历史溯源注释；可引用 AC 编号。
11. **测试隔离**：不得用 `std::env::set_var` 改进程环境变量（`trust_manager.rs` 的
    `ENV_LOCK`/`HomeGuard` 留给既有 HOME 用例，新用例不用）。全部用 `TempDir`；
    不得读写真实 `~/.kiana` 或 `/etc/kiana`。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-config
cargo check -p kiana-coding-agent
cargo nextest run -p kiana-config -E 'test(/reports_lock_contention_for_reads_and_writes|ui_selection_propagates_trust_store_write_failure|takes_over_stale_lock_left_by_killed_process/)'
cargo nextest run -p kiana-config
cargo nextest run -p kiana-coding-agent -E 'test(/agents_only_project_reads_trust_store_and_aborts_on_corrupt_file|approve_flag_skips_corrupt_trust_store|zero_byte_trust_store_aborts_and_recovers_after_delete/)'
cargo nextest run -p kiana-coding-agent --test regressions_gate_fixes
cargo nextest run -p kiana-coding-agent
cargo clippy -p kiana-config
cargo clippy -p kiana-coding-agent
cargo fmt --check -p kiana-config
cargo fmt --check -p kiana-coding-agent
git diff --stat -- Cargo.toml Cargo.lock schemas
git diff --name-only
git diff --check
git status --porcelain
```

期望：

- 两个 `cargo check` 退出 0。
- 定向 `kiana-config` 恰好 3 个用例全绿；定向 `kiana-coding-agent` 恰好 3 个用例全绿。
- `cargo nextest run -p kiana-config` 全绿。
- `cargo nextest run -p kiana-coding-agent --test regressions_gate_fixes` 全绿
  （该测试二进制不使用 socket，必须在沙箱内真实通过）。
- `cargo nextest run -p kiana-coding-agent`：记录全量结果。本环境沙箱不能创建 socket，
  已知 50 个失败（`product_e2e` 10、`config_cli`/`config_headless`/`package_command_paths`
  34、`config_crash`/`config_env_e2e` 5、`cli_smoke` 1）。逐条核对失败仍全部是
  `Operation not permitted` / EPERM；**本切片新增的 3 个用例不得出现在失败列表**。
- `cargo clippy`：两个 crate 均退出 0；warning 数量不高于开工基线，不新增 warning，
  不得用 `#[allow(...)]` 压制新增告警。
- `cargo fmt --check`：**开工前先对两个 crate 各跑一次记录基线**；改动后再跑，报告给出
  两轮对比；若有新增格式差异，手动修正并复跑。
- `git diff --stat -- Cargo.toml Cargo.lock schemas` 无输出。
- `git diff --name-only` 只出现三个测试文件（结果报告为未跟踪）。
- `git diff --check` 退出 0。
- `git status --porcelain` 与开工状态相比只增加本切片条目；不得出现 `*.snap.new`。

**已知环境限制**：若全量 `kiana-coding-agent` 出现上述 socket 失败，照实记录测试名与
`Operation not permitted` 错误文本并标注“已知环境限制”；不得修改 `MockProvider`、
`Workspace`、测试夹具，或把用例 `#[ignore]`。本切片新增的 6 个测试都不依赖 socket，
必须在沙箱内通过；若其中任何一个在沙箱内失败，属于真实实现/测试问题，必须修复。

## 报告要求（写入 `docs/plans/slices/WP07-S5_result.md`）

六节，简体中文：

1. **目标达成**：AC19、AC20、AC21、AC22、AC26、AC27 逐条对照——测试文件、测试名、
   夹具与断言口径；说明锁失败点为什么必须在 `select` 回调内创建（AC21），以及
   `FileTimes` 把 mtime 设成 `UNIX_EPOCH` 模拟 kill -9 遗留锁的原因（AC26）。
2. **改动清单**：逐文件给出位置（行号区间）、增删行数、改动摘要；新增测试列出测试名与
   断言要点；`LockOnSelectUi` 贴出实现。
3. **验证输出**：上面每条命令的退出码与关键输出（check、两组定向 nextest 的 Summary、
   `kiana-config` 全量、`--test regressions_gate_fixes`、`kiana-coding-agent` 全量、
   clippy 基线对比、fmt 两轮基线对比、`git diff --name-only` 范围）。
4. **与任务书的偏差**：实际实现与任务书要求不同的地方及原因；没有则写「无」。
5. **未做/偏离**：明确列出未覆盖内容（S6–S8 的范围）与发现的后续建议（只记录，不改）。
6. **风险**：锁重试的耗时特征（约 10×20ms）对慢机器的影响、过期锁测试对文件系统 mtime
   精度的依赖、AC21 依赖 UI 回调与写盘阶段的先后顺序（若生产实现调整七步顺序该测试的
   失败点会变化）。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更 fail-closed、
更少承诺）的一种并在报告第 4 节记录。
