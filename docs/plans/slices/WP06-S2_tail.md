## 硬性约束（逐条遵守）

1. **git 只读**：不得运行任何会改动仓库状态的 git 命令（`commit` / `push` / `stash` /
   `reset` / `checkout` / `restore` / `clean` / `rebase` / `add`）。只允许 `git status`、
   `git diff`、`git log`、`git show` 等只读查询。
2. **文件白名单**（只允许写这些文件）：
   - `crates/kiana-hooks/src/config.rs`
   - `crates/kiana-hooks/src/error.rs`
   - `crates/kiana-hooks/src/if_condition.rs`（新建）
   - `crates/kiana-hooks/src/prompt.rs`（新建）
   - `crates/kiana-hooks/src/runner.rs`（只允许改动 5 的两处）
   - `crates/kiana-hooks/src/lib.rs`
   - `crates/kiana-hooks/Cargo.toml`（只允许 `[dependencies]` 加一行 `kiana-permissions`）
   - `crates/kiana-hooks/tests/hooks_config_v2.rs`（新建）
   - `Cargo.lock`（只允许因上面那条依赖新增**恰好一行**依赖边）
   - `docs/plans/slices/WP06-S2_result.md`（新建，报告）
   清单之外的任何文件都不得改动。
3. **依赖零升级**：不得改动任何版本号，不得新增除 `kiana-permissions` 以外的依赖。
   完成后自查 `git diff Cargo.lock`，内容必须只有一行（形如 `"kiana-permissions",`）。
4. **禁止 `cargo fmt` 修改文件**：只允许 `cargo fmt --check`；代码风格靠手写对齐。
   不得重排未改动代码的格式。
5. **不得删除测试、不得加 `#[ignore]`、不得放宽既有断言**。既有 6 个 config 单测与
   `tests/hooks_integration.rs` / `tests/hooks_event_matrix.rs` 必须原样通过。
6. **JSON 输出**：本切片不写磁盘 JSON；若需要序列化，走 `kiana_json`，不得直接用
   `serde_json::to_string` 写输出（`serde_json` 只用于解析与测试构造）。
7. **注释与文档文案**：代码注释、doc comment 用简体中文；错误消息、诊断 `code`、
   `warnings` 用英文。不得出现「参考实现」「TS 源」等历史溯源措辞。
8. **范围纪律**：只做任务书列出的改动。发现的问题写进报告「遗留」一节，不要顺手改。
9. **测试不得建 socket、不得起子进程、不得触网**（只测配置解析）。
10. **报告**：完成后写 `docs/plans/slices/WP06-S2_result.md`，六节：
    1) 改动摘要（逐文件）；2) AC06/AC07/AC08 对照（用例名 → 结论）；
    3) 验证命令与结果（逐条贴关键输出）；4) `git diff Cargo.lock` 实际内容；
    5) 遗留与风险；6) 与任务书不一致之处（如有，说明原因）。

## 验证命令（全部执行，结果写进报告）

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 1. 编译
cargo check -p kiana-hooks

# 2. 本切片 AC 用例
cargo nextest run -p kiana-hooks -E 'binary(hooks_config_v2)'

# 3. hooks 全部测试（含既有单测/集成/快照）
cargo nextest run -p kiana-hooks

# 4. 下游回归
cargo check -p kiana-session -p kiana-interactive -p kiana-coding-agent
cargo nextest run -p kiana-config -p kiana-session

# 5. doctest
cargo test --doc -p kiana-hooks

# 6. 静态检查
cargo clippy -p kiana-hooks -- -D warnings
cargo fmt --check -p kiana-hooks

# 7. 收尾自查
git status --short
git diff --stat
git diff Cargo.lock
```

注意：`cargo nextest run -p kiana-hooks` 若出现 `.snap.new`，说明快照被意外改变，
必须查明原因并恢复快照，不得提交 `*.snap.new`。若 `cargo fmt --check -p kiana-hooks`
在你改动前就已有差异，报告里贴出原始差异并说明你未引入新差异（用
`git stash` 被禁止——改为对比 `git diff` 中你改动文件的 hunk）。

失败时允许重试一次；仍失败则停止并把失败输出写进报告，不要绕过。
