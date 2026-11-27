## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化；`--out` 的原子写用 std 实现。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p kiana-coding-agent`；不要为了通过检查而重排无关代码。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、`docs/plans/`、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言；golden 只允许按本任务要求修改/新增。
- 写入磁盘、输出给模型或进入协议流的 JSON 必须走 `kiana-json`（`stringify`、`stringify_pretty`、`sort_js_keys`）。
- 单线程事件循环：保持 `spawn_local`/`Rc`/`RefCell` 现状，本切片不引入线程。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：`crates/kiana-coding-agent/src/cli/settings_command.rs`、`src/package_manager_cli.rs`、`src/app.rs`、`src/cli/args.rs`、`tests/config_settings_cli.rs`、`tests/package_command_paths.rs`、`tests/golden/package_help/packages.txt`（新增）、`tests/golden/config_schema.json`（新增）、`tests/golden/help.txt`、`tests/golden/help_with_extensions.txt`。需要改其它文件时先在报告里说明理由。

## 构建环境

- 所有 cargo 命令前加 `RUSTC_WRAPPER=`（例如 `RUSTC_WRAPPER= cargo check -p kiana-coding-agent --all-targets`）。
- 构建产物目录与 `TMPDIR` 已由环境配置，不要改 `.cargo/config.toml`。
- 沙箱内本地 TCP/网络相关用例会失败，属预期；报告里列出失败用例名并注明“沙箱拒绝本地监听”。不要为绕过沙箱改代码或用 `#[ignore]`。

## 自检（必须实际运行，报告附退出码与关键输出）

| 命令 | 期望 |
|---|---|
| `RUSTC_WRAPPER= cargo check -p kiana-coding-agent --all-targets` | 0 |
| `RUSTC_WRAPPER= cargo nextest run -p kiana-coding-agent --test config_settings_cli` | 0（新用例全过） |
| `RUSTC_WRAPPER= cargo nextest run -p kiana-coding-agent --test package_command_paths` | 0（沙箱 TCP 用例除外，逐条列出） |
| `RUSTC_WRAPPER= cargo nextest run -p kiana-coding-agent --test args --test cli_smoke --test config_cli` | 0（顶层帮助 golden 断言） |
| `RUSTC_WRAPPER= cargo clippy -p kiana-coding-agent --all-targets` | 0，新代码无告警 |
| `RUSTC_WRAPPER= cargo fmt --check -p kiana-coding-agent` | 0 |
| `git diff --stat -- Cargo.lock` | 空 |
| `find crates -name '*.snap.new'` | 空 |
| `git status --porcelain`（自查：只出现允许的文件） | 见上 |

## 报告格式

把最终报告写进 `-o` 指定的路径（中文），按以下六节：

1. **变更文件**：逐个文件一句话，附可点击路径。
2. **实现要点**：schema 输出字节规则、`--out` 原子写失败清理、`classify_config_invocation` 分类表、弃用行打印时机、帮助文本参数化方式。
3. **测试与 golden**：新增/修改的用例名与断言；两份 help golden 与 `config_schema.json` 的来源与逐字节关系。
4. **自检结果**：上表逐行退出码 + 关键输出；沙箱预期失败清单。
5. **Cargo.lock**：`git diff --stat -- Cargo.lock` 为空。
6. **偏离与风险**：与计划/AC 的偏离（至少写 AC27 的 additionalProperties/enum/draft/键数四项）、未覆盖项、遗留风险。

完成后不要提交；在报告末尾用一行列出工作区 `git status --porcelain` 的实际输出。
