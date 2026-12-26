# 规则表

每条规则写清由什么守住它。写着“靠人看”的，说明现在没有自动检查，评审时要专门看。

`scripts/rules_for.py` 从这里取规则，`scripts/check_dev_rules.py` 核对每个检查真的存在，而且真的会跑。

| 编号 | 规则 | 适用 | 守住它的检查 | 在哪里跑 |
| --- | --- | --- | --- | --- |
| R01 | 存盘、发给模型和走协议的 JSON 只用 `kiana-json`，不直接调 `serde_json` 的写出函数 | `crates/*/src/**/*.rs` | `scripts/check_architecture.py --check-serde` | 推送前、CI |
| R02 | 改存盘格式要有带版本的迁移，旧数据要能读 | `crates/kiana-session/**` `crates/kiana-session-core/**` `crates/kiana-memory/**` `crates/kiana-config/src/settings/**` | 靠人看；迁移测试只覆盖已有格式 | 评审 |
| R03 | 保持 `LocalSet` 和 `!Send` 边界，能取消的调用一路传 `CancellationToken` | `crates/*/src/**/*.rs` | 靠人看 | 评审 |
| R04 | 依赖只能按架构规定的方向走 | `**/Cargo.toml` `crates/*/src/**/*.rs` | `scripts/check_architecture.py --check-dag` | 推送前、CI |
| R05 | 文件和函数不能越长越大，超了先拆 | `crates/*/src/**/*.rs` | `scripts/check_architecture.py --check-ratchet` | 推送前、CI |
| R06 | 上游版本 `third_party/codex/REVISION` 只在有意升级时改 | `third_party/codex/**` | 靠人看 | 评审 |
| R07 | Agent 和 Work 是两个独立入口，只共用底层 | `crates/kiana-coding-agent/src/agent_tui/**` `crates/kiana-coding-agent/src/app/**` | 靠人看 | 评审 |
| R08 | 改协议时，格式文件、三个 SDK 和说明一起改，旧客户端还要能用 | `protocol/**` `sdks/**` `crates/kiana-protocol/**` | `scripts/check_work_command_map.py` `scripts/check_work_structured_errors.py` | 推送前、CI |
| R09 | 新增 `KIANA_` 变量要登记，公开的还要更新 `kiana doctor --env` 快照 | `crates/*/src/**/*.rs` | `scripts/check_settings_lists.py` `crates/kiana-config/tests/env_registry.rs` | 推送前、CI |
| R10 | 改设置后，两份配置格式文件一起更新 | `crates/kiana-config/src/settings/**` `crates/kiana-config/tests/**` `crates/kiana-coding-agent/tests/*settings*.rs` `crates/kiana-coding-agent/tests/*config*.rs` `schemas/settings.schema.json` `crates/kiana-coding-agent/tests/golden/config_schema.json` | `scripts/check_settings_lists.py` `crates/kiana-coding-agent/tests/config_settings_cli.rs` | 推送前、CI |
| R11 | 推送前跑快档自查；任务分支的编译档和全量测试在 PR 的 CI 跑，直推 dev、release、master 仍需本地跑完 | `**` | `scripts/precheck.py` `scripts/check_dev_rules.py` | 推送前、CI |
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

## 规则怎么来，怎么走

- **来**：同一条[教训](lessons/README.md)在三个不同日子出现，就在复盘时提出来，用户同意后写进这张表。
- **配检查**：有了规则还再犯，说明写在纸上不够，必须加自动检查。已经有检查还是红，就把检查挪到更早的地方。
- **走**：没有对应代码了，或者检查已经让它不可能再发生，就从 `AGENTS.md` 里拿掉，检查留着。写代码的模型换了以后，靠人看的规则要[重新检验](daily-review.md#换了写代码的模型)，不再犯的就降级。

规则之间冲突时，先看[长期决定](../decisions/standing.md)，再问用户。

## 有脚本，但不在 CI 里直接跑

| 脚本 | 什么时候用 |
| --- | --- |
| `scripts/capability_ledger.py` | 发布前手动生成和核对能力清单，它自己的测试在 CI 里跑 |
| `scripts/check_work_audit.py` | 核对一份导出的 Work 审计文件，由 `work_product_cli` 测试调用 |
| `scripts/check_comment_only_diff.py` | 批量清理注释时手动用，确认没有动到代码 |
