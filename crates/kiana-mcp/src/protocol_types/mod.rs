//! `protocol/types.ts` + `protocol/content.ts`：协议版本、能力、Tool/Resource/Prompt 类型与
//! 内容块 → 模型内容的转换。
//!
//! TS 源：`packages/mcp/src/protocol/types.ts`、`packages/mcp/src/protocol/content.ts`
//! （`docs/wiki/reference/spec/telemetry-mcp.md` §10、§11）。
//!
//! # 形状
//!
//! TS 这些都是**结构类型**：客户端只校验一个子集，其余解析后的 JSON 原样传递。Rust 侧因此把
//! 每个结构体建模成「已知字段 + [`extra`](Tool::extra) 兜底」：
//! `#[serde(rename_all = "camelCase")]` 保持线上名字，`#[serde(flatten)] extra: Map<String, Value>`
//! 保留未知字段（调用方会读 `icons`、`_meta` 等），因此服务器发来的对象可以逐字往返。
//!
//! **反序列化是宽松的**（见下方的「宽松反序列化的两阶段实现」一节）：TS 的接口只在编译期存在，运行期
//! `client.ts` 只校验 `isTool`/`isResource` 之类的子集。因此**参与宽松路径的结构体**不派生
//! `Deserialize`（改由共享宏与手写实现提供），而是接受缺失的必填字段，并把类型不符的
//! 已知字段原样留在 `extra` 里 —— 与 TS 一样"不因一个畸形字段就整体失败"。**可选**字段
//! （`Option<T>`）只在类型相符时进类型化字段，否则原值进 `extra` 逐字往返（`optional_string` +
//! `restore_unconsumed`；这两个是 `lenient` 中的内部函数）。
//!
//! 范围注意：`TextContent`/`ImageContent`/`AudioContent`/`ResourceLinkContent`/
//! `TextResourceContents`/`BlobResourceContents`/`ContentAnnotations` 等**载荷类型**仍然派生
//! 严格 `Deserialize`，直接反序列化它们时字段类型不符会整体失败。只有经 [`ContentBlock`] 的
//! 宽松分派（`content_block_from_value`，内部调用各载荷类型的 `from_object`）时，不匹配的输入
//! 才会降级到 [`ContentBlock::Other`]；[`ResourceContents`] 同理降级到
//! [`ResourceContents::Other`]。
//!
//! # 与 TS 的抛错路径
//!
//! TS 的 `toLlmContent` 对畸形输入抛 `TypeError`，而包根导出的 [`to_llm_content`] 是冻结契约
//! `-> Vec<LlmContent>`，不能抛。因此实现里并存三条路径（都用同一套分支逻辑，不重复）：
//!
//! - [`to_llm_content`] / [`block_to_llm_content`]：降级（异常 → 占位文本）；
//! - [`try_to_llm_content`] / [`try_block_to_llm_content`]：对已解析的 [`CallToolResult`]
//!   给出 `McpTransportError { name: "TypeError" }`；
//! - [`try_to_llm_content_from_value`] / [`try_block_value_to_llm_content`]：接受**任意** JSON
//!   （TS 的签名就是如此），因此 `content` 非数组、`result` 为 `null`、"键缺失 vs 显式 null"
//!   这些类型化枚举无法表达的差别也能逐字复刻。
//!
//! # 已知偏差
//!
//! - `undefined` 与字段缺失在 TS 里是同一件事（`JSON.stringify` 都省略），Rust 用
//!   `Option<T>` + `skip_serializing_if` 表达。**显式 `null`** 在 TS 里是"存在且为 null"，
//!   在 `Option<T>` 里通常退化成 `None`；只有 [`CallToolResult::structured_content`] 例外
//!   （保留 `Some(Value::Null)`，因为 `toLlmContent` 的 `!== undefined` 判定依赖它）。
//! - 结构体字段顺序是声明顺序，而 TS 保留服务器的键序；往返后的对象键序可能与服务器原序不同。
//!   需要逐字字节相等的场景（stdio/HTTP body）在输出边界走 `kiana_json`。
//! - **必填**字段（`uri`、`name`、`text`、`blob`、`inputSchema`、`capabilities`、`clientInfo`、
//!   `serverInfo`、`progressToken`、`requestId` 等）无法缺席，类型不符时仍会被 `String()` /
//!   空串 / 默认值改写：TS 会原样保留 `{uri: 5}`、`{inputSchema: 5}`、`{capabilities: 5}`。
//!   它们也不能在 `extra` 里再放一份（`serde(flatten)` 会写出重复键）。要逐字保留这类对象，
//!   用兜底变体 [`ResourceContents::Other`] / [`ContentBlock::Other`]（内容块与资源已按"能逐字
//!   表达才类型化"处理）；其余情况是 `docs/wiki/reference/ARCHITECTURE.md` §4.9 冻结字段面的固有局限。
//! - [`ContentBlock`] 的未知/畸形块落在 [`ContentBlock::Other`]，`to_llm_content` 按原始
//!   `Value` 的 `type` 分支（与 TS 的 `switch (block.type)` 一致）。
//! - [`LlmContent`] 的字段是 `String`，无法表达 TS 里 `undefined`/`null`/数字导致的
//!   "键被省略"或"值不是字符串"。`text`、`data` 这类字段一律按 `String()` 转成文本
//!   （缺失 → 空串），因此 `{text: 0}` 得到 `"0"`、`{text: null}` 得到 `""`（TS 是 `null`）。
//!   受影响的只有 `LlmContent` 的输出。
//! - 数字可选字段 [`ProgressNotification::total`] 没有走 `restore_unconsumed`：非数字原值
//!   既进不了类型化字段，也不会留在 `extra`，往返时丢失（与字符串可选字段的处理不一致）。
//!
//! # 在 crate 中的位置
//!
//! 本模块只做数据建模与纯函数转换：不发起 IO，也不持有运行时状态。同 crate 的 `jsonrpc`
//! 提供消息信封与 `JsonRpcId`，`client` 先校验响应形状再调用这里的 `from_value` 得到类型化
//! 视图；`index.rs` 按 TS 的导出面把名字再导出到包根，`lib.rs` 另外提供
//! `crate::protocol::{content, types}` 别名模块（模块表见 `lib.rs` 的 `//!`）。下游
//! `kiana-extensions::builtins` 的 `mcp::tools` 消费 [`CallToolResult`] 与
//! [`to_llm_content`]/[`try_block_to_llm_content`]。
//!
//! # 阅读顺序
//!
//! 1. 版本与能力：[`LATEST_PROTOCOL_VERSION`]、[`SUPPORTED_PROTOCOL_VERSIONS`]、
//!    [`ServerCapabilities`]；
//! 2. 列表类型：[`Tool`]、[`Resource`]、[`ResourceTemplate`] 与各 `List*Result`；
//! 3. 内容块：[`ContentBlock`]、[`ResourceContents`] 的判别与 `Other` 兜底；
//! 4. 转换：[`to_llm_content`]、[`try_to_llm_content`]、[`try_to_llm_content_from_value`]；
//! 5. 宽松反序列化辅助（`lenient` 的 `field`/`optional_string`/`restore_unconsumed`）；
//! 6. `json_serde` 提供 JS 数字的 serde 桥与类型别名，单元测试位于 `tests.rs`。
//!
//! # 宽松反序列化的两阶段实现
//!
//! 每个**手写的宽松** `Deserialize` 实现都先把输入整体读成 `serde_json::Value`，再交给逐字段的
//! `from_value`/`from_object`：这类实现包括 `lenient` 中 `lenient_deserialize!` /
//! `lenient_deserialize_object!` 生成的全部类型，以及手写的 `ResourceContents`、`ContentBlock`、
//! `EmbeddedResourceContent`。`object_of` 负责读成对象并拒绝非对象（两处宏与
//! `EmbeddedResourceContent`），`ResourceContents`/`ContentBlock` 则直接 `Value::deserialize`
//! 后按键或 `type` 分派。这样「某个已知字段类型不对」可以降级为「原值放进 `extra`」
//! （内容块/资源则放进 `Other` 变体）。若改用派生 `Deserialize`，serde 会在第一个不匹配
//! 的字段处整体失败，与 TS 运行期不校验接口的行为不符。`from_value` 返回 `None` 时（例如 [`CallToolResult`] 的 `content` 存在
//! 但不是数组、通知的 `progressToken`/`requestId` 不是合法 id），宏生成的实现统一报
//! `expected an object`。

mod content;
mod elicitation;
mod elicitation_schema;
mod json_serde;
mod lenient;
mod llm;
mod prompts;
mod resources;
mod sampling;
mod session_messages;
mod tasks;
mod tools;
mod utilities;

pub use content::{
    Audience, AudioContent, AudioKind, ContentAnnotations, ContentBlock, EmbeddedResourceContent,
    EmbeddedResourceKind, ImageContent, ImageKind, ResourceLinkContent, ResourceLinkKind,
    TextContent, TextKind,
};
pub use elicitation::{
    ElicitationAction, ElicitationCompleteNotification, ElicitationCreateParams,
    ElicitationCreateResult, FormElicitationParams, UrlElicitationParams,
};
pub use elicitation_schema::{
    ElicitationEnumOption, ElicitationItemKind, ElicitationMultiSelectItems,
    ElicitationNumberProperty, ElicitationProperty, ElicitationPropertyText, ElicitationSchema,
    ElicitationSchemaKind, ElicitationStringFormat,
};
pub use json_serde::{
    JsonObject, SortedJsonObject, deserialize_f64, deserialize_f64_opt, serialize_js_number,
    serialize_js_number_opt,
};
pub use llm::{
    AnnotatedLlmContent, LlmContent, ToLlmContentOptions, block_to_llm_content,
    block_to_llm_content_with_options, to_annotated_llm_content, to_llm_content,
    to_llm_content_with_options, try_block_to_llm_content, try_block_value_to_llm_content,
    try_to_llm_content, try_to_llm_content_from_value,
};
pub use prompts::{
    GetPromptResult, ListPromptsResult, Prompt, PromptArgument, PromptMessage, PromptRole,
};
pub use resources::{
    BlobResourceContents, ListResourceTemplatesResult, ListResourcesResult, ReadResourceResult,
    Resource, ResourceContents, ResourceTemplate, TextResourceContents,
};
pub use sampling::{
    CreateSamplingMessageParams, CreateSamplingMessageResult, SamplingContent,
    SamplingContentBlock, SamplingContext, SamplingMessage, SamplingModelHint,
    SamplingModelPreferences, SamplingToolChoice, SamplingToolMode,
};
pub use session_messages::{
    CancelledNotification, ClientCapabilities, Implementation, InitializeParams, InitializeResult,
    LATEST_PROTOCOL_VERSION, ListChangedCapability, ProgressNotification, ResourcesCapability,
    Root, SUPPORTED_PROTOCOL_VERSIONS, ServerCapabilities, SupportedProtocolVersion,
    is_supported_protocol_version,
};
pub use tasks::{
    CreateTaskResult, ListTasksResult, RelatedTask, ServerTaskCapabilities, ServerTaskRequests,
    ServerToolTasks, Task, TaskParams, TaskStatus,
};
pub use tools::{
    CallToolResult, ListToolsResult, TaskSupport, Tool, ToolAnnotations, ToolExecution,
};
pub use utilities::{
    CompleteParams, CompleteResult, Completion, CompletionArgument, CompletionContext,
    CompletionReference, LoggingLevel, LoggingMessageNotification, ResourceSubscriptionParams,
    ResourceUpdatedNotification, SetLoggingLevelParams,
};

#[cfg(test)]
mod tests;
