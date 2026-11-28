## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`、
   `git log`、`git rev-parse`。
2. **本切片是文档切片**：只允许修改下列 5 个 Markdown 文件，并新建 1 份结果报告：
   - `docs/guide/settings.md`
   - `docs/guide/subagents.md`
   - `docs/guide/headless.md`
   - `docs/guide/cli.md`
   - `docs/guide/troubleshooting.md`
   - `docs/plans/slices/WP07-S8_result.md`（新建）
   `git diff --name-only` 应只出现上述 5 个文档；`docs/guide/memory.md`、
   `crates/**`、`tests/**`、`schemas/**`、`Cargo.toml`、`Cargo.lock`、`ARCHITECTURE.md`、
   `CLAUDE.md`、`docs/implementation/`、`docs/plans/plan/`、`spec/`、`reference_project/`
   必须零改动。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`。本切片不改代码，正常情况下
   不会有任何格式差异；若 `--check` 报差异，照实记录，**不得运行 `cargo fmt` 修复**。
4. **依赖零变化**：不得新增或升级依赖；`Cargo.toml`、`Cargo.lock` 必须零改动。
5. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；不得放宽既有断言；不得改测试
   超时。本切片不新增测试。
6. **不得改代码**：`crates/**` 一行不动。若发现实现与任务书「现状事实」不一致，以实现为准
   修正文档，并在报告第 4 节列出偏差。
7. **只改 Markdown**：不得在文档中新增「TS 源：...」式溯源注释；不得重排既有段落顺序、
   不得把未改动的章节重新换行（让 diff 尽量小、只含语义改动）。
8. **记忆文档只复核**：`docs/guide/memory.md` 保持原文不动。
9. **文案语言**：文档用简体中文；标识符、路径、命令、warning 文案保持英文原样。
10. **测试隔离**：本切片不写测试；跑测试时不得用 `std::env::set_var` 改进程环境变量
    （只跑既有测试）。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

### 1. 开工基线（改动前）

```bash
cargo clippy -p kiana-config -p kiana-resources -p kiana-session -p kiana-coding-agent -p kiana-interactive 2>&1 | tail -40
cargo fmt --check -p kiana-config -p kiana-resources -p kiana-session -p kiana-coding-agent -p kiana-interactive
git status --porcelain
```

记录 clippy 各 crate 的 warning 数与 fmt 退出码，作为报告第 3 节的基线。

### 2. AC09 门禁回归（5 组，文档改完后跑）

```bash
cargo nextest run -p kiana-hooks -E 'test(untrusted_project_and_local_sources_are_not_loaded)'
cargo nextest run -p kiana-builtin-extensions -E 'test(merges_global_and_trusted_project_servers_and_validates_entries)'
cargo nextest run -p kiana-config -E 'test(should_skip_project_settings_when_project_is_not_trusted)'
cargo nextest run -p kiana-resources -E 'test(/should_skip_project_resources_that_require_trust|should_discover_system_md_from_cwd_kiana|should_discover_append_system_md|should_load_user_extensions_before_trust_and_reuse_them_after_trust_resolves|should_apply_project_built_in_extension_overrides_after_trust_resolves/)'
cargo nextest run -p kiana-coding-agent -E 'test(/trust_store_read_error_aborts_startup_instead_of_warning|trust_store_write_error_aborts_startup/)'
```

通过判据：5 组全部退出 0；`kiana-resources` 组至少命中 5 个测试；`kiana-coding-agent`
组至少命中 2 个测试。若某条因沙箱限制失败，逐条记录测试名与完整错误文本并标注
「已知环境限制」，不得改测试或生产逻辑绕过。

### 3. DoD 全量门禁（7 个 crate）

```bash
cargo build -p kiana-env
cargo nextest run -p kiana-config
cargo nextest run -p kiana-resources
cargo nextest run -p kiana-session
cargo nextest run -p kiana-coding-agent
cargo nextest run -p kiana-interactive
cargo nextest run -p kiana-builtin-extensions
cargo nextest run -p kiana-hooks
```

通过判据：7 个 crate 全部零失败（忽略的、跳过的也需在报告列出）。`cargo build -p kiana-env`
必须先执行，否则部分测试因缺 daemon 二进制失败。若出现已知时序 flake（见 `CLAUDE.md`），
重试两次并单独复跑；若仍失败，照实记录测试名与错误文本并标注「已知 flake / 环境限制」，
**不得改测试或加 `#[ignore]`**。

### 4. 收尾检查

```bash
cargo fmt --check -p kiana-config -p kiana-resources -p kiana-session -p kiana-coding-agent -p kiana-interactive
git diff --stat -- Cargo.toml Cargo.lock ARCHITECTURE.md schemas
git diff --stat -- crates/kiana-config/tests/fixtures/trust
git diff --name-only
git diff --check
git status --porcelain
find . -name '*.snap.new' -not -path './target/*' -not -path './.git/*'
```

期望：

- `cargo fmt --check` 退出 0（与开工基线一致）。
- 两条 `git diff --stat` 无输出（依赖、`ARCHITECTURE.md`、`schemas`、trust fixture 零改动）。
- `git diff --name-only` 只出现 5 个 `docs/guide/*.md`；结果报告为未跟踪文件，不在 diff 中。
- `git diff --check` 退出 0（无空白错误）。
- `git status --porcelain` 相比开工状态只增加上述 6 个条目；不得出现 `*.snap.new`。
- `find` 无输出（无待审快照）。
- `reference_project/` 零改动（`git status --porcelain -- reference_project` 无输出）。

**已知环境限制**：codex 沙箱不能创建 socket（wiremock / MockProvider / daemon bind 均
EPERM），也不能原样继承 HOME。`kiana-coding-agent` 的 e2e 与部分 session 测试在沙箱内可能
失败；逐条记录测试名与完整错误文本，标注「已知环境限制（沙箱 EPERM）」，不得修改测试。
文档改动与这些失败无因果关系，须在报告第 3 节明确区分「与本切片无关的环境失败」与
「与本切片相关的失败」。

## 报告要求（写入 `docs/plans/slices/WP07-S8_result.md`）

六节，简体中文：

1. **目标达成**：逐文档列出改了哪一节、改了什么、与任务书哪条要求对应；`memory.md`
   复核结论（原文是否仍成立）；AC09 五组结果；DoD 7 crate 全量结果。
2. **改动清单**：逐文件给出改动位置（标题 + 行号区间）、增删行数、改动摘要；贴出
   新增的「什么会让项目需要信任」清单与 headless 新小节的最终文本；贴出
   `git diff --stat` 与 `git diff --name-only` 实际输出。
3. **验证输出**：上面每条命令的退出码与关键输出（clippy 基线各 crate warning 数、
   fmt 两轮、AC09 五组 Summary、7 个 crate 各自 Summary、四条收尾检查、
   `git status --porcelain` 开工/收尾对比）。沙箱失败逐条列出测试名与错误。
4. **与任务书的偏差**：实际改动与任务书写法不同的地方及原因（例如某节结构与任务书
   描述不符、某句实现与文档矛盾、行号漂移）；没有则写「无」。
5. **未做/偏离**：明确列出未覆盖内容与发现的后续建议（只记录，不改）；如实说明哪些测试
   因沙箱未跑通、本机是否需要复跑。
6. **风险**：文档描述与实现可能再次漂移的锚点（触发项清单、七步顺序、warning 文案、
   锁重试参数）；后续 WP（WP06 hooks、WP10 指令）改动这些语义时需要同步的文档位置。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更少承诺、
与实现更贴合）的一种并在报告第 4 节记录。
