# W15-S2 实施与验收报告

CHORD-001、002、003、005、007 已在 `kiana-chord` 实现。任务指定的 8 条验收命令均通过，Nextest 默认配置通过 248 项，启用 `sqlite-node` 通过 282 项。

## 实施结果

| 编号 | 实现与回归覆盖 |
| --- | --- |
| CHORD-001 | 打开数据库、执行 SQL、等待忙锁、提交、回滚和关闭检查点均在后台 SQLite 线程运行。写连接由一个线程独占，事务回调继续由调用方异步执行，取消回调会关闭事务命令通道并触发后台回滚。新增 `read_transaction` 和 `read_transaction_typed`。WAL 文件使用两个 `READ_ONLY`、`query_only` 的连接执行 `BEGIN DEFERRED`，写事务继续使用 `BEGIN IMMEDIATE`。内存、临时或无法启用 WAL 的数据库使用单连接的延迟只读事务。回归测试覆盖 `LocalSet` 忙锁期间的定时任务、等待 `BEGIN` 时取消、两个并行读取快照与写入、内存库只读限制及设置恢复。 [驱动](../../../crates/kiana-chord/src/sqlite/node.rs) · [后台线程](../../../crates/kiana-chord/src/sqlite/node/worker.rs) · [SQLite 并发测试](../../../crates/kiana-chord/tests/sqlite_worker.rs) |
| CHORD-002 | Schema 遍历使用 `MAX_SCHEMA_DEPTH = 64`，按活动调用路径上的 `(schema 指针, 实例路径)` 检测环。校验共享该保护处理 `$ref`、`$recursiveRef` 和 `$dynamicRef`，默认值与清洗也受环和深度保护。`errors` 及 `normalize` 可返回带关键字、Schema 路径、实例路径和参数的 `schemaCycle` 或 `schemaDepth` 错误。优先使用 `regex::Regex`，并对 ECMAScript 兼容回退设置预算。`email`、`uri`、`uri-reference` 使用缓存的线性正则。语法预检按 Schema 关键字遍历，默认值、示例等数据可包含普通的 `pattern` 属性。测试覆盖三种引用、有效递归、边界深度、线性匹配与回退预算。 [遍历保护](../../../crates/kiana-chord/src/schema/traversal.rs) · [正则匹配](../../../crates/kiana-chord/src/schema/regex_pattern.rs) · [诊断](../../../crates/kiana-chord/src/schema/diagnostics.rs) · [Schema 边界测试](../../../crates/kiana-chord/tests/schema_limits.rs) |
| CHORD-003 | `SignalState` 在同一互斥锁下保存原因、监听器与注册序号，先写入原因并取走回调，再发布原子位，在锁外取消 token 和通知监听者。已中止后注册会立即收到原始原因。通知隔离唤醒器和普通监听器的 panic，在同步通知结束后向调用方抛出第一个 panic。回归覆盖并发组合、原因可见性、晚注册、回调重入及 panic 后的组合传播。 [取消实现](../../../crates/kiana-chord/src/context/index.rs) · [上下文测试](../../../crates/kiana-chord/tests/context.rs) |
| CHORD-005 | `emit_string` 通过 `strip_prefix` 借用后缀，命中时仅为 `Append` 持有的后缀分配。应用器及待发送操作合并用 `push_str` 复用字符串容量，合法 `Permute` 用 `mem::take` 移动现有元素。测试检查多字节往返、替换字符与代理对边界、内存复用和受信任入口的重复下标语义。 [Diff](../../../crates/kiana-chord/src/delta/diff.rs) · [应用器](../../../crates/kiana-chord/src/delta/index/application.rs) · [待发送操作](../../../crates/kiana-chord/src/delta/pending.rs) |
| CHORD-007 | `SqliteError` 提供结构化 `SqliteErrorCode`、原始扩展码和错误源，保留已有错误文案及回滚聚合错误。`INTEGER` 读写使用完整 `i64`。往返测试覆盖 `2^53` 之外的正负整数与 `i64::MIN`、`i64::MAX`，另通过真实 SQLite 错误验证分类和错误源。 [错误类型](../../../crates/kiana-chord/src/sqlite/database.rs) · [SQLite 驱动测试](../../../crates/kiana-chord/tests/sqlite_node.rs) |

## 兼容性与范围

- 独立文档物化的现有调用仍由 `kiana-durable` 通过普通 `transaction_typed` 进入写事务。只读入口已经在 `kiana-chord` 提供并验证，迁移该调用点超出本切片允许的 crate 范围。 [文档读取调用](../../../crates/kiana-durable/src/storage/sqlite/storage.rs#L2254)
- 正则语法预检允许最多 4096 字节和 32 层分组。需要回溯的 ECMAScript 兼容表达式仅在模式、文本和回溯选择数都满足预算时匹配，超预算由校验报告为 `patternLimit`。规范化在递归复制前以迭代方式限制程序构造的原始 JSON 深度至 256 层。原先返回 `Value` 的 `default_value` 与 `clean_value` 保留函数签名，触发保护时停止进一步递归。`normalize` 会返回结构化错误。
- 使用同一架构检查器复查 `kiana-chord` 的 62 个源文件，Ratchet 和 Serde 均通过。`context/index.rs` 为 1139 生产行，`delta/diff.rs` 为 1028 行，`sqlite/node.rs` 为 624 行。新增生产文件 `node/worker.rs`、`regex_pattern.rs` 和 `traversal.rs` 分别为 377、189 和 167 行。
- 本次写入限于 `crates/kiana-chord` 和本报告。crate 局部清单为现有 `rusqlite` 启用了 `hooks`，用于保持只读事务约束。根 `Cargo.toml` 和 `Cargo.lock` 的 SHA-256 在实施前后相同。Git 操作均为只读检查。

## 验收命令与实际输出

所有命令使用 `CARGO_INCREMENTAL=1`、空 `RUSTC_WRAPPER`、`CARGO_TARGET_DIR=/data/cargo-target` 和 `CARGO_BUILD_JOBS=4`。下方保留退出码和实际输出的结果行，完整终端日志保存在 `/tmp/kiana-w15-s2.EjlU9u/`。

```text
$ cargo fmt -p kiana-chord -- --check
Exit code: 0
```

```text
$ cargo check -p kiana-chord --all-targets
Exit code: 0
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.44s
```

```text
$ cargo check -p kiana-chord --features sqlite-node --all-targets
Exit code: 0
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.38s
```

```text
$ cargo clippy -p kiana-chord --lib --no-deps -- -D warnings
Exit code: 0
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.36s
```

```text
$ cargo clippy -p kiana-chord --features sqlite-node --lib --no-deps -- -D warnings
Exit code: 0
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 8.31s
```

```text
$ cargo nextest run -p kiana-chord --test-threads 4
Exit code: 0
    Finished `test` profile [unoptimized] target(s) in 3.27s
 Nextest run ID 5c3415a2-f263-4256-8c59-c2ca737d76ad with nextest profile: default
    Starting 248 tests across 14 binaries
     Summary [   1.288s] 248 tests run: 248 passed, 0 skipped
```

```text
$ cargo nextest run -p kiana-chord --features sqlite-node --test-threads 4
Exit code: 0
    Finished `test` profile [unoptimized] target(s) in 8.82s
 Nextest run ID a3d97f68-b95a-4766-847b-813a4e9a91c1 with nextest profile: default
    Starting 282 tests across 14 binaries
     Summary [   1.716s] 282 tests run: 282 passed, 0 skipped
```

```text
$ python3 scripts/check_architecture.py --check-ratchet --check-serde
Exit code: 0
[PASS] ratchet (scanned_files=1902, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1902)
Architecture checks: PASS (2/2)
```
