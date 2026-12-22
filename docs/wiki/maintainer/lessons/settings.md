# 教训：设置和变量

## cfg-01 新增 KIANA_ 变量要登记，公开的还要更新 doctor 快照
- 适用：`crates/*/src/**/*.rs`、`crates/kiana-config/src/settings/env_registry.rs`
- 原因：登记表是用户查变量的唯一入口。漏了一个，三个测试一起红，要等半小时才知道
- 证据：`5d33eb9a`、`0c1eb522`、`90f53718`、`07b0376e`、`9447cec2`、`2d3f5ba5`、`e38b17ca`、`43d53f61`
- 例子：`0c1eb522` 上跑 `python3 scripts/check_settings_lists.py --root .`，报 `KIANA_UI_TOKEN 没有登记`
- 见过：2026-12-09、2026-12-18、2026-12-19、2026-12-20、2026-12-21、2026-12-22
- 检查：`scripts/check_settings_lists.py`，一秒内跑完，不用编译
- 识别：`every_kiana_env_literal_is_registered`、`doctor_env_lists_and_masks`
- 状态：已升级 R09

## cfg-02 改设置后，两份配置格式文件一起更新
- 适用：`crates/kiana-config/src/settings/**`、`schemas/settings.schema.json`、`crates/kiana-coding-agent/tests/golden/config_schema.json`
- 原因：格式文件有两份，只更新一份，命令行测试就红。之前红过 10 次
- 证据：`4306cac1`、`7a870b6a`、`09b79eaf`、`165ef62d`、`b2fe8731`
- 例子：`7a870b6a` 上跑 `python3 scripts/check_settings_lists.py --root .`，报 `config_schema.json 不一致`
- 见过：2026-12-18、2026-12-19、2026-12-20、2026-12-21、2026-12-22
- 检查：`scripts/check_settings_lists.py` 只能发现两份文件不一样。两份都忘了更新，要靠 precheck 编译档里的 `settings_schema_publish`
- 识别：`schema_json_is_deterministic_and_complete`、`committed_schema_equals_generated`
- 状态：已升级 R10
