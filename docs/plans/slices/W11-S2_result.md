# W11-S2 验收报告

四条 Cargo 验收命令均退出 `0`。严格 Clippy 零警告，三组集成测试共 32 项全部通过。全仓架构命令两次退出 `1`，均只有 `kiana-env-client` 的两处行数超限。补充执行同一检查器，`kiana-session` 的行数棘轮和 serde 两项均通过。

## 实现范围

本切片按《Always-On PM CLM Architecture》第 3.4、3.5 节在 `kiana-session` 中实现 M2c 与 M3。`PmV2FeatureGate` 增加 `M2cSubPm` 和 `M3AlwaysOnSkillCard`，按里程碑累积启用能力，默认档位仍为 `M0Only`。Sub-PM 角色在 M2c 起可用，其工具集限定为局部协调、派工和受限只读检查。

| 模块 | 实际行数 | 任务上限 |
| --- | ---: | ---: |
| `work_pm_v2/sub_pm.rs` | 417 | 420 |
| `work_pm_v2/always_on.rs` | 162 | 350 |
| `work_pm_v2/skill_card.rs` | 448 | 450 |

三个新模块均使用调用方提供的输入与证据。源码检查确认其中没有 `std::fs`、`libc`、裸 `SystemTime::now()` 或任务禁止的 `serde_json` 编码接口。现有依赖即可构建。任务开始时工作区已有其他改动。本任务写入范围为 `crates/kiana-session` 和本报告，清单与锁文件的核对结果见文末。

## M2c · Sub-PM 与并行契约

- Sub-PM 的合法深度为 1 和 2。二级派工绑定父切片，并验证写根位于父切片授权范围内。任意两个切片的写根相等、构成祖先关系或存在保守检测出的路径别名时，派工结果要求单 Builder 串行。
- 工作台将静态签名清单或动态冒烟测试命令写入 Zone A，并纳入冻结哈希。静态候选删除、改名或改写任一冻结签名时拒绝合入。动态并行必须预登记至少一个合法的程序及参数向量，空清单退回单 Builder 串行。
- 组合验收绑定精确的合并树、请求、环境与测试套件，并经 D3 验证宿主签发记录。`Pending` 和 `Failed` 均禁止宣告完成，只有精确组合的 `Passed { receipt_id }` 放行。测试覆盖不同分支、不同套件、伪造回执、组合失败、组合通过以及基线漂移后重新待验收。

## M3 · Always-On 与 SkillCard

- `BackgroundEventFilter` 按事件种类和稳定键归并同一批次，保留计数和最终安静级别。子代理进度和可恢复错误为 L0，里程碑和 Jev 自动切项目为 L1。四类高影响事件只有在收益严格大于打扰成本时才可进入 L2。同一阻塞键跨类别和批次共享冷却，时钟回退期间不会放出新的 L2。
- 自动经验输入只含闭合枚举、整数、枚举序列和固定长度 SHA-256 字节。复用 D4 来源标签拒绝外部污点与无确定性测试信号的输入。自由文本策略由可信宿主核对用户确认后构造 `OwnerSanitizedApproval`，修改会清除既有转正证据。
- 新卡先进入 `Candidate`。保留任务在提取前登记，不能用来提炼该库的经验。配对验收要求同一冻结任务上的两份独立 D3 回执。至少两个不同保留任务取得改进，且改进数须严格超过退步数，才能转为 `Active`。启用后连续两次失败会转为 `Retired`，也可直接回滚停用。
- 路由要求非空的适用与排他条件，优先检查最相似的三张旧卡并继续排除其他路由碰撞。全局上限为 10 张，每仓上限为 20 张。收到新的仓库依赖指纹后，相关卡自动进入 `NeedsRevalidation`，清除旧证据并暂停路由，直到新版本重新通过门控。

本切片提供库内门控和宿主适配接口。宿主负责文件系统别名和执行写域的校验、把动态冒烟测试加入冻结验收套件、供应后台事件和时间，以及认证所有者对具体策略文本的确认。此次验收覆盖本地库与集成测试。

## 既有 Clippy 诊断

处理了库内原有的 17 处指定诊断。两处嵌套条件改写为 `let` 链，权限和子代理运行时使用私有类型别名，按末次聚焦记录取值使用 `next_back()`，排序使用 `sort_by_key`。对涉及公开类型表述、大错误、参数数量和 `async_trait` 展开的诊断使用函数、方法或枚举级的局部豁免。原有公开 API 签名保留，相关文件通过架构棘轮。

## 验收命令与实际输出

五条指定命令均使用以下增量编译环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 格式检查

`cargo fmt -p kiana-session -- --check`

退出码 `0`。无标准输出及标准错误输出。

### 全目标编译检查

`cargo check -p kiana-session --all-targets`

退出码 `0`。

```text
    Checking kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 29.42s
```

### 严格 Clippy

`cargo clippy -p kiana-session --lib --test pm_v2_m2c_m3 --test pm_v2_m2_memo_gate --no-deps -- -D warnings`

退出码 `0`。

```text
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
    Checking kiana-lsp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-lsp)
    Checking kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Checking kiana-headless-protocol v0.1.0 (/home/ctyun/code/kiana/crates/kiana-headless-protocol)
    Checking kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
    Checking kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Checking kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
    Checking kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
    Checking kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
    Checking kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Checking kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
    Checking kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 05s
```

### 三个集成测试目标

`cargo nextest run -p kiana-session --test pm_v2_m2c_m3 --test pm_v2_m2_memo_gate --test pm_v2_m1_workbench --test-threads 4`

退出码 `0`。

```text
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
   Compiling kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
   Compiling kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
    Finished `test` profile [unoptimized] target(s) in 1m 16s
────────────
 Nextest run ID 54182357-b1bd-4fa6-be74-02862861af20 with nextest profile: default
    Starting 32 tests across 3 binaries
        PASS [   0.010s] ( 1/32) kiana-session::pm_v2_m1_workbench contract_prefix_is_verbatim_and_dispatch_checks_hash_revision_and_mode
        PASS [   0.010s] ( 2/32) kiana-session::pm_v2_m1_workbench artifact_peek_reads_bounded_segments_and_verifies_the_receipt
        PASS [   0.010s] ( 3/32) kiana-session::pm_v2_m1_workbench peeks_reject_parent_components_absolute_paths_and_directories
        PASS [   0.011s] ( 4/32) kiana-session::pm_v2_m1_workbench both_peek_routes_reject_symlinks_that_leave_the_workspace
        PASS [   0.009s] ( 5/32) kiana-session::pm_v2_m1_workbench rolling_zone_respects_character_and_token_limits_and_retires_old_text
        PASS [   0.009s] ( 6/32) kiana-session::pm_v2_m2_memo_gate a_custom_backend_cannot_self_authorize_an_automatic_switch
        PASS [   0.009s] ( 7/32) kiana-session::pm_v2_m1_workbench roles_share_the_engine_and_expose_only_their_respective_capabilities
        PASS [   0.010s] ( 8/32) kiana-session::pm_v2_m1_workbench source_peek_is_inclusive_bounded_and_shares_the_turn_quota
        PASS [   0.008s] ( 9/32) kiana-session::pm_v2_m2_memo_gate deterministic_baseline_recognizes_explicit_work_commands_only
        PASS [   0.008s] (10/32) kiana-session::pm_v2_m2_memo_gate feature_gates_enable_one_component_at_each_step
        PASS [   0.009s] (11/32) kiana-session::pm_v2_m2_memo_gate fast_llm_cannot_auto_switch_even_with_a_calibrated_window_and_singleton
        PASS [   0.011s] (12/32) kiana-session::pm_v2_m2_memo_gate drift_physically_evicts_claim_and_preserves_external_trust
        PASS [   0.010s] (13/32) kiana-session::pm_v2_m2_memo_gate jev_abstains_when_the_conformal_set_is_empty_or_malformed
        PASS [   0.012s] (14/32) kiana-session::pm_v2_m2_memo_gate jev_auto_switches_a_singleton_and_echoes_the_project
        PASS [   0.013s] (15/32) kiana-session::pm_v2_m2_memo_gate jev_returns_only_conformal_candidates_in_abstention_hints
        PASS [   0.013s] (16/32) kiana-session::pm_v2_m2_memo_gate memo_expansion_obeys_global_and_requested_budgets
        PASS [   0.010s] (17/32) kiana-session::pm_v2_m2_memo_gate memo_inlines_at_most_three_lines_and_keeps_pointer_metadata
        PASS [   0.009s] (18/32) kiana-session::pm_v2_m2_memo_gate silence_cannot_warm_or_update_the_calibration_window
        PASS [   0.011s] (19/32) kiana-session::pm_v2_m2_memo_gate read_only_heads_use_the_inclusive_confidence_threshold
        PASS [   0.013s] (20/32) kiana-session::pm_v2_m2_memo_gate memo_merges_sources_and_discards_incomplete_pointers
        PASS [   0.009s] (21/32) kiana-session::pm_v2_m2c_m3 always_on_batches_noise_and_uses_each_quiet_tier
        PASS [   0.010s] (22/32) kiana-session::pm_v2_m2c_m3 dynamic_contract_requires_at_least_one_executable_test_before_fanout
        PASS [   0.012s] (23/32) kiana-session::pm_v2_m2c_m3 feature_gates_keep_prior_layers_and_opt_into_m2c_then_m3
        PASS [   0.030s] (24/32) kiana-session::pm_v2_m2c_m3 completion_requires_an_independent_receipt_for_the_exact_composite
        PASS [   0.009s] (25/32) kiana-session::pm_v2_m2c_m3 interruption_cooldown_follows_the_blocker_across_kinds_and_batches
        PASS [   0.035s] (26/32) kiana-session::pm_v2_m2c_m3 dependency_drift_and_owner_policy_edits_invalidate_previously_earned_evidence
        PASS [   0.034s] (27/32) kiana-session::pm_v2_m2c_m3 equal_gains_and_regressions_cannot_promote_a_skill
        PASS [   0.009s] (28/32) kiana-session::pm_v2_m2c_m3 skill_extraction_only_accepts_closed_signals_from_the_host
        PASS [   0.009s] (29/32) kiana-session::pm_v2_m2c_m3 skill_routes_require_exclusions_and_caps_apply_per_scope
        PASS [   0.009s] (30/32) kiana-session::pm_v2_m2c_m3 sub_pm_enforces_depth_and_falls_back_for_overlapping_write_domains
        PASS [   0.013s] (31/32) kiana-session::pm_v2_m2c_m3 static_contract_rejects_frozen_signature_changes_and_removals
        PASS [   0.075s] (32/32) kiana-session::pm_v2_m2c_m3 skill_requires_two_independent_held_out_tasks_and_retires_after_repeated_failures
────────────
     Summary [   0.161s] 32 tests run: 32 passed, 0 skipped
```

### 全仓架构棘轮与 serde 检查

`python3 scripts/check_architecture.py --check-ratchet --check-serde`

首次执行和复跑均退出 `1`，两次输出一致。

```text
[FAIL] ratchet (scanned_files=1825, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-env-client/src/terminal.rs: prod_lines 420 exceeds limit 418
  crates/kiana-env-client/src/watch.rs: inline_test_lines 284 exceeds limit 283
[PASS] serde (scanned_files=1825)
Architecture checks: FAIL (1/2)
```

只读差异检查显示，`terminal.rs` 增加的两行和 `watch.rs` 增加的一行均为空文档注释行。两处均位于任务明确排除的 `kiana-env-client`，全仓验收因此仍有一项未通过。

### 补充核验

复用仓库检查器的 `rust_files`、`check_ratchet` 和 `check_serde`，读取同一基线并将扫描范围限定为 `crates/kiana-session/src/**/*.rs`。退出码 `0`。

```text
[PASS] ratchet (scope=kiana-session, scanned_files=174)
[PASS] serde (scope=kiana-session, scanned_files=174)
```

`git diff --check` 在本次任务范围内通过。比较验收前后的 SHA-256，工作区根 `Cargo.toml`、`Cargo.lock` 和 `crates/kiana-session/Cargo.toml` 内容一致。没有执行 Git 写操作。
