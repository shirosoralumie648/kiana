## 硬性约束（本切片）

1. **Git**：只允许读（`git log`/`git status`/`git diff`）。禁止 `git commit`、`git push`、
   `git stash`、`git reset`、`git checkout`、`git restore`、改分支、`git add`。
2. **只改下列文件**：
   - `crates/kiana-hooks/src/event.rs`
   - `crates/kiana-hooks/src/input.rs`
   - `crates/kiana-hooks/src/lib.rs`（仅文档）
   - `crates/kiana-hooks/Cargo.toml`（仅 `[dev-dependencies]` 加 `insta`）
   - `crates/kiana-hooks/tests/hooks_event_matrix.rs`（新建）
   - `crates/kiana-hooks/tests/hooks_input_v2.rs`（新建）
   - `crates/kiana-hooks/tests/snapshots/*.snap`（新建，须提交）
   - `crates/kiana-config/tests/hook_trust_settings.rs`（新建）
   - `docs/plans/slices/WP06-S1_result.md`（报告）
   其它任何文件都不改；`reference_project/`、`schemas/`、`ARCHITECTURE.md`、
   `docs/implementation/`、`docs/plans/` 的其它文件、根 `Cargo.toml`、`Cargo.lock` 一律不碰。
3. **格式**：禁止用 `cargo fmt` 修改文件；只能 `cargo fmt --check`。手写代码须符合 rustfmt
   风格（4 空格缩进、行宽 100、尾逗号）。若 `--check` 报差异，手工改代码而不是跑 fmt。
4. **依赖零变化**：`Cargo.lock` 必须无 diff；唯一允许的清单改动是
   `crates/kiana-hooks/Cargo.toml` 的 `[dev-dependencies]` 增加
   `insta = { workspace = true }`。不得升级版本、不得新增其它依赖。
5. **测试**：不得删除用例、不得加 `#[ignore]`、不得放宽既有断言。既有
   `config_change_event_contract` 只允许把 `ALL.len()` 的期望值从 11 改成 15（并按需追加
   新事件断言），`ALL[10] == ConfigChange` 必须保留。测试只使用 `tempfile` 临时目录，
   不得读写真实的 `~/.kiana`、不得改进程环境变量。
6. **JSON**：任何进入快照或落盘的 JSON 都经 `kiana_json`（`stringify` /
   `stringify_pretty`）；测试断言的是序列化后的字符串，不是 `Value` 的 Debug。
7. **语言**：新增/修改的注释、doc comment、测试名以外的说明文字一律简体中文；
   JSON 字段名、错误文案标识符保持英文。测试函数名英文。
8. **范围**：不得顺手实现后续切片的内容——不新增 `config.rs` 字段、不改 runner 行为、
   不改会话侧、不新增任何 handler 类型。`metadata()` 只做数据，不做执行逻辑。
9. **快照**：提交 `*.snap`，不得留下 `*.snap.new`（生成后普通跑一遍确认）。
10. **报告**：最后写 `docs/plans/slices/WP06-S1_result.md`（六节，简体中文）。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

先设置环境（每个 shell 都要）：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

### 1. 开工基线

```bash
git log -1 --format='%H %s'
git status --porcelain
```

期望：HEAD 为 `652a6bd`；工作区只有本切片开始前的已知条目（用户未提交的
`docs/plans/**` 修改、`Kiana_Work_*.md`、`docs/plans/logs/**` 等），不得包含本切片尚未
产生的结果文件。

### 2. AC 门禁（先生成快照，再普通跑）

```bash
INSTA_UPDATE=always cargo nextest run -p kiana-hooks -E 'binary(hooks_event_matrix)'
INSTA_UPDATE=always cargo nextest run -p kiana-hooks -E 'binary(hooks_input_v2)'
cargo nextest run -p kiana-hooks -E 'binary(hooks_event_matrix)'
cargo nextest run -p kiana-hooks -E 'binary(hooks_input_v2)'
cargo nextest run -p kiana-config -E 'binary(hook_trust_settings)'
```

通过判据：5 条全部退出 0；每条至少命中 1 个测试（hooks_event_matrix ≥ 3、
hooks_input_v2 ≥ 6、hook_trust_settings ≥ 1）；`git status --porcelain` 中出现
`crates/kiana-hooks/tests/snapshots/*.snap`（每个快照用例一个文件），且**没有**
`*.snap.new`。

### 3. 回归

```bash
cargo check -p kiana-hooks -p kiana-session -p kiana-interactive -p kiana-coding-agent
cargo nextest run -p kiana-hooks
cargo nextest run -p kiana-config
cargo nextest run -p kiana-session
cargo test --doc -p kiana-hooks
cargo clippy -p kiana-hooks -p kiana-config
cargo fmt --check -p kiana-hooks -p kiana-config
```

通过判据：全部退出 0。`kiana-hooks` 全量应 ≥ 60 个既有测试 + 新增测试；
`kiana-config` 全量 913 个左右；`kiana-session` 全量 1074 个左右（数字以实际为准，
零失败即可）。clippy 不得新增 warning（与开工基线同数或更少）。若出现已知时序 flake
（见 `CLAUDE.md`），重试两次并单独复跑，照实记录；不得改测试或加 `#[ignore]`。

**已知环境限制**：codex 沙箱不能创建 socket（wiremock / MockProvider / daemon bind 均
EPERM）。`kiana-session` / `kiana-config` 的部分测试在沙箱内可能失败；逐条记录测试名与
完整错误文本，标注「已知环境限制（沙箱 EPERM）」，不得修改测试绕过。

### 4. 收尾检查

```bash
git diff --stat -- Cargo.toml Cargo.lock
git status --porcelain -- reference_project schemas ARCHITECTURE.md docs/implementation
find . -name '*.snap.new' -not -path './target/*' -not -path './.git/*'
git diff --check
git diff --stat
git diff -- crates/kiana-hooks/src/event.rs crates/kiana-hooks/src/input.rs | head -200
```

期望：

- 第一条无输出（根 `Cargo.toml` 与 `Cargo.lock` 零改动）。
- 第二条无输出（受保护目录零改动）。
- `find` 无输出。
- `git diff --check` 退出 0。
- `git diff --stat` 只出现允许清单里的文件；新文件在 `git status` 中为 `??`。
- 最后一条用于人工核对事件与字段序（见报告逐项粘贴关键片段）。

## 报告要求（写入 `docs/plans/slices/WP06-S1_result.md`）

六节，简体中文：

1. **目标达成**：逐项说明 4 个新事件、`metadata()` 矩阵、`HookInput` v2 字段与构造器、
   `matcher_subject` 扩展、`lib.rs` 文档、三组测试的完成情况；对照 AC01 / AC04 / AC05
   逐条给结论。
2. **改动清单**：逐文件给出改动位置（行号区间）、增删行数、摘要；贴出 `HookInput`
   最终字段顺序与 `HookEvent::ALL` 最终顺序；贴出 `git diff --stat` 实际输出与
   `crates/kiana-hooks/tests/snapshots/` 下的快照文件名。
3. **验证输出**：上面每条命令的退出码与关键输出（AC 门禁各 Summary、回归各 Summary、
   clippy 各 crate warning 数、fmt --check 结果、四条收尾检查、`git status --porcelain`
   开工/收尾对比）。沙箱失败逐条列出测试名与错误。
4. **与任务书的偏差**（**必须记录规格计数漂移**）：实际实现与任务书写法不同的地方及原因；
   重点说明 WP06 规格的「14 事件」与实现的 15 事件（含 `ConfigChange`）之差，以及快照
   因此为 15 行；没有其它偏差则写「无」。
5. **未做/偏离**：明确列出本切片未覆盖、留给后续切片的内容（例如 runner 对新事件的
   执行语义、配置解析新字段、会话侧接入、`hookTrust` 配置键）；如实说明哪些测试因沙箱
   未跑通、本机是否需要复跑。
6. **风险**：后续切片（S2 配置、S4 会话侧、S6/S7 事件接入、S10 信任）会依赖的锚点——
   `metadata()` 的字段名与矩阵取值、`HookInput` 的字段顺序（字节快照）、`receiver` 侧的
   `required_input_fields` 约定；指出哪些取值一旦改动需要同步快照与 `lib.rs` 文档。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更少承诺、
与现状更贴合）的一种并在报告第 4 节记录。
