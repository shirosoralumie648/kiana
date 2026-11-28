## 硬性约束（逐条遵守）

1. **git 只读**：不得运行任何会改动仓库状态的 git 命令（`commit` / `push` / `stash` /
   `reset` / `checkout` / `restore` / `clean` / `rebase` / `add`）。只允许 `git status`、
   `git diff`、`git log`、`git show` 等只读查询。
2. **文件白名单**（只允许写这些文件）：
   - `crates/kiana-hooks/src/config.rs`（只允许新增访问器 impl 块）
   - `crates/kiana-hooks/src/if_condition.rs`
   - `crates/kiana-hooks/src/runner.rs`
   - `crates/kiana-hooks/src/audit.rs`
   - `crates/kiana-hooks/tests/hooks_if.rs`（新建）
   - `crates/kiana-hooks/tests/hooks_once.rs`（新建）
   - `docs/plans/slices/WP06-S3_result.md`（新建，报告）
   清单之外的任何文件都不得改动。
3. **依赖零变化**：不得改任何 `Cargo.toml`、不得升级版本、不得新增依赖。
   `kiana-permissions` 已在 `kiana-hooks` 的 `[dependencies]` 里，本切片开始引用它。
   完成后自查 `git diff Cargo.lock`，输出必须为空。
4. **禁止 `cargo fmt` 修改文件**：只允许 `cargo fmt --check`；代码风格靠手写对齐。
   不得重排未改动代码的格式。
5. **不得删除测试、不得加 `#[ignore]`、不得放宽既有断言**。既有 hooks 单测、
   `tests/hooks_integration.rs`、`tests/hooks_event_matrix.rs`、
   `tests/hooks_config_v2.rs` 必须原样通过。
6. **JSON**：本切片不写磁盘 JSON；测试里用 `serde_json::json!` 构造输入即可。
7. **注释与文档文案**：代码注释、doc comment 用简体中文；错误消息、warnings、
   诊断 `code` 用英文。不得出现「参考实现」「TS 源」等历史溯源措辞。
8. **范围纪律**：只做任务书列出的改动。发现的问题写进报告「遗留」一节，不要顺手改。
9. **测试约束**：可以起本地 shell 子进程（hook 执行本身需要，既有集成测试同款）；
   不得建 socket、不得触网（沙箱内 HTTP 用例会失败，见下）。
10. **报告**：完成后写 `docs/plans/slices/WP06-S3_result.md`，六节：
    1) 改动摘要（逐文件）；2) AC19 / AC20 / statusMessage 对照（用例名 → 结论）；
    3) 验证命令与结果（逐条贴关键输出）；4) `git diff Cargo.lock` 实际内容（应为空）；
    5) 遗留与风险；6) 与任务书不一致之处（如有，说明原因）。

## 验证命令（全部执行，结果写进报告）

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 1. 编译
cargo check -p kiana-hooks

# 2. 本切片 AC 用例
cargo nextest run -p kiana-hooks -E 'binary(hooks_if)'
cargo nextest run -p kiana-hooks -E 'binary(hooks_once)'

# 3. hooks 全部测试（含既有单测/集成/快照）
cargo nextest run -p kiana-hooks

# 4. 下游回归
cargo check -p kiana-session -p kiana-interactive -p kiana-coding-agent
cargo nextest run -p kiana-config -p kiana-session

# 5. doctest
cargo test --doc -p kiana-hooks

# 6. 静态检查
cargo clippy -p kiana-hooks --no-deps -- -D warnings
cargo clippy -p kiana-hooks
cargo fmt --check -p kiana-hooks

# 7. 收尾自查
git status --short
git diff --stat
git diff Cargo.lock
```

- `cargo clippy -p kiana-hooks -- -D warnings`（不带 `--no-deps`）会被依赖 crate 的既有
  lint 阻断，这是已知情况；本切片用 `--no-deps -- -D warnings` 加 `cargo clippy -p
  kiana-hooks`（exit 0）双口径验证。
- `cargo nextest run -p kiana-hooks` 在沙箱内可能有 7 个 HTTP 用例因 socket 受限失败
  （`tests/hooks_integration.rs` 中的 http/网络类）。若失败用例**全部**是这类，在报告
  里列出用例名并注明「沙箱 socket 受限，S2 同样情况」；任何其它失败必须修。
- `cargo nextest run -p kiana-config -p kiana-session` 约 2000 个用例，耗时较长；
  若只有与 hooks 无关的既有失败与 daemon 路径问题，列出并注明，不要修。
- 若出现 `.snap.new`，说明快照被意外改变，必须查明原因并恢复快照，不得提交。
- 失败时允许重试一次；仍失败则停止并把失败输出写进报告，不要绕过。

## 完成后回复

用中文简述：改了哪些文件、AC19/AC20 用例是否全过、`Cargo.lock` 是否零变化、
遗留问题。不需要贴完整日志（报告里有）。
