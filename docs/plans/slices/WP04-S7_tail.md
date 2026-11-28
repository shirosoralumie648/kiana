## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖，根与各 crate 的 `Cargo.toml`、`Cargo.lock` 必须零改动。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`；若报告差异，手动按风格修正
   （本切片原则上只改 Markdown，理论上不应触发 fmt 差异）。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；不得改测试文件。特别是
   `crates/kiana-interactive/tests/permissions_dialog.rs` 中 `Ignored malformed` 的
   **负断言**必须保留（它断言该文案不再出现），不得为了让 grep 清零而删除。
5. **`schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、
   `reference_project/` 零改动**；`ARCHITECTURE.md` 只核对不修改。
6. **代码改动只允许纯注释修正**：仅当注释与 S1–S6 的已落地行为直接矛盾时可改，且必须
   逐条写进报告第 2 节，附文件:行与前后文；不得改任何代码 token、文档注释以外的字符串、
   文案、测试。不得借机重构或“清理重复实现”，发现重复只在报告第 5 节记录建议。
7. **只改下列文件**：
   - `docs/guide/permissions.md`
   - `docs/guide/settings.md`
   - `docs/guide/cli.md`
   - `docs/guide/skills-and-extensions.md`
   - `docs/COMMON_MISTAKES.md`
   - `docs/plans/slices/WP04-S7_result.md`（新建，结果报告）
   - 如确有必要，`crates/*/src` 中与行为矛盾的过时注释（纯注释 diff，报告逐条列出）。
   `git diff --stat` 应只出现上述文件；不得顺手格式化或改无关内容。
8. **文档语言与风格**：简体中文；字段名、错误码、命令、路径保持英文原样；示例 JSON 必须
   可解析且符合当前实现；沿用各页面既有的表格/列表风格，不新增大段重复内容。
9. **事实口径**：只写任务书「行为事实」里的内容，不发明功能（例如不要写 doctor 已展示诊断、
   不要写 Domain 支持通配、不要写可以按顶层 settings 键配置边界键）。开放问题要如实标注
   「当前行为 / 待确认」。
10. **`kiana-json` 与单线程约束**：本切片不写运行时代码；若涉及注释提到 JSON 序列化，
    保持「磁盘/模型/协议 JSON 走 `kiana-json`」的正确口径。
11. **测试门禁**：六 crate nextest 必须全绿（既有测试零失败）；clippy 无新增 warning；
    fmt check 通过且未修改文件。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo nextest run -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent
cargo clippy -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent
cargo fmt --check -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent
rg -n "^kiana-permissions\s+->" ARCHITECTURE.md
rg -n "^\| (ignore|url) \|" ARCHITECTURE.md
grep -rn "Ignored malformed" crates/*/src docs/guide docs/COMMON_MISTAKES.md scripts
git diff --stat -- Cargo.toml Cargo.lock schemas
git diff --check
git status --porcelain
```

期望：

- nextest 六 crate 全绿（记录 `Summary ... N tests run: N passed`）。
- clippy 无新增 warning（与改动前基线一致）。
- fmt check 退出 0。
- `rg "^kiana-permissions\s+->" ARCHITECTURE.md` 命中 `:115` 且内容为
  `kiana-permissions   -> kiana-core, kiana-sandbox`。
- `rg "^\| (ignore|url) \|"` 分别命中 `ignore 0.4.33` 与 `url 2.5.8`。
- `grep -rn "Ignored malformed" crates/*/src docs/guide docs/COMMON_MISTAKES.md scripts`
  零命中（测试里的负断言不在该范围）。
- `git diff --stat -- Cargo.toml Cargo.lock schemas` 无输出。
- `git diff --check` 退出 0（无空白错误）。

已知环境限制：全量 nextest 的 daemon/时序 flake 不在本切片范围内；若个别既有测试偶发
失败，重跑一次确认，并在报告中如实记录测试名与最终结果。

## 报告要求（写入 `docs/plans/slices/WP04-S7_result.md`）

六节，简体中文：

1. **目标达成**：AC28 与 DoD 4/5 逐条对照——五节位置与标题、settings/cli/skills/COMMON_MISTAKES
   的改动点、DoD 5 三个必写点的原文摘录；六 crate 测试结果。
2. **改动清单**：逐文件给出位置（标题或行号区间）、增删行数、改动摘要；若做了纯注释修正，
   逐条列出文件:行、原文与改后。
3. **验证输出**：上面每条命令的退出码与关键输出（nextest Summary、clippy 结论、fmt 退出码、
   四条 grep 的原始命中/空输出、`git diff --stat` 范围）。
4. **与任务书的偏差**：实际文档与任务书要求不同的地方（措辞、位置、示例）及原因；没有则写
   「无」。
5. **未做/偏离**：明确列出未覆盖内容（例如 doctor 集成、Claude 顶层边界键兼容、
   Domain 通配、`path:` 隐式 glob）与发现的重复实现/过时注释建议（只记录，不改）。
6. **风险**：文档与实现可能再次漂移的点、兼容性口径（`Bash(cmd)` 精确化、`/` 根与 Claude
   不同）、后续 WP07/08 需要复用的规则语义。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更 fail-closed、
更少承诺）的写法并在报告第 4 节记录。
