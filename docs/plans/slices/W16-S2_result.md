# W16-S2 实施与验收结果

按任务切片在 `kiana-session-core` 内完成 SC-01 至 SC-04 的指定改动。379 项测试全数通过，并发追加回归额外复跑 10 次均通过。六条指定命令已全部执行，5 条通过。全仓架构检查仍受其他 crate 的行数超限阻挡，本 crate 的 ratchet 和 serde 检查均通过。

实施依据为 [W16-S2 任务书](W16-S2_task.md)、[会话核心审计](../../../reports/crate-gap-audit/kiana-session-core.md)和[前沿差距审计](../../../reports/crate-gap-audit/01-frontier-papers-and-new-repos.md)。

## 实施结果

| 任务 | 行为与回归验证 |
| --- | --- |
| SC-01 请求视图去重 | 恢复计划只把真正孤儿的调用 ID 放进整组移除集合。重复结果在请求视图里保留第一条，后续副本被去除。标准工具结果和保留额外字段的原始 JSON 视图按同一调用 ID 去重。回归经 `convert_to_llm` 验证原始应答仍有且仅有一条，另一条悬挂调用仍会收到合成应答，原会话分支保持原样。 |
| SC-02 父链环检测 | `build_session_path`、`get_branch`、`get_branch_json` 和 `last_prompt_tokens` 共用带 `HashSet<&str>` 的惰性遍历，首次遇到已访问 ID 即终止。体检的 `parent_cycles` 列出各独立环的条目 ID，目录报告提供含环文件数。自环和双节点互环回归覆盖四条读取路径、分支截断和只读诊断。 |
| SC-03 写入一致性 | 获取 writer lease 时保留旧文件身份。身份未知且有现存会话时，在写入临界区内校验会话标识并采纳磁盘条目。ID 生成、父节点选择、条目构造、分支目标校验及落盘使用采纳后的状态，显式分支选择继续生效。`HistorySnapshot` 同时比对会话 ID、活动叶节点及历史字节，压缩和 Work 检查点在锁内重新采纳后才校验和提交。 |
| SC-03 跨进程锁 | 写入和留存维护共用 `kiana-core::FileLock` 的标准 `File::try_lock()` 语义。目录协调锁串行化每会话锁文件的打开及清理。关闭锁句柄后回收每会话锁文件，异常退出释放内核锁，后续触及该会话并正常释放时回收残留文件。回归用真实子进程验证活锁竞争和退出后的重获锁，用两个旧 open 句柄和两个旧 clone 同时追加 32 条，重开后逐项对照 ID 和磁盘顺序中的父指针。 |
| SC-04 列表扫描 | `LineReader` 逐块消费已扫描字节，长行查找分隔符由二次增长降为线性。保留跨缓冲区 CRLF、独立 CR 和末行无换行语义。文件不超过 1 MiB 时全量扫描，超过时读取 64 KiB 文件头、32 KiB 文件尾及一个尾窗边界判定字节，只解析窗口内完整记录。回归检查跨缓冲区长行、尾窗截在记录内时的丢弃行为及头尾元数据。 |
| SC-04 理想缓存费用归因 | 通过 `cache_stats::compute_perfect_cache_attribution` 统计 `cache_read_tokens`、`re_prefill_tokens`、`output_tokens`、对应美元费用和理想缓存命中率。测试覆盖冷启动、prompt 增长、等长、缩短、遗留 JSON 用量、缺失费率和零用量失败占位。 |

缓存归因按一次分支的主要 assistant 请求序列计算。prompt 长度为净输入、缓存读和缓存写之和。首轮和 prompt 缩短轮全量预填充，其余轮次命中上一轮 prompt 长度并预填充新增 token。调用方提供各请求的模型费率，有 token 而缺少费率的费用项返回 `None`。命中率分母为累计 prompt token，无 prompt 时返回 `None`。工具、保活和辅助摘要请求在指标统计范围之外。[CliffCompaction 附录 A.1](https://arxiv.org/html/2609.26779v1#A1.SS1)

大文件列表中的标题、消息数、搜索文本、预览和活动时间以采样窗口为准。含环详情通过会话体检库 API 提供。跨进程行为在 Linux 上以当前锁协议验证，已运行的旧版进程未参与目录协调。多步回滚仅撤销仍连续位于文件末尾的本事务追加，已采纳的其他写入和其后追加均保留。

## 验收环境

Linux x86_64，Cargo 1.99.1，rustc 1.99.1，cargo-nextest 0.9.151。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

## 指定命令的最终结果

| 命令 | 退出码 | 实测结果 |
| --- | --- | --- |
| `cargo fmt -p kiana-session-core -- --check` | 0 | 通过，标准输出为空。 |
| `cargo check -p kiana-session-core --all-targets` | 0 | 通过。 |
| `cargo clippy -p kiana-session-core --lib --bins --no-deps -- -D warnings` | 0 | 通过。 |
| `cargo nextest run -p kiana-session-core --test-threads 4` | 0 | 43 个二进制中 379 项测试通过，0 跳过。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | 全仓 serde 通过。全仓 ratchet 报出的违规全部来自 `kiana-permissions`。 |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | 7 个受检查 crate 均为 0 blockers。 |

### 原始输出

`cargo check`

```text
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 7.21s
```

`cargo clippy`

```text
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 5.87s
```

Nextest 运行编号和汇总

```text
 Nextest run ID b695217b-a284-4d64-b88b-74ab15dfe11d with nextest profile: default
    Starting 379 tests across 43 binaries
     Summary [  24.502s] 379 tests run: 379 passed, 0 skipped
```

全仓架构检查最后一次复跑

```text
[FAIL] ratchet (scanned_files=1936, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-permissions/src/command/destructive.rs: inline_test_lines 374 exceeds limit 150
  crates/kiana-permissions/src/request.rs: prod_lines 427 exceeds limit 426
  crates/kiana-permissions/src/shell/powershell.rs: prod_lines 627 exceeds limit 600
[PASS] serde (scanned_files=1936)
Architecture checks: FAIL (1/2)
```

WASM 严格检查

```text
[PASS] kiana-json (enforced, blockers=0)
[PASS] kiana-telemetry (enforced, blockers=0)
[PASS] kiana-ai (enforced, blockers=0)
[PASS] kiana-agent-core (enforced, blockers=0)
[PASS] kiana-compaction (enforced, blockers=0)
[PASS] kiana-session-core (enforced, blockers=0)
[PASS] kiana-sdk (enforced, blockers=0)
WASM portability checks: PASS (strict-all)
```

## 复跑与范围核验

首轮全量测试是 377 通过、2 失败。旧迁移测试的 fork 默认输出落到沙箱只读的用户目录，测试改为显式使用临时目录。备份失败回归原先把新增的目录共享协调锁视作残留文件，现只允许该协调文件，并继续检查原会话原始字节以及其他目录项。修正后两条回归随全量测试通过。

并发回归使用 `cargo nextest run -p kiana-session-core --test session_writer_lease -E 'test(=concurrent_appends_from_stale_opens_and_clones_all_follow_the_disk_tip)' --test-threads 4 --stress-count 10` 复跑。

```text
 Nextest run ID bc90840f-649b-4015-ae8f-d90df5333f5e with nextest profile: default
     Summary [   1.730s] 10/10 stress run iterations: 10 passed
```

开工前的全仓架构基线已报出 `kiana-permissions/src/approval.rs` 两处超限。共享工作树中的报错文件在复跑期间有变动，最终原始输出见上。本次生产代码改动限于 `kiana-session-core`，整个 crate 的 61 个生产 Rust 文件使用原脚本及原基线定向验收。

```text
ratchet: PASS (61 production Rust files)
serde: PASS (61 production Rust files)
crates/kiana-session-core/src/cache_stats/perfect.rs {'prod_lines': 160, 'max_fn_lines': 59, 'inline_test_lines': 0}
```

根 `Cargo.toml`、`Cargo.lock` 和 `.config/arch-ratchet.json` 的 SHA-256 校验与开工时一致。Git 使用只读状态与差异查询。全 crate 扫描未检出 `serde_json::to_string` 调用。完整命令输出与首轮失败日志保存在 `/tmp/kiana-w16-s2-b8vYXa/`。
