# 常见理解误区

下面每一条都是**新人读这个仓库时最容易产生的误解**。每条给出正确理解与证据位置。
若你发现某条已经过时，请修正本文，并更新对应的实现主题页或验证矩阵。

真的出过错、有提交和 CI 记录的，记在[教训](lessons/README.md)里，这里不重复。

---

## 1. “源码里到处写 `TS 源：packages/...`，是不是移植没清理干净？”

不是。这些注释是**历史溯源与迁移参考**：告诉你这段代码最初对应哪个 TS 文件、旧数据
格式从哪里来。`ADR-015` 已取消 Pi/TS 的长期行为兼容约束；当前契约以 Kiana 原生领域
模型与当前产品 Wiki 为准。已持久化数据仍需迁移、
版本化、可回滚（例如会话 JSONL v1→v3）。

正确做法：修改行为前先读对应的主题页、ADR 与测试；不要因为“看起来像遗留”就删除
溯源注释，但也不要把它当成必须逐字复刻的契约。

---

## 2. “JSON 输出直接用 `serde_json::to_string` 就行吧？”

不行。`serde_json` 与 JavaScript 的 `JSON.stringify` 在四处不同：

- 数字格式：`1e+21`、`1e-7`、`-0` → `"0"`、`NaN`/`Infinity` → `null`；
- 对象键序：JS 整数键优先，再按插入序；
- 字符串转义与 UTF-16 行为；
- 错误消息文本。

凡是会写入磁盘、发给模型或进入协议流的 JSON，必须走 `kiana-json`
（`stringify`、`format_js_number`、`sort_js_keys`）。证据：
`crates/kiana-json/src/lib.rs` 模块文档、[架构参考](../reference/ARCHITECTURE.md) §4.3。

---

## 3. “Rust 的 `char` 就是字符，按它算长度就行吧？”

JS 的字符串按 **UTF-16 code unit** 计数与切片，Rust 的 `str` 是 UTF-8 字节，
`chars()` 是 Unicode 标量。对 emoji 等非 BMP 字符，两者计数不同。凡是复刻
`string.length`/`slice`/`substring`/`padStart` 的地方，必须按 UTF-16 计数并避免拆开
代理对。证据：[架构参考](../reference/ARCHITECTURE.md) §4.6、`kiana-json/src/js_parse.rs` 的模块文档
（错误位置按 UTF-16 计数）。

---

## 4. “异步任务用 `tokio::spawn` 就行吧？”

主程序运行在 **current-thread + `LocalSet`** 上，扩展运行时（rquickjs）与部分会话
状态是 `!Send`。**持有这些状态的任务**必须用 `spawn_local`（或 `run_on_session_thread`
投递回会话线程）；`tokio::spawn` 只适用于 `Send` future（仓库里确实也有这种用法）。
放错地方会直接编译失败，或迫使你错误地给状态加锁。注意：在 current-thread runtime 上
`tokio::spawn` 仍在本线程执行，选错 API 的代价是 `Send` 约束，不是线程切换。
证据：[进程运行时](../../../crates/kiana-coding-agent/src/entrypoint.rs)、[架构参考](../reference/ARCHITECTURE.md) §4.2。

---

## 4.1 “异步函数里直接用 `std::fs` 读一点东西没事吧？”

主运行时是 current-thread，界面、模型和后台任务共用这一个线程；在 `async` 函数里同步删目录、复制、遍历目录或读大文件，磁盘慢时界面会卡一下。这类批处理要整段放进 `tokio::task::spawn_blocking`，等待时用 `tokio::select! { biased; ... }` 响应 `CancellationToken`，`JoinError` 映射成错误返回。只有读很小配置、对单个新建文件做一次 `metadata` 这类确定不会慢的操作可以保留同步，并在调用点写清原因。证据：`crates/kiana-session/src/integrations/worktree.rs`、`crates/kiana-session-core/src/session_manager/listing.rs`、`crates/kiana-session/src/work_d0/migration.rs`。

---

## 5. “事件流结束了就代表成功；失败会发一个错误事件吧？”

`agent_loop` 返回的流在循环**正常结束**时才 `end()`；循环内部失败（provider 报错、
`convertToLlm` panic 等）时任务直接退出，**不 end、不发错误事件**，`result()` 永远
pending。这与 TS 没有 `catch` 的行为一致。调用方必须同时处理失败与取消路径。
证据：`crates/kiana-agent-core/src/agent_loop.rs` 顶部文档与 `run_agent_loop`。

---

## 6. “并行工具调用的结果顺序应该和事件顺序一致吧？”

[工具调度器](../../../crates/kiana-agent-core/src/agent_loop/tool_scheduler.rs)按源顺序发送
`tool_execution_start` 并准备调用。相邻的 `Shared` 调用组成并发组，默认每组最多 8 个。
`Exclusive` 调用单独运行，未声明并发能力的工具属于这一类。组内
`tool_execution_end` 随完成发出，工具结果和用量仍按源顺序写入批次。
[并发分类](../../../crates/kiana-agent-core/src/tool_concurrency.rs)定义默认值和分类规则。

---

## 7. “Rust 里传的是值，工具参数改了就改了吧？”

TS 的 assistant 消息、`newMessages` 与 `currentContext.messages` 引用同一个对象，
`prepareArguments` 的就地改写对三者同时可见。Rust 是值语义，所以工具批次执行后要调用
`sync_assistant_message` 把改写写回上下文与本轮返回值。删掉它会改变模型看到的参数。
证据：`agent_loop.rs` 的 `sync_assistant_message` 注释。

---

## 8. “AgentSession 和 Agent 不是一回事吗？为什么都有 subscribe/state？”

- `Agent` 是**循环**：消息、模型、工具、steering 队列、事件订阅；
- `AgentSession` 是**业务门面**：配置、认证、持久化、压缩、扩展、资源加载，
  并持有 `Agent`。

需要“跑一轮对话”时用 `AgentSession::prompt`；需要直接驱动循环或做 SDK 集成时用
`Agent`。证据：`kiana-session/src/agent_session/`、`kiana-agent-core/src/agent.rs`。

---

## 9. 跨 crate 传递错误

库代码使用具体错误类型。公开错误的分类、结构和错误码由 Kiana 当前接口决定，跨进程错误须遵守已发布协议。
跨 crate 的错误转换写在错误定义所在的 crate（`impl From<X> for Y`），由边界统一映射成协议字段或 UI 文案。 [架构 §4.1](../reference/ARCHITECTURE.md#41-错误类型策略)

---

## 10. 浏览器存储与原生存储

根工作区的文档与事务存储在 `kiana-core::storage`，包含 JSONL、记录存储和工作流检查点。
IndexedDB 与 Cloudflare Durable Objects 是移植阶段的浏览器和云运行时边界。 [当前存储模块](../../../crates/kiana-core/src/storage/mod.rs)

---

## 11. Cargo feature 改变可用接口

关闭 `kiana-extensions` 的 `runtime` 后，只保留由 `kiana-ext-api` 再导出的接口。关闭 `kiana-codemode` 的 `wasm` 会移除默认执行后端。
评估 feature 变更时，先核对目标 crate 的 `[features]` 和消费方的显式依赖。 [扩展清单](../../../crates/kiana-extensions/Cargo.toml) · [Code Mode 清单](../../../crates/kiana-codemode/Cargo.toml)

---

## 12. “测试失败了就重新生成黄金文件吧？”

不要。黄金测试（`crates/*/tests/golden/`、`*.snap`、fixture）记录可核对的产品行为。先确认失败对应的协议、格式或交互契约，再评估是否更新预期。涉及持久化或公开协议时一同核对迁移及兼容性。
证据：[架构参考](../reference/ARCHITECTURE.md) §4.8。

---

## 13. “`KIANA_API_BASE_URL` 不设置应该会回退到官方服务吧？”

不会。Kiana 不内置任何上游服务域名。未配置时：远端模型目录只用缓存、版本检查跳过、
安装遥测跳过、MCP CIMD 明确报错、托管更新要求显式端点。配置见
[模型、凭据和环境变量](../10-engineering-operations.md#模型凭据和环境变量)。

---

## 14. “单线程 crate 里用 `Mutex` 是多余的，用 `RefCell` 就行吧？”

单线程指的是**任务不跨线程**，不等于没有重入/借用冲突。仓库里使用 `Mutex` 的地方
各有原因（共享句柄、跨回调访问、需要忽略中毒后继续使用），不能一概替换。
看到 `std::sync::Mutex` 时先确认：谁持有它、是否跨 `.await`、是否存在重入路径；
确认后再决定能否改成 `RefCell`。证据：`kiana-session/src/agent_session/mod.rs` 的辅助
`lock()`、扩展 runner 中的锁使用；`docs/wiki/maintainer/comment-standards.md` §4.4 对并发注释的要求。

---

## 15. “注释里说‘线程安全’‘性能更好’，应该可以直接信吧？”

本仓库的写作规范要求：没有基准数据不写“性能更好”，没有证明不写“线程安全”。
如果你看到这类结论但没有测试或代码依据，请移除它，或明确标成尚未验证并补充责任人和核对路径。
证据：`docs/wiki/maintainer/comment-standards.md` §5、§8。

---

## 16. “`cargo test --workspace` 是最稳妥的验证方式吧？”

它很贵，也不是 CI 的跑法。CI 用 nextest，每条测试一个进程。`cargo test` 把一个入口里的测试放在同一个进程，
改环境变量的测试可能互相影响。日常改动先用 `cargo nextest run -p <crate>`；只有在合并/发布前才跑全量。
证据：根 `Cargo.toml` 的 `[profile.test]` 注释、[验证说明](../12-validation.md#测试放在哪里怎么只跑一个)。

---

## 17. “规则里的 `/` 和 `./` 都是相对进程当前目录吧？”

在 `glob:` 和路径工具的括号规则里，`/x` 和 `./x` 都以**第一个工作区根**为根。
主机绝对路径写作 `//x`，Windows 上写作 `//C:/...`。裸模式也以工作区为根，
含 `/` 的模式锚定到根，无 `/` 的裸模式按 gitignore 语义匹配任意深度。

引擎以创建时显式传入的工作区根为基准，解析相对规则和相对请求路径。匹配从不读取进程 cwd，
之后调用 `chdir` 不会改变匹配结果。Claude Code 的 `/` 按 settings 来源根解释，
Kiana 的 `/` 固定为工作区根。迁移配置时需按目标路径改写规则。

证据：`crates/kiana-policy/src/path_glob.rs`、
`crates/kiana-policy/tests/path_glob.rs` 的 `rule_paths_do_not_follow_process_cwd`、
[`docs/wiki/user/permissions.md`](../user/permissions.md)。

---

## 18. “过载时切到 fallback 模型后，应该把它保存成用户选的模型吧？”

fallback 只在发生过载的当前回合内切换请求模型。下一回合继续从用户选定的模型发起请求。
会话的 `model`、`modelChanges` 和 settings 的默认模型保留用户选择。记录过载切换用
`FallbackModelSwitched`，用户主动切换用普通模型选择流程。

证据见 `crates/kiana-session/tests/agent_session_fallback_models.rs` 的
`fallback_does_not_persist_model_change`。
