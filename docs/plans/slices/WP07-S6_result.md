# WP07-S6 结果报告

## 1. 目标达成

本切片基于 WP07-S5 `e5ac27b167ce1732b263bcfb139ed0ebcb85b014`，在 `crates/kiana-config/tests/project_trust.rs` 追加 6 个测试。AC23 复跑 4 个既有用例。

| AC | 测试 | 夹具与断言 |
| --- | --- | --- |
| AC10 | `agents_only_project_follows_the_seven_step_order` | agents-only 项目和空白存储。`true` override 压过 `Never`，`false` override 压过 `Always`。去掉 override 后，`Never` 返回 `false`，`Ask` 加默认无 UI 上下文也返回 `false`。最后用 `StaticEmitter` 返回 `yes` 且 `remember=true`，断言结果为 `true`、读回 `Some(true)`。 |
| AC11 | `stored_decision_wins_over_defaults_for_agents_only_projects` | agents-only 项目，无 UI。先保存 `Some(true)` 配 `Never`，再保存 `Some(false)` 配 `Always`。两次分别断言 `true` 和 `false`，并读回对应的原存储决定。 |
| AC12 | `inherits_parent_decision_and_trust_parent_writes_parent_removing_child` | 两个独立的临时项目，均为父目录有 `AGENTS.md`、子目录为空。依次断言继承父目录拒绝、选择信任父目录后写父键且子键缺席、子目录显式拒绝覆盖父目录信任。每次继承均检查来源路径和 `bool` 决定。 |
| AC13 | `session_only_selection_leaves_no_trust_file`、`trust_file_bytes_stay_stable_after_persisted_trust` | 三个独立的 agents-only 项目。两个会话选项分别返回 `true`、`false`，均实际进入选择器、无 `trust.json`、读回 `None`。第三个项目经 UI 选择 `Trust` 返回 `true`，读取实际文件，逐字节核对规范化路径键、两空格缩进及末尾换行，并读回 `Some(true)`。 |
| AC14 | `extension_event_applies_and_remembers_for_agents_only_projects` | 同一个 agents-only 项目先接收 `yes` 且 `remember=true`，返回并保存信任。随后 `no` 且 `remember=false` 返回不受信，读回仍为 `Some(true)`。最后扩展报错且无结果，`Ask`、无 UI 时读回该项目已保存的信任，逐字核对错误回调。 |

AC12 第 1 段在新存储中只保存父目录 `false`。父目录指令触发判定，`Always` 加无 UI 确保返回 `false` 能定位到继承的存储决定。第 2 段创建独立的空白存储，避免第 4 步遇到父目录拒绝后提前返回。默认 `None` 对应 `Ask`，并开启 UI 才能到达第 7 步。标签使用 `get_project_trust_parent_path` 构造，断言 UI 提供了该选项。JSON 对象和原文均核对子键缺席，`get_entry` 与 `get` 均核对父目录的 `true`。第 3 段复用第 2 段的存储，追加子目录 `false`，再以 `Always`、无 UI 判定最近的子目录决定。

AC13 的两个会话选项各用一个新 `TempDir` 和存储实例，以各自独立的文件初始状态验证选择没有创建 `trust.json`。持久化选项另用第三个目录。既有测试先保存过 `Trust`，清空键后文件仍会存在，因此保留该测试原样。

AC23 的 4 个既有测试覆盖选择器标签及顺序、提示逐字文案，以及 `trust.json` 的排序和格式黄金样例。`trust_manager.rs`、`prompt.json` 和 `trust-json-cases.json` 均无差异。

## 2. 改动清单

| 文件 | 行号 | 新增 / 删除 | 内容 |
| --- | --- | ---: | --- |
| `crates/kiana-config/tests/project_trust.rs` | 419–786 | 368 / 0 | 在 S5 测试之后追加一个 helper 和六个测试。 |
| `docs/plans/slices/WP07-S6_result.md` | 1–133 | 133 / 0 | 记录验收、逐项验证、偏差和风险。 |

| 新增项 | `project_trust.rs` 行号 | 断言要点 |
| --- | --- | --- |
| `project_agents_only` | 420–427 | 仅创建 `.kiana/agents/x.md`，返回项目路径。 |
| `agents_only_project_follows_the_seven_step_order` | 429–485 | 两个 override、`Never`、无 UI 的 `Ask`、扩展信任写回。 |
| `stored_decision_wins_over_defaults_for_agents_only_projects` | 487–511 | 两种相反默认值下的返回值和存储读回值。 |
| `inherits_parent_decision_and_trust_parent_writes_parent_removing_child` | 513–643 | 父路径及 `bool` 决定、父选项 UI、落盘父键和子键缺席、最近决定优先。 |
| `session_only_selection_leaves_no_trust_file` | 645–690 | 两个标签各进入一次选择器，结果分别为 `true` 和 `false`，文件不存在且无持久化决定。 |
| `trust_file_bytes_stay_stable_after_persisted_trust` | 692–725 | 经 UI 选择后判定返回 `true`、实际文件字节匹配、存储读回 `Some(true)`。 |
| `extension_event_applies_and_remembers_for_agents_only_projects` | 727–786 | 扩展返回值优先、仅 `remember=true` 写回、报错时读存储并逐字回调。 |

```rust
/// agents-only 项目：只有 `.kiana/agents/x.md`，没有 settings.json。
fn project_agents_only(temp_dir: &TempDir) -> String {
    let cwd = temp_dir.path().join("project");
    let agents = cwd.join(".kiana").join("agents");
    fs::create_dir_all(&agents).unwrap();
    fs::write(agents.join("x.md"), "# 模拟项目代理").unwrap();
    path_string(&cwd)
}
```

## 3. 验证输出

所有 Cargo 命令使用 `RUSTC_WRAPPER=` 和 `CARGO_TARGET_DIR=/data/cargo-target`。六个新增用例在定向组和全量中均通过。两处断言手动折行后再次运行两个定向组，表中记录复跑结果。全量运行使用折行前构建的测试二进制，两处调整只涉及空白。

| 命令 | 退出码 | 关键输出 |
| --- | ---: | --- |
| `cargo check -p kiana-config` | 0 | `Finished dev profile`，0.46 秒。 |
| 新增 6 例定向 Nextest，完整命令见下方 | 0 | `Summary [   0.019s] 6 tests run: 6 passed, 908 skipped`。 |
| AC23 既有 4 例定向 Nextest，完整命令见下方 | 0 | `Summary [   0.015s] 4 tests run: 4 passed, 910 skipped`。 |
| `cargo nextest run -p kiana-config` | 100 | `Summary [ 165.088s] 913 tests run: 892 passed (1 slow), 21 failed, 1 skipped`。 |
| `cargo clippy -p kiana-config` | 开工 0，改后 0 | 本 crate 均为 4 条既有告警，含依赖均为 33 条，诊断内容一致。 |
| `cargo clippy -p kiana-config --test project_trust` | 0 | 新增测试所在目标无 Clippy 告警。 |
| `cargo fmt --check -p kiana-config` | 开工 0，首次改后 1，复查 0 | 开工无输出。首次改后报告两处新增 `assert_eq!` 折行差异。手动折行后复查无输出，与开工一致。 |
| `git diff --stat -- Cargo.toml Cargo.lock schemas` | 0 | 无输出。补查根及子 crate manifest、lockfile、生产源码和冻结测试及夹具的 `git diff --exit-code` 同样退出 0，无输出。 |
| `git status --porcelain crates/kiana-config/tests/fixtures/trust` | 0 | 无输出。 |
| `git diff --name-only` | 0 | 开工 10 个受跟踪计划文档，收尾 11 个受跟踪文件。相对开工仅新增 `crates/kiana-config/tests/project_trust.rs`，报告为未跟踪文件。 |
| `git diff --check` | 0 | 无输出。 |
| `git status --porcelain` | 0 | 开工 52 条，收尾 54 条。新增条目见下方，无移除条目及 `*.snap.new`。 |

```bash
cargo nextest run -p kiana-config -E 'test(/agents_only_project_follows_the_seven_step_order|stored_decision_wins_over_defaults_for_agents_only_projects|inherits_parent_decision_and_trust_parent_writes_parent_removing_child|session_only_selection_leaves_no_trust_file|trust_file_bytes_stay_stable_after_persisted_trust|extension_event_applies_and_remembers_for_agents_only_projects/)'
cargo nextest run -p kiana-config -E 'test(/ui_selection_saves_updates|formats_the_project_trust_prompt_verbatim|builds_project_trust_options_in_order|renders_trust_json_matching_ts_golden_fixtures/)'
```

相对开工状态新增的 `git status --porcelain` 条目如下。排除测试文件后的 `git diff --binary` 与开工快照逐字一致。

```text
 M crates/kiana-config/tests/project_trust.rs
?? docs/plans/slices/WP07-S6_result.md
```

### 全量失败明细

逐条核对了 21 项 wiremock 失败的日志。三组都属于已知环境限制，绑定本地端口时报告相同错误。

```text
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
```

```text
model_catalog_protocol::negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api
radius::does_not_fetch_or_make_radius_models_available_without_configured_auth
radius::does_not_refresh_catalogs_over_the_network_by_default
radius::fetches_and_stores_the_catalog_for_configured_radius_auth
radius::supports_custom_radius_gateways_from_models_json
remote_catalog_provider::applies_catalog_with_us_slash_date_last_modified
remote_catalog_provider::applies_catalog_with_utc_and_colon_offset_last_modified
remote_catalog_provider::applies_catalog_with_zoneless_last_modified_as_local_time
remote_catalog_provider::drops_a_stale_etag_when_the_overlay_becomes_unavailable
remote_catalog_provider::empty_etag_is_not_forwarded
remote_catalog_provider::keeps_partial_catalog_entries_in_the_overlay_and_store
remote_catalog_provider::keeps_the_etag_and_overlay_after_a_transient_failure
remote_catalog_provider::keeps_the_saved_list_and_saves_nothing_when_personalization_fails
remote_catalog_provider::newer_request_bypasses_a_stalled_older_request_without_stale_publication
remote_catalog_provider::overlays_image_and_classifier_models_and_drops_unknown_types
remote_catalog_provider::parses_date_only_and_zoneless_last_modified
remote_catalog_provider::parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl
remote_catalog_provider::prefers_the_newer_of_generated_and_remote_catalogs
remote_catalog_provider::restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty
remote_catalog_provider::revalidates_with_etag_and_keeps_the_overlay_on_304
remote_catalog_provider::treats_unimplemented_routes_as_an_unavailable_overlay
```

`model_catalog_protocol` 1 项、`radius` 4 项、`remote_catalog_provider` 16 项。`config_audit::audit_failure_does_not_fail_the_write` 本轮通过（0.331 秒）。

既有慢用例 `concurrent_setters_are_never_dropped_from_the_write_queue` 在 156.705 秒后通过。

## 4. 与任务书的偏差

- AC12 计划文案使用 `entry.decision == Some(false)` 和 `Some(true)`。`ProjectTrustStoreEntry.decision` 的实际类型为 `bool`，按任务书分别断言 `!entry.decision` 和 `entry.decision`。`store.get()` 仍按 `Option<bool>` 断言。
- AC12 计划中「子目录自身必须带触发项」与其空子目录夹具描述冲突。本切片按任务书使用空子目录和父目录 `AGENTS.md`，由祖先指令触发判定。第 2 段的空白存储可验证写入后的父键和子键缺席，已有 `builds_project_trust_options_in_order` 验证父选项的第二条更新为删除决定。存在预写子键的端到端删除场景未单独覆盖。
- AC13 计划验证栏写的是直接调用 `store.set`。本切片按任务书走 UI `Trust` 的生产保存链路，读取经 `set_many` 写入的文件。
- 全局 `git diff --name-only` 同时列出开工已有的 10 个计划文档。以开工快照核验，本切片仅新增授权的测试文件改动和未跟踪报告。

## 5. 未做/偏离

- S7 待处理 app 死分支、提取并测试 `auto_trust_candidate`、补交互未受信 banner 去重及格式回归（AC24、AC25）。
- S8 待更新 settings、subagents、headless、CLI 与 troubleshooting 指南并复核 memory 指南，验证 AC09，执行包含 7 个 crate 的 WP07 全量门禁。
- 建议在允许绑定本地 TCP 端口的环境复跑 `kiana-config` 全量，并继续关注既有审计测试的锁释放时序。

## 6. 风险

- `normalize_cwd` 依赖对临时目录执行 canonicalize。符号链接环境可能产生不同的路径前缀，父键、子键和字节期望均以规范化结果计算。涉及链接解析行为的变化时，需复核目录关系与键值。
- AC13 的字节断言依赖 `kiana_json` 写出的转义、缩进和尾部换行约定。测试使用单键验证 UI 保存，排序继续由既有多键黄金样例验证。
- AC12 第 2 段依赖七步顺序。空白存储经过第 4 步，再以默认 `Ask` 和可用 UI 到达第 7 步。若生产实现调整顺序，进入 UI 的条件及测试失败位置可能变化。
