#![allow(clippy::result_large_err)]
//! api/bedrock-converse-stream.ts——AWS Bedrock ConverseStream。
//!
//! 不引入 AWS SDK（`docs/wiki/reference/ARCHITECTURE.md` §8 第 6 条）：
//! - `sigv4` 手写 SigV4 签名（sha2 + hmac）；
//! - [`EventStreamDecoder`] 手写 `application/vnd.amazon.eventstream` 分帧；
//! - 凭据链、region 解析与错误映射逐条对照 TS 源。
//!
//! 所有 HTTP 都经过 [`crate::http::HttpClient`]，测试因此可以注入 wiremock。
//!
//! # 这个文件负责什么
//!
//! 这是 `bedrock-converse-stream` 这一个 API 的完整适配器：把 Kiana 内部的
//! [`Message`]/[`Tool`] 转录（一次对话）翻译成 AWS Bedrock ConverseStream 的
//! `POST /model/{modelId}/converse-stream` 请求，再把服务端返回的
//! `application/vnd.amazon.eventstream` 二进制帧还原成 [`AssistantMessageEvent`] 事件流。
//!
//! 上游调用方：
//!
//! - `providers::amazon_bedrock` 通过 [`bedrock_converse_stream_api`] 取得实现了
//!   [`crate::models::ProviderStreams`] 的适配器并挂到 `amazon-bedrock` provider 上；
//! - `compat` 的注册表在启动时调用同一个工厂；
//! - [`crate::bedrock_provider::bedrock_provider_module`] 是静态模块入口，可用
//!   [`set_bedrock_provider_module`] 覆盖工厂返回的实例；
//! - 测试直接调用 [`stream`] 与 [`stream_with_items`]（后者用伪造的流项驱动状态机，
//!   不经过网络）。
//!
//! 下游：本文件只产出事件流（[`crate::event_stream::AssistantMessageEventStream`]），
//! 不负责会话持久化、多轮上下文管理，也不负责跨请求的上层重试编排（`utils::retry` /
//! `utils::provider_retry` 那类，属于上层职责）；单次请求内的 SDK 级重试在本文件实现
//! （见下文“重试与取消”一节）。
//!
//! # 一次请求的完整流程
//!
//! 1. [`stream`] 同步返回一个事件流，并把真正的请求工作丢到后台任务（`spawn_forward`）。
//! 2. `run_stream` 折叠中途 system 消息，按 [`BedrockOptions`] 解析客户端配置，再调用
//!    [`build_command_input`] 生成 ConverseStream 的 JSON 命令输入。
//! 3. `build_http_request` 把它变成 HTTP 请求：URL 里的 `modelId` 做百分号编码，
//!    body 里删掉 `modelId`，然后用 bearer token 或 SigV4 签名。
//! 4. 请求与“首帧预读”一起构成一次尝试（`read_first_event`）；非 2xx、传输失败与
//!    首帧异常会按 SDK 的 StandardRetryStrategy 规则重试。
//! 5. 首帧之后，`run_stream` 循环读取字节块 → [`EventStreamDecoder`] 分帧 →
//!    [`eventstream_message_to_item`] 解码 → [`handle_stream_item`] 更新状态机并推送事件。
//! 6. 正常结束时推送 `done` 事件；任何失败都走 `finish_stream_error`：补齐未关闭的块、
//!    写 `stop_reason`/`error_message`、追加诊断，最后推送 `error` 事件并关闭流。
//!
//! # 核心数据结构
//!
//! - [`BedrockOptions`]：调用方可见的请求选项（region/profile/思考档位/bearer token 等）。
//! - [`BedrockClientConfig`]：从选项与 env 解析出的“客户端构造参数”，决定 URL、鉴权与
//!   凭据来源；解析过程是纯函数，便于单测。
//! - [`BedrockFailure`]：把 TS 运行时可能抛出的服务异常、普通 `Error`、流内裸对象与中止
//!   统一成可匹配的枚举，是错误文本与诊断字段的来源。
//! - [`EventStreamDecoder`]：增量式 AWS event-stream 分帧器（跨 chunk 缓冲、CRC 校验）。
//! - [`DecodedEventStreamItem`]：一条消息的解码结果（正常项 / 跳过 / 服务异常 / 普通错误）。
//! - [`OpenBlock`] / [`OpenBlocks`]：以 `contentBlockIndex` 为键的“正在流式写入的块”表，
//!   记录它在 [`AssistantMessage::content`] 里的下标，以及工具调用参数或重加密思考字节。
//!
//! # 流式状态机的不变量
//!
//! - `contentBlockStart` 只用于 `toolUse`；文本与思考块没有 start 事件，在第一个 delta
//!   到来时隐式创建。
//! - 同一个 `contentBlockIndex` 的 delta 必须落到同一个 content 下标；`contentBlockStop`
//!   用 `shift_remove` 消费，因此重复的 stop 是无操作。
//! - 工具调用参数只在 `contentBlockStop` 时 `finish()` 一次，得到最终参数与可能的
//!   `arguments_error`；流式期间只更新 partial。
//! - 被脱敏（redacted）的思考内容不会进入 `thinking` 正文：正文只放
//!   [`REDACTED_THINKING_PLACEHOLDER`]，原始字节按块累积，在块结束（或流异常结束）时
//!   base64 写入 `thinking_signature`；一旦进入 redacted 状态，后续 `signature` 被忽略。
//! - 每个 partial 事件都携带 output 的克隆。解析器状态（[`ToolCallArgumentsStream`]、
//!   脱敏思考的原始字节）只放在 [`OpenBlocks`] 里；已解析的文本、工具调用 partial 参数
//!   与思考签名仍写回 content 块，并随 partial 克隆出现在对外事件中。
//!
//! # 重试与取消
//!
//! 重试发生在 `run_stream` 的“发送请求 + 首帧预读”阶段。显式 `max_retries` 限制
//! 首次请求后的额外尝试次数，缺省取 `AWS_MAX_ATTEMPTS`（默认含首次共 3 次）。
//! 可重试的是 THROTTLING 与 TRANSIENT 两类。带抖动的退避支持服务端延迟提示、
//! `max_retry_delay_ms` 和取消令牌。
//!
//! 取消令牌（[`StreamOptions::signal`]）触发时，读取返回中止错误，最终 `stop_reason`
//! 置为 `aborted` 并推送 `error` 事件（`reason` 同样是 aborted）。
//!
//! # 失败模式
//!
//! - 配置错误：找不到 region、凭据链无可用凭据 → 请求前失败。
//! - 传输错误：连接失败/超时/读流中断 → `BedrockFailure::Named("Error", ...)`。只有
//!   发送阶段（`client.execute`）的传输失败会进入重试循环；首帧预读阶段的传输错误会被
//!   补成 `status=200` 的 Named Error，因此不再重试；首帧之后的读流中断直接失败、不重试。
//! - 协议错误：event-stream 长度/CRC/头类型非法 → 立即失败（解码器不尝试重新同步）。
//! - 服务错误：非 2xx（REST JSON 错误体）或流内 modeled 异常 → 保留 status/requestId，
//!   文本按 TS 的 `formatBedrockError` 规则拼接。
//! - 流提前结束：没有 `messageStop`（`stop_reason` 仍是 `pending`）→ 以错误结束。
//!
//! # 阅读顺序
//!
//! 1. [`BedrockOptions`] 与 [`resolve_client_config`]：先看输入如何变成客户端配置。
//! 2. [`build_command_input`] → [`convert_messages`] / [`convert_tool_config`]：请求体。
//! 3. `build_http_request` → [`sign_sigv4`]：URL/头/签名。
//! 4. `run_stream` → `read_first_event` → [`handle_stream_item`]：流式主循环与状态机。
//! 5. [`format_bedrock_error`] / [`append_bedrock_failure_diagnostic`]：失败收尾。
//! 6. 凭据链（`resolve_bedrock_credentials` 及其下级函数）：仅在需要理解 AWS 认证时读。

mod client_config;
mod credentials;
mod event_stream;
mod failure;
mod http;
mod metadata_credentials;
mod model;
mod options;
mod profile;
mod provider;
mod request;
mod retry;
mod signature;
mod stream_items;
mod streaming;
mod sts;
mod transcript;

pub use client_config::{
    BedrockClientConfig, BedrockCredentials, BedrockUserAgent, bedrock_user_agent,
    get_configured_bedrock_credentials, get_configured_bedrock_region,
    get_standard_bedrock_endpoint_region, resolve_client_config,
    should_use_explicit_bedrock_endpoint,
};
pub use event_stream::{
    DESERIALIZATION_ERROR_HINT, DecodedEventStreamItem, EventStreamDecoder, EventStreamMessage,
    eventstream_message_to_item,
};
pub use failure::{
    BedrockErrorMetadata, BedrockFailure, append_bedrock_failure_diagnostic, format_bedrock_error,
    normalize_diagnostic_value,
};
pub use http::{is_reserved_header, merge_custom_headers};
pub use model::{
    THINKING_BINDING_CONTROLS_BETA, build_additional_model_request_fields,
    get_model_match_candidates, is_anthropic_claude_model, is_gov_cloud_bedrock_target,
    map_thinking_level_to_effort, resolve_cache_retention, supports_adaptive_thinking,
    supports_native_xhigh_effort, supports_prompt_caching, supports_thinking_block_binding,
    supports_thinking_signature,
};
pub use options::{
    BedrockOptions, BedrockThinkingDisplay, THINKING_DISPLAY_OMITTED, THINKING_DISPLAY_SUMMARIZED,
    bedrock_options_from_stream_options,
};
pub use provider::{bedrock_converse_stream_api, set_bedrock_provider_module, stream_simple};
pub use request::{build_command_input, convert_tool_config};
pub use signature::{SigV4Request, amz_date_now, sign_sigv4};
pub use stream_items::{
    OpenBlock, OpenBlocks, REDACTED_THINKING_PLACEHOLDER, handle_stream_item, map_stop_reason,
};
pub use streaming::{stream, stream_with_items};
pub use transcript::{
    EMPTY_TEXT_PLACEHOLDER, build_system_prompt, convert_messages, sanitize_bedrock_document,
};

#[cfg(doc)]
use crate::types::{AssistantMessage, AssistantMessageEvent, Message, StreamOptions, Tool};
#[cfg(doc)]
use crate::utils::streaming_json::ToolCallArgumentsStream;

// 单元测试：用固定的 golden fixture 锁定 SigV4 签名与 Smithy 帧解码，并覆盖 CRC 拒绝、
// 增量分帧、异常/错误消息映射与保留头判定。fixture 来源见
// tests/fixtures/api-other/bedrock_golden.json。
#[cfg(test)]
mod tests;
