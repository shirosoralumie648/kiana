## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖；根与各 crate 的 `Cargo.toml`、`Cargo.lock` 必须零改动。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`。若新增代码有格式差异，手动按
   rustfmt 风格修正；`kiana-session` 存在**开工前就有的**基线差异，不得顺手格式化别的文件。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；不得放宽既有断言；不得改测试超时。
5. **`schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、
   `reference_project/` 零改动**。
6. **只改下列文件**：
   - `crates/kiana-session/src/agent_definition/mod.rs`（`with_default_roots` 签名与实现、
     文档注释、新增 AC05 单测）
   - `crates/kiana-session/src/agent_session/subagent.rs`（`load_subagent_definition` 传信任值、
     文档注释）
   - `crates/kiana-session/tests/subagent_runner.rs`（新增 AC06 集成测试与导入）
   - `docs/plans/slices/WP07-S2_result.md`（新建，结果报告）
   `git diff --stat` 应只出现上述前三个文件；不得顺手格式化、不得改无关内容。
7. **JSON 与协议**：本切片不写磁盘 JSON、不发模型 JSON、不改协议；若新增日志/错误文本，
   保持纯字符串，不引入 `serde_json` 序列化。
8. **单线程约束**：不新增 `spawn` / 线程 / `Send` 改造；集成测试沿用 `common::run`（LocalSet）。
9. **取消语义**：本切片不新增异步等待点；不引入超时替代取消。
10. **注释语言**：简体中文注释与文档；测试名、错误码、标识符保持英文。不得写
    「TS 源：...」式历史溯源注释。
11. **测试隔离**：不得用 `std::env::set_var` 改进程环境变量；不得读写真实用户 agent 目录或
    `/etc/kiana/agents` 的内容做断言；全部用临时目录与唯一文件名。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-session
cargo check -p kiana-coding-agent -p kiana-interactive
cargo nextest run -p kiana-session -E 'test(/default_roots_include_project_agents_only_when_trusted|project_subagent_definition_requires_project_trust/)'
cargo nextest run -p kiana-session
cargo clippy -p kiana-session
cargo fmt --check -p kiana-session
git diff --stat -- Cargo.toml Cargo.lock schemas
git diff --stat
git diff --check
git status --porcelain
```

期望：

- 两个 `cargo check` 退出 0（第二个证明下游 crate 不受签名变更影响）。
- 定向 nextest 恰好运行 2 个用例、2 个通过（记录 `Summary ... 2 tests run: 2 passed`）。
- `cargo nextest run -p kiana-session` 全绿；若有个别已知时序 flake，重跑一次确认并在报告
  如实记录测试名与两轮结果。
- `cargo clippy -p kiana-session` 退出 0；warning 数量与开工前基线一致，不新增 warning，
  不得用 `#[allow(...)]` 压制新增告警。
- `cargo fmt --check -p kiana-session`：**开工前先跑一次记录基线文件清单**（预计 18 个文件、
  54 处差异，来自既有代码与 rustfmt 1.10.0）。改动后再跑，退出码可为 1（基线差异仍在），
  但报告必须给出两轮输出对比，证明三个被改文件没有新增格式差异；若有，手动修正并复跑。
- `git diff --stat -- Cargo.toml Cargo.lock schemas` 无输出。
- `git diff --stat` 只出现三个代码/测试文件（外加结果报告为未跟踪）。
- `git diff --check` 退出 0（无空白错误）。
- `git status --porcelain` 与开工状态相比只增加本切片条目；不得出现 `*.snap.new`。

已知环境限制：全量 workspace nextest 的 daemon/socket 限制不在本切片范围内。

## 报告要求（写入 `docs/plans/slices/WP07-S2_result.md`）

六节，简体中文：

1. **目标达成**：AC05、AC06 逐条对照——签名、过滤位置、调用点传值、两个测试名与断言口径；
   同时说明 User/Policy root 未受影响。
2. **改动清单**：逐文件给出位置（函数名或行号区间）、增删行数、改动摘要；文档注释改动逐条
   列出文件:行、原文与改后。
3. **验证输出**：上面每条命令的退出码与关键输出（两个 check、定向 nextest Summary、全量
   kiana-session Summary、clippy 结论、fmt 两轮基线对比、`git diff --stat` 范围）。
4. **与任务书的偏差**：实际实现与任务书要求不同的地方及原因；没有则写「无」。
5. **未做/偏离**：明确列出未覆盖内容（例如文档更新归 S8、loader 缓存归 WP12、技能与 hooks
   的门禁归各自 WP）与发现的后续建议（只记录，不改）。
6. **风险**：签名变更对 WP12 新增调用入口的传导、未受信时 available 列表变化对用户提示的
   影响、项目定义与其他项目资源（skills/hooks）门禁不一致的窗口期。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更 fail-closed、
更少承诺）的一种并在报告第 4 节记录。
