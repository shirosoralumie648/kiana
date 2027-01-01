# 规则表

每条规则写清由什么守住它。写着“靠人看”的，说明现在没有自动检查，评审时要专门看。

`scripts/rules_for.py` 从这里取规则，`scripts/check_dev_rules.py` 核对每个检查真的存在，而且真的会跑。

| 编号 | 规则 | 适用 | 守住它的检查 | 在哪里跑 |
| --- | --- | --- | --- | --- |
| R01 | 存盘、发给模型和走协议的 JSON 只用 `kiana-json`，不直接调 `serde_json` 的写出函数 | `crates/*/src/**/*.rs` | `scripts/check_architecture.py --check-serde` | 推送前、CI |
| R02 | 改存盘格式要有带版本的迁移，旧数据要能读 | `crates/kiana-session/**` `crates/kiana-session-core/**` `crates/kiana-memory/**` `crates/kiana-config/src/settings/**` | 靠人看；迁移测试只覆盖已有格式 | 评审 |
| R03 | 保持 `LocalSet` 和 `!Send` 边界，能取消的调用一路传 `CancellationToken` | `crates/*/src/**/*.rs` | 靠人看 | 评审 |
| R04 | 依赖只能按架构规定的方向走 | `**/Cargo.toml` `crates/*/src/**/*.rs` | `scripts/check_architecture.py --check-dag` | 推送前、CI |
| R05 | 文件和函数不能越长越大，超了先拆；上限不能比实际松 10% 且 100 行，清单里的文件不存在会红，收紧跑 `python3 scripts/check_architecture.py --update-ratchet` 并与代码同一个提交 | `crates/*/src/**/*.rs` | `scripts/check_architecture.py --check-ratchet` | 推送前、CI |
| R06 | 上游版本 `third_party/codex/REVISION` 只在有意升级时改 | `third_party/codex/**` | 靠人看 | 评审 |
| R07 | Agent 和 Work 是两个独立入口，只共用底层 | `crates/kiana-coding-agent/src/agent_tui/**` `crates/kiana-coding-agent/src/app/**` | 靠人看 | 评审 |
| R08 | 改协议时，格式文件、三个 SDK 和说明一起改，旧客户端还要能用 | `protocol/**` `sdks/**` `crates/kiana-protocol/**` | `scripts/check_work_command_map.py` `scripts/check_work_structured_errors.py` | 推送前、CI |
| R09 | 新增 `KIANA_` 变量要登记，公开的还要更新 `kiana doctor --env` 快照 | `crates/*/src/**/*.rs` | `scripts/check_settings_lists.py` `crates/kiana-config/tests/env_registry.rs` `crates/kiana-config/tests/env_registry.rs::every_kiana_env_literal_is_registered` `crates/kiana-coding-agent/tests/config_env_e2e.rs::doctor_env_lists_and_masks` | 推送前、CI |
| R10 | 改设置后，两份配置格式文件一起更新 | `crates/kiana-config/src/settings/**` `crates/kiana-config/tests/**` `crates/kiana-coding-agent/tests/*settings*.rs` `crates/kiana-coding-agent/tests/*config*.rs` `schemas/settings.schema.json` `crates/kiana-coding-agent/tests/golden/config_schema.json` | `scripts/check_settings_lists.py` `crates/kiana-coding-agent/tests/config_settings_cli.rs` `crates/kiana-coding-agent/tests/config_settings_cli.rs::schema_json_is_deterministic_and_complete` | 推送前、CI |
| R11 | 推送前跑快档自查。任务分支不在本机编译，合进 `next` 或 `dev` 前由 PR 的 CI 编（用户 2026-12-26 定的）；直推 `dev`、`release` 要在本机跑完整自查，`master` 只接 `dev` 上全绿的提交，不重跑 | `**` | `scripts/precheck.py` `scripts/test_check_dev_push.py` | 推送前、CI |
| R12 | 共享分支红着时只推修复 | `**` | `scripts/gate_status.py` | 推送前 |
| R13 | 提交说明写跑过什么、没试什么，修问题要有反证 | `**` | `scripts/commit_record.py` | 推送前 |
| R14 | 放宽检查要写原因、谁同意、哪天到期 | `scripts/**` `.github/**` `.config/**` `deny.toml` `crates/**/tests/**` | `scripts/commit_record.py` | 推送前 |
| R15 | 公开函数没人用就删，要留的写明谁在用 | `crates/**/*.rs` | `scripts/report_unused.py --check` | 推送前、CI |
| R16 | 用户能看到的文字，中英文都要有 | `crates/kiana-selectors/assets/locales/**` | `scripts/check_i18n_catalog.py` | 推送前、CI |
| R17 | `master` 只前进到 `dev` 上检查全绿的提交 | `.github/**` | `scripts/gate_status.py` | 推送前 |
| R18 | 版本号只用 `release.py bump` 改，所有包一起动；大版本不自动发 | `Cargo.toml` `CHANGELOG.md` `scripts/*release*.py` `.github/workflows/release*.yml` | `scripts/test_release.py` `scripts/test_release_auto.py` | 推送前、CI |
| R19 | 要改行为的任务先写 Wiki 并标明状态，做完在同一个提交里改成实际行为、去掉标记 | `crates/**` `cloud/**` `ide/**` `docs/wiki/**` | `scripts/check_wiki_status.py` `scripts/commit_record.py`；有没有先写要靠人看 | 推送前、CI |
| R20 | 库错误用 `thiserror` 类型，只在界面层转文字（[细则](rust-style.md)） | `crates/**/*.rs` | 靠人看 | 评审 |
| R21 | 不裸 `let _ =` 吞错，忽略或降级要记日志或进返回值（[细则](rust-style.md)） | `crates/**/*.rs` | 靠人看 | 评审 |
| R22 | 后台任务持句柄退出前取消并等完，`!Send` 用 `spawn_local`（[细则](rust-style.md)） | `crates/**/*.rs` | 靠人看 | 评审 |
| R23 | 存盘新字段给默认值，核对新旧程序双向兼容（[细则](rust-style.md)） | `crates/**/*.rs` | 靠人看 | 评审 |
| R24 | 测试传环境参数，不改全局环境变量和当前目录（[细则](rust-style.md)） | `crates/**/*.rs` | 靠人看 | 评审 |
| R25 | 先看同入口现有测试再补用例，不另起一套（[细则](rust-style.md)） | `crates/**/*.rs` | 靠人看 | 评审 |
| R26 | 纯逻辑写单元测试，跨模块和入口写流程测试（[细则](rust-style.md)） | `crates/**/*.rs` | 靠人看 | 评审 |
| R27 | 界面用组件样式表不拼裸 ANSI，不可信文本先 clean（[细则](rust-style.md)） | `crates/kiana-coding-agent/src/agent_tui/**` `crates/kiana-coding-agent/src/terminal_ui/**` | 靠人看 | 评审 |
| R28 | 依赖版本固定，不随意升级依赖或改动 `Cargo.lock` | `Cargo.lock` `**/Cargo.toml` | 靠人看 | 评审 |
| R29 | 日常改动提 PR 到 `next`，编过就合；攒够一批再进 `dev`，跑全部检查；`master` 只接全绿的 `dev`；`release/v…` 只修问题且先合回 `dev`；任务分支合完删掉 | `.github/**` `scripts/devloop.py` `scripts/release.py` `scripts/land_next.py` | `scripts/test_check_land_next.py`；其余靠人看 | 推送前、CI |
| R30 | 工作流第三方动作固定到提交号，`needs` 指向存在的任务，不新增 `pull_request_target`；`cloud-preview` 只认同仓库 PR 并保留可信基线检查 | `.github/workflows/*` | `scripts/check_workflows.py` `scripts/test_check_workflows.py` | 推送前、CI |
| R31 | 提交标题写用户能看到的变化，纯内部改动写“内部整理，用户看不到变化”；超过 300 行或碰到权限、沙箱、数据格式、计费的提交，由另一个 Agent 按 `.kiana/agents/reviewer.md` 核对，提交说明写 `审过：<提交号>`，改过要重看 | `**` | `scripts/commit_record.py`；标题部分靠人看 | 推送前 |
| R32 | 测试文件不超过 2000 行，已超的旧文件列在 `.config/test-length-ratchet.json` 里只许变短 | `crates/*/tests/**/*.rs` `crates/*/src/**/tests.rs` | `scripts/check_architecture.py --check-test-length` | 推送前、CI |
| R33 | 根工作区、cloud 和 ide/native 的成员必须继承各自的五条 Clippy 禁令 | `**/Cargo.toml` | `scripts/check_workspace_lints.py` `scripts/check_dev_rules.py` `scripts/land_next.py` | 推送前、CI |

## 规则怎么来，怎么走

升级条件写死如下，`scripts/daily_review.py` 在复盘时自动算出到期项放进“要用户决定的”：

| 情况 | 怎么做 |
| --- | --- |
| 第 1、2 天出现 | 留在教训里，补证据和日期 |
| 第 3 天出现 | 复盘自动提出升级（`promote`），用户同意后写进上面的规则表；教训状态改成 `已升级 R编号`，入口不再逐条展开（`rules_for.py` 只列规则表里的正式规则） |
| 成为规则后又犯 | 必须加自动检查，或者写明为什么没法自动查（`relapsed` 会列出） |
| 有检查还是红 | 把检查挪到更早、一定会跑到的地方，比如推送前快档（`precheck.json` 的 `快` 档） |
| 加了检查后 30 天没再犯 | 教训归档，入口不再提，检查保留（`stale` 会列出） |

- **来**：见上面五行表。升级为规则要写用户同意，见[复盘步骤](daily-review.md#什么可以自己改什么要问)。
- **配检查**：有了规则还再犯，说明写在纸上不够，必须加自动检查。已经有检查还是红，就把检查挪到更早的地方。
- **走**：没有对应代码了，或者检查已经让它不可能再发生，就从 `AGENTS.md` 里拿掉，检查留着。写代码的模型换了以后，靠人看的规则要[重新检验](daily-review.md#换了写代码的模型)，不再犯的就降级。

规则之间冲突时，先看[长期决定](../decisions/standing.md)，再问用户。

## 有脚本，但不在 CI 里直接跑

| 脚本 | 什么时候用 |
| --- | --- |
| `scripts/capability_ledger.py` | 手动工具：发布前手动生成和核对能力清单，不直接接进 CI；`test_wave_d1_scripts.py` 在 CI 里跑它的测试 |
| `scripts/check_work_audit.py` | 手动工具：核对一份导出的 Work 审计文件，由 `work_product_cli` 测试和 `test_wave_d1_scripts.py` 在 CI 里间接跑到 |
| `scripts/check_comment_only_diff.py` | 手动工具：批量清理注释时手动用，确认没有动到代码，见[验证说明](../12-validation.md) |
