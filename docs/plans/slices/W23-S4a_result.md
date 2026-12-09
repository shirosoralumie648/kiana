# W23-S4a `kiana-chord` 实施与验收

本切片实现 `CHORD-PM-01/02/03/04/08/09/10`。`CHORD-PM-05/06/07` 已在 W20-S12 实施，由本次全量回归覆盖。 [切片任务](W23-S4a_task.md) · [W20-S12 验收](W20-S12_result.md) · [产品评审](../../../reports/crate-pm-audit/kiana-chord.md) · [主 PRD §15.4](../../specs/KIANA_MASTER_PRD_v2.md)

## 实施与回归

| 追踪项 | 实施与回归 |
| --- | --- |
| `CHORD-PM-01` | `assert_valid` 和规范化入口优先显示必填与类型错误，内联实际类型、枚举候选值和常量。未知键按对象分组，附近似拼写、修复提示和省略数量。`details` 提供 `errors` 与 `totalErrors`，低层 `errors` 和 `raw_errors` 保留 TypeBox 兼容形状。 |
| `CHORD-PM-02` | `WireError` 双向保留结构化 `details`，以有序诊断消息恢复 `Error::source`。详情超过 4 KiB 时返回截断标记。新发出的原始错误显式标记其消息格式，旧帧仅剥离与当前 `code` 和 `reason` 精确匹配的协议前缀。旧帧原文若恰好以同一前缀开头，接收端仍按旧协议规则解读。 |
| `CHORD-PM-03` | `PendingOps` 默认执行 8 MiB 估算字节预算，适用于首批、合并追加与 `Replace`。`PendingStats` 暴露估算字节数、合并次数和溢出状态，每轮溢出触发一次可选回调，并标明字节或条数原因。首批保留原有条数快路径。 |
| `CHORD-PM-04` | 普通 JSON Schema 可直接调用 `normalize_json_schema`，或用 `JsonSchema::new` 预处理一次后重复使用。Rust prelude 和示例说明 `Ctx` 与 `ContextRef` 的使用边界，历史兼容入口在 Rustdoc 中隐藏。 |
| `CHORD-PM-08` | `diff_revisions_with` 可按 `id`、`key`、`callId` 或自定义唯一主键对齐对象数组，组合删除、重排、插入以及最终索引上的窄路径更新。现有 `diff_revisions` 保留 TypeBox/TS 兼容语义。 |
| `CHORD-PM-09` | `OutputBuffer` 跨分块及内存窗口切点追踪 CSI/OSC 序列，归一化 CRLF 并折叠回车进度更新。`head_and_tail` 在同一字节预算内保留首尾，`snapshot_with_segments` 提供展示分界和省略计数。使用生产者的 `OutputSkip` 时，恢复点从普通文本状态开始，因为跳过的字节无法提供转义状态。 |
| `CHORD-PM-10` | 内存索引 `FileWorkIndex::find_work_by_file` 按路径返回活跃和历史 Work/Run 的借用切片。`with_timeout` 继承父取消、值与遥测，超时提供类型化原因，句柄析构停止定时器。`Frame::summary` 单行呈现路由和负载大小，省去载荷与错误正文。 |

## 验收

每条 Cargo 命令均使用 `CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2`。Clippy 和测试命令使用 `--locked`。

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-chord -- --check` | 0 | 通过 |
| `cargo clippy --locked -p kiana-chord --all-targets -- -D warnings` | 0 | 默认配置全目标通过 |
| `cargo clippy --locked -p kiana-chord --features sqlite-node --all-targets -- -D warnings` | 0 | `sqlite-node` 全目标通过 |
| `cargo nextest run --locked -p kiana-chord --test-threads 4 --status-level fail --final-status-level fail` | 0 | 282 项通过，0 项跳过 |
| `cargo nextest run --locked -p kiana-chord --features sqlite-node --test-threads 4 --status-level fail --final-status-level fail` | 0 | 318 项通过，0 项跳过 |
| `cargo test --locked -p kiana-chord --doc` | 0 | 快速上手示例通过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | 全仓 Serde 通过，ratchet 在切片范围外有 8 项超限 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 全仓通过，较基线新增 0 项 |

Nextest 运行 ID 分别为 `c287090a-eb3e-4e01-8c20-18a4975912d9`（默认）和 `addaaf20-592b-485e-b853-637d3da758bb`（`sqlite-node`）。使用同一检查器与基线对 `kiana-chord/src` 的 74 个 Rust 文件进行限制范围内的复核，ratchet 和 Serde 均通过。

全仓 ratchet 最终复跑的超限项均在切片范围外。实施前的全仓扫描通过，后续复跑中的范围外结果随共享工作树变动。

| 相对仓库的路径 | 指标 | 实测 / 上限 |
| --- | --- | ---: |
| `crates/kiana-ai/src/api/anthropic_messages.rs` | 最长函数行数 | 693 / 692 |
| `crates/kiana-ai/src/api/google_vertex.rs` | 最长函数行数 | 121 / 120 |
| `crates/kiana-ai/src/api/simple_options.rs` | 生产行数 | 371 / 366 |
| `crates/kiana-codemode/src/runtime/execution/mod.rs` | 生产行数 | 642 / 594 |
| `crates/kiana-codemode/src/types.rs` | 生产行数 | 1157 / 1141 |
| `crates/kiana-codemode/src/wasm.rs` | 最长函数行数 | 49 / 44 |
| `crates/kiana-config/src/models/config_file.rs` | 生产行数 | 1323 / 1319 |
| `crates/kiana-config/src/models/runtime.rs` | 生产行数 | 3574 / 3563 |

写入范围为 `crates/kiana-chord/**` 和本报告。根清单、本 crate 清单、`Cargo.lock` 与架构基线的 SHA-256 前后一致。Git 仅用于只读核对。
