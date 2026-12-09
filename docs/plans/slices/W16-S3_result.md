# W16-S3 压缩整改结果

已按任务文件及两份本地权威审计完成 `kiana-compaction` 内的改动。六条指定命令全部实跑并通过。统一验收批次的全仓架构检查报告 `kiana-config` 的两项行数基线超限，随后原命令复跑通过。WASM 严格可移植性检查通过，七个 crate 的阻塞依赖均为 0。补充的实际 WASM 目标编译因工具链缺少目标标准库而中止。

## 实现结果

| 项目 | 改动 |
| --- | --- |
| CMP-01 | 旧版、结构化及切分轮次的前缀摘要共用多窗口折叠。每窗按 `floor(context_window × 0.8) - output_reserve` 计算输入上限，计入系统提示、模板、旧摘要和边界开销。超长单条消息按 UTF-16 估算、沿 Unicode 字符边界截断，每窗成功后向下一窗传递摘要并累加用量。遇到直接拒绝或流式溢出时，按实际发送的可变输入减半重试。持续溢出时只丢弃完整头部组，至少保留一组，每个待处理窗口最多重试三次。PTL、投影切点和现有会话摘要入口均检查工具调用配对。现有会话入口与完整流水线共用摘要和回退逻辑，耗尽溢出重试后可产出受预算约束的确定性摘要。 |
| CMP-02 | 年龄裁剪与聚合预算尊重最新压缩边界和生效的 `ContextEdit`。保留既有 artifact 路径占位符，保护 `artifact://` 和可识别的旧磁盘路径回读。摘要从原投影提取证据，附带的裁剪计划仅作用于保留区。完整流水线在单独裁剪足以回到阈值以下时直接返回裁剪结果。 |
| CMP-03 | 结构化解析先剥离末尾的文件清单，并识别 `---` 后的 split-turn 标题。将结构化模型输出视为对任务状态的完整更新，避免把措辞变化前的活动项和阻塞项重新加入。确定性回退在预算内继承旧目标和任务状态，在详情中保存 `fallback=no-llm` 和 `version=1`，文件清单超出正文预算时仍可从详情恢复。 |
| CliffCompaction | 导出 `CompactionMode`、`CliffOptions` 和 `cliff_compact`。达到阈值才替换请求上下文，阈值以下继续追加，连续触发时直接丢弃上一压缩块。保留系统提示、首条任务及最近 K 个 Assistant 轮次及其工具消息，旧工具输出超过 500 字符即省略，旧思考摘录最多 300 字符。工具签名保留工具名、命名空间及完整参数，同资源保留最后一次成功调用。算法全程零模型调用。 |
| 推理签名续接 | 从待压缩区选取最后一条带签名且可用的 Assistant 记录。目标是保留区内的首个可用 Assistant，当其与源记录的 API、供应方和模型相同且自身没有签名时，复制原始签名块。签名可能覆盖完整思考正文，因此协议块保持原样，300 字符上限用于压缩块中的历史摘录。 |
| CMP-04 | 年龄裁剪和请求前聚合预算基于缓存读写用量与时间戳保护仍有效的前缀。普通缓存按 5 分钟估算，有一小时写入记录时按 1 小时估算，最新压缩后重新确定缓存前缀。Cliff 在预算阈值之间保留请求历史前缀。 |
| CMP-07 / CMP-08 | 文件和技能恢复直接渲染去重时选中的最新记录，使元数据与正文来源一致。摘要输入、分支摘要、文件清单和恢复附件共用对五类 XML 边界标签开闭形式的大小写不敏感转义，外层由程序生成的标签正常输出。 |
| CMP-09 | Work 压缩先修复可恢复的旧条目，再筛选投影条目并展平重建消息。从筛选结果选切点并计算 token，排除其他 Work 消息时按当前消息重新估算，避免沿用全分支 provider usage。 |

`cliff.rs` 共 338 生产行，最长函数 69 行。新建的摘要窗口模块共 331 生产行，最长函数 79 行。以仓库架构脚本的同一基线对本 crate 的 29 个源码文件复核，零超限。源码与测试中无 `serde_json::to_string` 调用。本次的仓库写入限于目标 crate 和本报告，未执行 Git 写操作。

## 验收记录

全部 Cargo 命令使用任务指定的 `CARGO_INCREMENTAL=1`、`RUSTC_WRAPPER=`、`CARGO_TARGET_DIR=/data/cargo-target`、`CARGO_BUILD_JOBS=4`。

| 命令 | 退出码 | 实际输出 |
| --- | --- | --- |
| `cargo fmt -p kiana-compaction -- --check` | 0 | 无输出。 |
| `cargo check -p kiana-compaction --all-targets` | 0 | `Finished dev profile [unoptimized + debuginfo] target(s) in 10.96s` |
| `cargo clippy -p kiana-compaction --lib --bins --no-deps -- -D warnings` | 0 | `Finished dev profile [unoptimized + debuginfo] target(s) in 1.83s` |
| `cargo nextest run -p kiana-compaction --test-threads 4` | 0 | 14 个测试二进制。实跑 200 项，200 项通过，2 项跳过。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 复跑扫描 1950 个文件，ratchet 和 serde 均通过。 |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | `WASM portability checks: PASS (strict-all)`。全部七个 crate 均为 `blockers=0`。 |

Nextest 运行 ID 为 `206c28ab-0861-4407-a021-027d9831d41e`。两个跳过项是已有的 `should_generate_a_compaction_result_for_the_large_session` 和 `should_produce_valid_session_after_compaction`，均通过 `#[ignore]` 标注需要真实的 `ANTHROPIC_OAUTH_TOKEN`。新增覆盖包括大单条消息、多窗口用量累加、两类溢出信号、延迟工具结果的切点、裁剪证据及减压短路、第二次 Cliff、签名迁移、最新恢复记录及 Work 用量隔离。

统一验收批次的全仓架构检查退出码为 1，输出如下。

```text
[FAIL] ratchet (scanned_files=1949, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-config/src/models/runtime.rs: prod_lines 3564 exceeds limit 3563
  crates/kiana-config/src/settings/layers.rs: max_fn_lines 182 exceeds limit 176
[PASS] serde (scanned_files=1949)
Architecture checks: FAIL (1/2)
```

随后在同一工作区原样复跑，退出码为 0。

```text
[PASS] ratchet (scanned_files=1950, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1950)
Architecture checks: PASS (2/2)
```

补充执行 `cargo check -p kiana-compaction --lib --target wasm32-unknown-unknown`，退出码为 101，编译器报 `error[E0463]: can't find crate for core`。当前工具链未安装该目标，实际 WASM 编译与运行未获验证。

## 实施决策与运行边界

- 摘要输出预留优先使用模型声明的输出上限，缺省为 4096；遇到小窗口时按固定提示开销下调。未声明窗口时使用 64000 token 作为预算估算。token 预算为启发式估算，实际超窗由 provider 响应触发重试。
- Cliff 的 K 统计 Assistant 轮次，裁剪边界会向前扩展以容纳完整工具配对。系统提示、首条任务及近期轮次本身过大时，压缩后仍可能超过 B。调用方使用返回的压缩块位置来衔接下一次 Cliff。它是可选的请求上下文 API，`AgentSession` 默认走既有结构化摘要入口。主会话的 provider 缓存命中率未实测。
