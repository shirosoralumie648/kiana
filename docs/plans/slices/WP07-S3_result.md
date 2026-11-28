# WP07-S3 结果报告

## 1. 目标达成

- **WP07-AC07**。第 24 步将 `self.settings_manager.is_project_trusted()` 作为第三参传入 `load_project_context_files_with_trust`。入口先解析 `cwd` 和 `agent_dir`，并读取全局目录中第一个可读的候选文件。项目未受信时，在这一步后立即返回，跳过 worktree 遮蔽判断和 `cwd` 祖先链。全局候选均不可读时返回空列表。`no_context_files` 继续短路发现，`agents_files_override` 继续在发现结果生成后执行。
- **WP07-AC07 测试**。`should_skip_project_resources_that_require_trust_when_project_is_not_trusted` 仍断言全局 `AGENTS.md` 存在、现有全局系统提示生效，以及项目扩展、技能、提示词、主题缺席。项目 `AGENTS.md` 的断言翻转为 `!any`。
- **WP07-AC08**。新入口签名为 `pub fn load_project_context_files_with_trust(cwd: &str, agent_dir: &str, project_trusted: bool) -> Vec<ContextFile>`。受信分支沿用原路径解析、去重与 worktree 遮蔽逻辑。同步测试 `trusted_context_file_loading_matches_the_legacy_two_arg_entry` 逐项比较两个入口的返回值，用 `position` 验证全局、临时父目录、项目 override 的相对顺序。未受信时断言长度为 1、路径为全局 `AGENTS.md`、内容为 `global instructions`。
- **D8**。`pub fn load_project_context_files(cwd: &str, agent_dir: &str) -> Vec<ContextFile>` 的函数体只有 `load_project_context_files_with_trust(cwd, agent_dir, true)`，既有 SDK 调用维持受信加载行为。
- **WP07-AC03**。resources 侧的共享候选常量及断言已由 S1 完成，本切片沿用。

## 2. 改动清单

| 文件 | 位置 | 新增 / 删除 | 内容 |
| --- | --- | ---: | --- |
| `crates/kiana-resources/src/loader/context_files.rs` | 模块流程说明、两个加载入口 | 22 / 5 | 旧入口委托，新入口在全局候选处理后按信任值早返回。 |
| `crates/kiana-resources/src/loader/mod.rs` | `DefaultResourceLoader::reload` 第 24 步 | 7 / 3 | 调用信任感知入口并传入当前项目信任值。 |
| `crates/kiana-resources/tests/resource_loader.rs` | 导入区、AC07、AC08 | 38 / 2 | 导入三参入口，增强 AC07 项目断言，新增 AC08 同步测试。 |
| `docs/plans/slices/WP07-S3_result.md` | 本报告 | 77 / 0 | 记录验收结果和工作区基线。 |

注释原文与改后内容如下，行号以改后文件为准。

| 文件与行 | 原文 | 改后 |
| --- | --- | --- |
| `crates/kiana-resources/src/loader/context_files.rs:19–20` | 1. 先读 `agent_dir` 下的全局上下文文件，命中则放进结果最前面； | 1. 先读 `agent_dir` 下的全局上下文文件，命中则放进结果最前面。<br>项目未受信时在此返回，只保留全局候选文件，跳过 worktree 遮蔽判断和祖先链。 |
| `crates/kiana-resources/src/loader/context_files.rs:134` | 加载全局（agentDir）与 cwd 祖先链上的上下文文件，并按 worktree 规则去重。 | 兼容入口，等价于传入 `project_trusted = true`。 |
| `crates/kiana-resources/src/loader/context_files.rs:139` | 原两参入口的首句为「加载全局（agentDir）与 cwd 祖先链上的上下文文件，并按 worktree 规则去重。」 | 按项目信任状态加载上下文文件。 |
| `crates/kiana-resources/src/loader/context_files.rs:142–146` | 顺序：全局 → 根祖先 → … → cwd 自身（最近的最后）。`seenPaths` 用原始路径<br>（未 canonicalize），因此同一文件经不同路径（符号链接）可能重复加载。 | 项目未受信时，只读取 `agent_dir` 中第一个可读的候选文件，跳过 worktree 遮蔽判断<br>和 `cwd` 祖先链。全局目录无可读候选时返回空列表。<br><br>项目受信时，结果顺序为全局 → 根祖先 → … → cwd 自身（最近的最后）。<br>`seen_paths` 用原始路径（未 canonicalize），因此同一文件经不同路径（符号链接）可能重复加载。 |
| `crates/kiana-resources/src/loader/mod.rs:1275–1276` | 24. 上下文文件。顺序由 load_project_context_files 固定：全局 → 根祖先 → cwd<br>（最近的最后）；`no_context_files` 时跳过发现，但 override 仍会被调用。 | 24. 上下文文件。受信时按全局 → 根祖先 → cwd 的顺序加载，未受信时只加载全局文件。<br>`no_context_files` 时跳过发现，override 仍会被调用。 |
| `crates/kiana-resources/tests/resource_loader.rs:863` | 无。 | 项目未受信时跳过项目 AGENTS.md。 |

## 3. 验证输出

构建环境使用空的 `RUSTC_WRAPPER`，`CARGO_TARGET_DIR=/data/cargo-target`。

| 命令 | 退出码 | 关键输出 |
| --- | ---: | --- |
| `cargo check -p kiana-resources` | 0 | `Finished dev profile`，耗时 41.32s。 |
| `cargo check -p kiana-coding-agent -p kiana-interactive` | 0 | `kiana-coding-agent` 和 `kiana-interactive` 均通过，耗时 12.25s。 |
| `cargo nextest run -p kiana-resources -E 'test(/should_skip_project_resources_that_require_trust_when_project_is_not_trusted\|trusted_context_file_loading_matches_the_legacy_two_arg_entry/)'` | 0 | 命中 2 个。 `Summary [   0.030s] 2 tests run: 2 passed, 569 skipped`。 |
| `cargo nextest run -p kiana-resources -E 'test(/should_skip_project_resources_that_require_trust\|should_discover_system_md_from_cwd_kiana\|should_discover_append_system_md\|should_load_user_extensions_before_trust_and_reuse_them_after_trust_resolves\|should_apply_project_built_in_extension_overrides_after_trust_resolves/)'` | 0 | 命中 5 个。 `Summary [   0.620s] 5 tests run: 5 passed, 566 skipped`。 |
| `cargo nextest run -p kiana-resources` | 首轮 100，复跑 100 | 首轮 `Summary [   2.686s] 571 tests run: 569 passed, 2 failed, 0 skipped`。复跑 `Summary [   1.725s] 571 tests run: 569 passed, 2 failed, 0 skipped`。 |
| `cargo clippy -p kiana-resources` | 开工 0，改后 0 | 两轮本 crate 均为 11 条警告，含依赖共 53 条。按 crate 计数及警告标题与文件对照均一致。 |
| `cargo fmt --check -p kiana-resources` | 开工 0，最终 0 | 两轮输出均为空，差异文件清单为空，各为 0 个文件、0 处差异。首次改后检查退出 1，仅报告 `resource_loader.rs` 新增测试的一处折行差异，已手动修正并复查。 |
| `git diff --stat -- Cargo.toml Cargo.lock schemas` | 0 | 无输出。补查 `git diff --stat -- ':(glob)**/Cargo.toml'` 退出 0，无输出。 |
| `git diff --stat` | 0 | 13 个受跟踪文件。扣除与开工快照一致的 10 个计划文档，本切片只新增三个 Rust 文件的差异，合计新增 67 行、删除 10 行。报告为未跟踪文件。 |
| `git diff --check` | 0 | 无输出。 |
| `git status --porcelain` | 0 | 开工 46 条，收尾 50 条。增加三个 Rust 修改项及本报告，移除项为零，未出现 `*.snap.new`。 |

两轮全量运行均通过 AC07、AC08、S1 的常量断言、既有 worktree 符号链接去重和 `no_context_files` 用例。两轮失败的测试及结果如下。

| 测试 | 首轮 | 复跑 |
| --- | --- | --- |
| `bug_report::upload_failure_detail_uses_js_truthiness_and_string_conversion` | 失败，`EPERM` | 失败，`EPERM` |
| `bug_report::upload_success_requires_ok_true_and_a_string_id` | 失败，`EPERM` | 失败，`EPERM` |

两个用例均在 `crates/kiana-resources/tests/bug_report.rs:1023–1025` 调用 `TcpListener::bind(("127.0.0.1", 0))` 时报告 `PermissionDenied: Operation not permitted`。独立 Python 探针在创建 IPv4 TCP socket 时同样得到 `EPERM`，退出码为 1。

## 4. 与任务书的偏差

- 实现无偏差。
- 开工时 HEAD 为 `66716e5d40b58a8c36c62d4c28a8712f7a5dc017`，全局 `git diff --stat` 已有 10 个计划文档条目。保留开工已有的工作区改动，以开工与收尾快照的增量核对本切片文件范围。
- 全量测试两轮均有两个既有上传用例因沙箱 socket 权限失败，全量全绿的验收条件尚未达到。

## 5. 未做/偏离

- S4 处理 headless warning。S8 更新 `docs/guide/subagents.md` 等既有文档。
- WP12 处理指令缓存。当前每次执行 reload 第 24 步均重新发现候选文件。
- AC03 的 resources 侧候选常量绑定及 `context_file_candidates_are_shared_with_trust_trigger` 由 S1 覆盖。
- `crates/kiana-resources/src/index.rs` 和 `crates/kiana-coding-agent/src/sdk_exports.rs` 继续引用兼容入口，签名与语义相同，因此无需调整导出。
- 后续可在 S8 的 SDK 文档中说明两参入口默认受信，供自行管理信任状态的调用方选择入口。信任状态变更时，可另行核对显式资源来源及 reload 快照的可见性。
- 全量验收需在允许创建本地 TCP socket 的环境复核两个上传用例。

## 6. 风险

- 直接调用旧 SDK 两参入口会按受信规则读取项目及祖先指令。由调用方单独管理的信任结果只会传入接受它的入口。
- 未受信时，第 24 步的自动发现保留全局候选。若配置的 `agent_dir` 位于项目内、其候选文件通过符号链接指向项目，或显式 override 加入项目内容，项目来源内容仍可能与全局指令混用。信任状态变化后，上一轮的结果可见至第 24 步发布新结果，较早步骤失败也可能留下旧结果。
- 标准项目技能发现和 Project/Local hooks 已有各自门禁。若显式技能来源或 hooks 的其他调用入口传入不同的信任状态，或者各资源结果在同一次状态转换中分阶段更新，项目资源仍可能出现一段可见性不一致的窗口。
