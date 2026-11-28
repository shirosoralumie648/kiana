## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖；根与各 crate 的 `Cargo.toml`、`Cargo.lock` 必须零改动。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`。若新增代码有格式差异，手动按
   rustfmt 风格修正；不得顺手格式化无关文件。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；不得放宽既有断言；不得改测试超时。
   本切片只新增测试与函数，不改既有用例。
5. **`schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、`spec/`、
   `reference_project/`、`docs/plans/plan/` 零改动**。
6. **只改下列文件**：
   - `crates/kiana-coding-agent/src/cli/project_trust.rs`（三个新函数与三个单测、必要导入）
   - `crates/kiana-coding-agent/src/app.rs`（import 列表、`create_runtime_factory` 内一处调用）
   - `crates/kiana-coding-agent/tests/product_e2e.rs`（四个 E2E，追加到文件末尾）
   - `docs/plans/slices/WP07-S4_result.md`（新建，结果报告）
   `git diff --stat` 应只出现上述前三个文件；不得顺手格式化、不得改无关内容。
7. **JSON 规则**：生产代码不得新增 `serde_json` 序列化；磁盘 JSON 只能走既有 API
   （AC17 的 `trust.json` 必须经 `ProjectTrustStore::set` 写入，禁止手拼 JSON）。
   E2E 测试内可用 `serde_json::to_string(&requests[0])` 把已收到的请求体转成字符串做
   `contains` 断言（仅测试断言用途，与既有 e2e 一致）。
8. **单线程约束**：生产代码不新增 `spawn` / 线程；E2E 用普通 `#[test]`（测试自带进程隔离）。
9. **取消语义**：生产代码不新增异步等待点；不引入超时替代取消。
10. **文案语言**：注释与报告用简体中文；标识符、测试名、错误码用英文。AC15 的 warning
    文案是规格逐字锁定的英文，**不得翻译、不得改标点或空格**；不要新增「TS 源：...」式
    历史溯源注释。
11. **测试隔离**：生产代码与测试都不得用 `std::env::set_var` 改进程环境变量；E2E 只通过
    `Workspace` 的临时目录与 `command_for` 的显式环境运行，不得读写真实 `~/.kiana` 或
    `/etc/kiana` 做断言。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo check -p kiana-coding-agent
cargo nextest run -p kiana-coding-agent -E 'test(/formats_untrusted_project_warning_verbatim|should_warn_untrusted_project_follows_the_decision_table|warn_untrusted_project_writes_one_line_to_stderr/)'
cargo nextest run -p kiana-coding-agent -E 'test(/project_trust/)'
cargo nextest run -p kiana-coding-agent -E 'test(/untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode|approve_flag_loads_project_instructions_without_warning|no_approve_overrides_stored_trust_true|help_and_list_models_never_print_the_untrusted_warning/)'
cargo nextest run -p kiana-coding-agent --test product_e2e
cargo nextest run -p kiana-coding-agent
cargo clippy -p kiana-coding-agent
cargo fmt --check -p kiana-coding-agent
git diff --stat -- Cargo.toml Cargo.lock schemas
git diff --stat
git diff --check
git status --porcelain
```

期望：

- `cargo check -p kiana-coding-agent` 退出 0。
- 三个新单测定向运行恰好 3 个用例、3 个通过（`Summary ... 3 tests run: 3 passed`）。
- `project_trust` 筛选覆盖 `cli/project_trust.rs` 既有 5 个单测 + 新增 3 个，全绿。
- 四个新 E2E 定向运行 4 个用例全绿；`--test product_e2e` 全绿。
- `cargo nextest run -p kiana-coding-agent`：全绿优先；若出现失败，必须逐条记录测试名、
  错误文本与判定（环境限制 / 真实回归），已知时序 flake 重跑一次再报。
- `cargo clippy -p kiana-coding-agent` 退出 0；warning 数量不高于开工基线，不新增 warning，
  不得用 `#[allow(...)]` 压制新增告警。
- `cargo fmt --check -p kiana-coding-agent`：**开工前先跑一次记录基线**；改动后再跑，报告给出
  两轮对比，证明被改文件没有新增格式差异；若有，手动修正并复跑。
- `git diff --stat -- Cargo.toml Cargo.lock schemas` 无输出。
- `git diff --stat` 只出现三个代码/测试文件（外加结果报告为未跟踪）。
- `git diff --check` 退出 0（无空白错误）。
- `git status --porcelain` 与开工状态相比只增加本切片条目；不得出现 `*.snap.new`。

**已知环境限制（重要）**：codex 沙箱内不能创建 socket，`TcpListener::bind(("127.0.0.1", 0))`
返回 `EPERM`。`product_e2e.rs` 的 `MockProvider::start()` 依赖该调用，因此四个新 E2E 与既有
e2e 在沙箱内**必然**失败。处理方式：

- 照常执行上述命令，在报告中如实记录失败用例名与 `Operation not permitted` 错误文本，
  并明确标注“环境限制，待审查方在本机复跑”；
- **不得**为规避该限制而修改 `MockProvider`、`Workspace`、测试结构，或把用例 `#[ignore]`；
- 单测与 `cargo check`/`clippy`/`fmt` 必须真实跑通，不得跳过。

## 报告要求（写入 `docs/plans/slices/WP07-S4_result.md`）

六节，简体中文：

1. **目标达成**：AC15、AC16、AC17、AC18 逐条对照——三个函数签名与文案逐字形态、决策表
   9 条、app.rs 插入位置与实参、四个 E2E 的断言口径；说明信任值与 `has_resources` 的取值
   来源。
2. **改动清单**：逐文件给出位置（函数名或行号区间）、增删行数、改动摘要；新函数与调用点
   贴出关键代码；新增测试列出测试名与断言要点。
3. **验证输出**：上面每条命令的退出码与关键输出（check、三组定向 nextest 的 Summary、
   `--test product_e2e` 与全量 `kiana-coding-agent` 的结果、clippy 结论、fmt 两轮基线对比、
   `git diff --stat` 范围）。沙箱 socket 失败按上节要求记录。
4. **与任务书的偏差**：实际实现与任务书要求不同的地方及原因；没有则写「无」。
5. **未做/偏离**：明确列出未覆盖内容（S5–S8 的范围）与发现的后续建议（只记录，不改）。
6. **风险**：warning 只在首次创建 runtime 时输出的语义边界（例如会话中途信任状态变化不会
   再次提示）；`--help`/`--list-models` 依赖参数抑制而非路径分叉的脆弱点；其它既有 headless
   输出通道（JSON/RPC）收到 stderr warning 的兼容性。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更 fail-closed、
更少承诺）的一种并在报告第 4 节记录。
