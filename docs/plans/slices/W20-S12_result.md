# W20-S12 执行结果

已完成 `kiana-chord` 的 `CHORD-PM-05/06/07` 和 CPO 红线清理。任务书的 7 条验收命令均已执行，6 条退出 `0`。全仓架构命令因本任务范围外的行数超限退出 `1`。`kiana-chord` 的架构和 Serde 检查均通过。[任务书](W20-S12_task.md) · [产品审计](../../../reports/crate-pm-audit/kiana-chord.md) · [主 PRD §15.4](../../specs/KIANA_MASTER_PRD_v2.md)

## 实现与回归覆盖

- **CHORD-PM-05**　`Frame::validate` 对空字符串返回准确的帧字段路径。`hold.at`、`call.member`、`state.m` 和 `resync.m` 均有精确报错。`Frame::validate_json` 检查解码、字段约束和线上 schema，并返回字段或解码错误。单元及回归测试覆盖空 `resync.m`、有效帧和缺失字段。[帧校验](../../../crates/kiana-chord/src/wire.rs) · [帧回归测试](../../../crates/kiana-chord/tests/wire_validation.rs)
- **CHORD-PM-06**　`Unsubscribe` 在析构时自动退订，显式 `.unsubscribe()` 可重复调用，`.detach()` 可延续订阅。`StaticRegistryView` 在锁外同步交付首次快照，之后按安装顺序交付首次回调期间排队的更新。测试覆盖自动和显式退订、保留订阅、回调读表和再入订阅、并发安装及回调 panic 后的清理。[订阅句柄](../../../crates/kiana-chord/src/types.rs) · [注册表](../../../crates/kiana-chord/src/registry.rs) · [订阅回归测试](../../../crates/kiana-chord/tests/registry_subscription.rs)
- **CHORD-PM-07 契约和绑定**　非法 Token 保留错误码、可用的版本、字段路径和解码错误，并给出修正字段或重新生成 Token 的建议。跨版本绑定列出 provider、consumer 及受支持的版本，提示换用已支持版本或注册适配器。同版本绑定列出冲突成员及其 JSON Pointer，修正本地成员显示的多余前导点。测试覆盖 host 多余字段、版本数值溢出、适配器缺失与同时出现的多个成员冲突。[Token 诊断](../../../crates/kiana-chord/src/contract/describe/token_diagnostics.rs) · [绑定诊断](../../../crates/kiana-chord/src/contract/coverage.rs) · [契约回归测试](../../../crates/kiana-chord/tests/contract.rs)
- **CHORD-PM-07 SQLite**　迁移错误包含元数据表名、适配器提供的库路径、实际与预期版本，以及适用的失败步骤、语句序号和 SQLite 原始原因。版本过新时提示升级 Kiana 或切换数据库路径。测试覆盖文件库和内存库版本冲突、迁移编号错误、缺少元数据行、SQL 冲突和事务回滚。[SQLite 诊断](../../../crates/kiana-chord/src/sqlite/migrations.rs) · [SQLite 回归测试](../../../crates/kiana-chord/tests/sqlite_node.rs)
- **CPO**　将布尔 schema 拒绝文案改为 `is disallowed by this schema`，保留现有的错误关键字和结构化路径。测试沿用 TypeBox 参考夹具，并明确校验 Rust 对外文案。严格扫描中本 crate 从 1 处降为 0 处。为通过严格 Clippy，测试中的 JSON 文本改用 `kiana-json`，结构化断言直接比较 `Value`。[Schema 诊断](../../../crates/kiana-chord/src/schema/diagnostics.rs) · [Schema 回归测试](../../../crates/kiana-chord/tests/schema.rs)

## 验收命令与结果

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-chord -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-chord --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-chord --features sqlite-node --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-chord --test-threads 4
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-chord --features sqlite-node --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
python3 scripts/check_cpo_redlines.py --check --strict --json
```

| 验收项 | 退出码 | 实际结果 |
| --- | ---: | --- |
| Cargo fmt | `0` | 通过 |
| Cargo Clippy，默认配置 | `0` | 所有目标通过 `-D warnings` |
| Cargo Clippy，`sqlite-node` | `0` | 所有目标通过 `-D warnings` |
| Cargo nextest，默认配置 | `0` | 259 项全部通过，0 项跳过 |
| Cargo nextest，`sqlite-node` | `0` | 295 项全部通过，0 项跳过 |
| 全仓架构与 Serde 检查 | `1` | Serde 通过。最新复跑中，ratchet 的超限条目全部位于 `kiana-sandbox` 和 `kiana-tui` |
| CPO 基线检查 | `0` | 0 处超出基线的命中 |
| CPO 严格 JSON 核验 | `1` | 全仓剩余 115 处，`crates/kiana-chord/` 剩余 0 处，扫描器错误 0 处 |

全仓架构复跑的超限项包括 `kiana-sandbox/src/execution_policy.rs` 的生产行数 `684 > 677`，以及 `kiana-tui/src/components/editor/render.rs` 的生产行数 `528 > 502`。另外用同一脚本的规则检查 `crates/kiana-chord/src/**` 的 64 个 Rust 文件，ratchet 与 Serde 均通过。

本次写入仅涉及 `crates/kiana-chord/**` 和本报告。根清单、锁文件和本 crate 清单的 SHA-256 前后一致。Git 仅用于只读核对。
