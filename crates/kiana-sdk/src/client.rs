//! Client entry points for one-shot prompts and persistent child-process sessions.

use std::fmt;
use std::time::Duration;

use kiana_protocol::control::{HostToolDefinition, InitializeRequest, InitializeResponse};
use kiana_protocol::event::SystemInitMetadata;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::watch;

use crate::input::{InputBlock, QueryInput, QueryOptions};
use crate::process::{ChildProcess, ControlResult, Transport};
use crate::testing::{MockTransport, ReplayTransport};
use crate::tools::ToolDefinition;
use crate::turn::TurnSummary;
use crate::{
    ControlRequestPayload, KianaOptions, Query, ResultObject, ResultObjectExt, SdkError,
    SessionMode,
};

const NO_HEADER_PROBE_WINDOW: Duration = Duration::from_millis(50);

/// Kiana 子进程的诊断信息。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionDiagnostics {
    /// 子进程标准错误最多保留末尾 64 KiB 的字节，再解码为文本。截断时附带标记。
    pub stderr: String,
}

/// 一次提示的完整答复、协议结果和子进程诊断。
#[derive(Debug, Clone, PartialEq)]
pub struct PromptResult {
    /// 协议给出的最终答复。最终答复为空时，使用本轮收到的文本增量。
    pub text: String,
    /// 本轮协议结果，含成功状态、会话 ID、用量和结构化输出等元数据。
    pub result: ResultObject,
    /// 获取本结果时的会话诊断。
    pub diagnostics: SessionDiagnostics,
}

/// 一次结构化输出查询的强类型反序列化结果、原始协议结果与诊断。
#[derive(Debug, Clone, PartialEq)]
pub struct StructuredPromptResult<T> {
    /// 按目标类型 `T` 解析得到的结构化数据。
    pub data: T,
    /// 最终答复文本（可能为空或与结构化数据对应）。
    pub text: String,
    /// 完整协议结果对象。
    pub result: ResultObject,
    /// 获取本结果时的会话诊断。
    pub diagnostics: SessionDiagnostics,
}

/// 启动 Kiana 会话的入口。
pub struct KianaClient;

impl KianaClient {
    /// 校验选项、启动 Kiana 子进程并在连接期完成启动就绪/协议握手检查。
    ///
    /// 启动期若发生二进制缺失、配置冲突、鉴权失败或早期崩溃，本方法会立即返回对应
    /// [`SdkError`] 并透出 `stderr` 诊断，不再延迟到首次 `prompt()`。
    pub async fn connect(options: KianaOptions) -> Result<KianaSession, SdkError> {
        options.validate()?;
        let graceful = options.graceful_shutdown_timeout;
        let termination = options.termination_timeout;
        let startup_timeout = options.startup_timeout;
        let initialize = options.initialize.clone();
        let expect_startup_header = !matches!(options.session, Some(SessionMode::NoSession));
        let registered_tools = options
            .custom_tools
            .iter()
            .map(|tool| tool.definition.clone())
            .collect();
        let spec = options.into_launch_spec(true);
        let (process, transport, startup_rx) = ChildProcess::spawn(spec, graceful, termination)?;
        KianaSession::finish_connect(
            process,
            transport,
            startup_rx,
            initialize,
            expect_startup_header,
            startup_timeout,
            graceful,
            termination,
            registered_tools,
        )
        .await
    }

    /// 绑定一组默认选项，方便在多次连接或一次性调用之间复用配置。
    pub fn with_options(options: KianaOptions) -> ConfiguredKianaClient {
        ConfiguredKianaClient { options }
    }

    /// 使用内存级 [`MockTransport`] 启动确定性离线会话。
    pub async fn connect_mock(mock: MockTransport) -> Result<KianaSession, SdkError> {
        mock.connect().await
    }

    /// 使用 JSONL 轨迹 [`ReplayTransport`] 启动确定性离线回放会话。
    pub async fn replay(replay: ReplayTransport) -> Result<KianaSession, SdkError> {
        replay.connect().await
    }

    /// 启动会话，获取一轮完整答复，并在返回前关闭会话。
    /// 返回的诊断包含关停期间写入标准错误的内容。
    pub async fn prompt(
        options: KianaOptions,
        prompt: impl Into<QueryInput>,
    ) -> Result<PromptResult, SdkError> {
        let session = Self::connect(options).await?;
        let answer = session.prompt(prompt).await;
        let diagnostics = session.close_with_diagnostics().await;
        match answer {
            Ok(answer) => Ok(PromptResult {
                diagnostics: diagnostics?,
                ..answer
            }),
            Err(SdkError::Closed) => {
                diagnostics?;
                Err(SdkError::Closed)
            }
            Err(error) => Err(error),
        }
    }

    /// 启动会话，按指定 JSON Schema 获取一轮强类型结构化输出，并在返回前优雅关闭会话。
    ///
    /// 当本轮结果返回错误状态时，自动映射为语义化 [`SdkError`]，不会静默吞错。
    pub async fn prompt_structured<T: DeserializeOwned>(
        mut options: KianaOptions,
        prompt: impl Into<QueryInput>,
        schema: Option<Value>,
    ) -> Result<StructuredPromptResult<T>, SdkError> {
        if let Some(schema) = &schema
            && options.json_schema.is_none()
        {
            options.json_schema = Some(schema.clone());
        }
        let session = Self::connect(options).await?;
        let answer = session.prompt_structured(prompt, schema).await;
        let diagnostics = session.close_with_diagnostics().await;
        match answer {
            Ok(answer) => Ok(StructuredPromptResult {
                diagnostics: diagnostics?,
                ..answer
            }),
            Err(SdkError::Closed) => {
                diagnostics?;
                Err(SdkError::Closed)
            }
            Err(error) => Err(error),
        }
    }

    /// 恢复当前项目中指定 ID 的会话，或打开指定路径的会话文件。
    pub async fn resume(
        mut options: KianaOptions,
        session: impl Into<String>,
    ) -> Result<KianaSession, SdkError> {
        options.session = Some(SessionMode::Resume(session.into()));
        Self::connect(options).await
    }

    /// 从指定会话文件或 ID 分叉并启动新会话。
    pub async fn fork(
        mut options: KianaOptions,
        session: impl Into<String>,
    ) -> Result<KianaSession, SdkError> {
        options.session = Some(SessionMode::Fork(session.into()));
        Self::connect(options).await
    }
}

/// 持有共享默认 [`KianaOptions`] 的便捷客户端句柄。
#[derive(Debug, Clone)]
pub struct ConfiguredKianaClient {
    options: KianaOptions,
}

impl ConfiguredKianaClient {
    /// Returns the defaults shared by this client’s prompt and connection methods.
    pub fn options(&self) -> &KianaOptions {
        &self.options
    }

    /// Starts a session with this client’s default options.
    pub async fn connect(&self) -> Result<KianaSession, SdkError> {
        KianaClient::connect(self.options.clone()).await
    }

    /// Runs one prompt with the shared defaults and closes the child process.
    pub async fn prompt(&self, prompt: impl Into<QueryInput>) -> Result<PromptResult, SdkError> {
        KianaClient::prompt(self.options.clone(), prompt).await
    }

    /// Runs one prompt and decodes its structured result into the requested type.
    pub async fn prompt_structured<T: DeserializeOwned>(
        &self,
        prompt: impl Into<QueryInput>,
        schema: Option<Value>,
    ) -> Result<StructuredPromptResult<T>, SdkError> {
        KianaClient::prompt_structured(self.options.clone(), prompt, schema).await
    }
}

/// 一个可运行多轮查询的 Kiana 子进程（或虚拟测试传输）会话。
pub struct KianaSession {
    transport: Transport,
    process: ChildProcess,
    graceful_shutdown_timeout: Duration,
    termination_timeout: Duration,
    registered_tools: Vec<ToolDefinition>,
}

impl fmt::Debug for KianaSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KianaSession")
            .field("session_id", &self.session_id())
            .field("registered_tool_count", &self.registered_tools.len())
            .finish_non_exhaustive()
    }
}

impl KianaSession {
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn finish_connect(
        process: ChildProcess,
        transport: Transport,
        mut startup_rx: watch::Receiver<Option<ControlResult>>,
        mut initialize: Option<InitializeRequest>,
        expect_startup_header: bool,
        startup_timeout: Duration,
        graceful_shutdown_timeout: Duration,
        termination_timeout: Duration,
        registered_tools: Vec<ToolDefinition>,
    ) -> Result<Self, SdkError> {
        let session = Self {
            transport,
            process,
            graceful_shutdown_timeout,
            termination_timeout,
            registered_tools,
        };
        if !session.registered_tools.is_empty() {
            let request = initialize.get_or_insert_with(InitializeRequest::default);
            for definition in &session.registered_tools {
                request
                    .host_tools
                    .retain(|tool| tool.name != definition.name);
                request.host_tools.push(HostToolDefinition {
                    name: definition.name.clone(),
                    description: definition.description.clone(),
                    input_schema: definition.input_schema.clone(),
                });
            }
        }
        if let Some(init_req) = initialize {
            let pending = session
                .transport
                .request(ControlRequestPayload::Initialize(init_req))?;
            let response = tokio::time::timeout(startup_timeout, pending.wait_value())
                .await
                .map_err(|_| SdkError::Timeout)??;
            if let Some(value) = response {
                let parsed: InitializeResponse =
                    serde_json::from_value(value).map_err(|error| {
                        SdkError::Protocol(format!("Invalid initialize response payload: {error}"))
                    })?;
                session.transport.record_initialize_response(parsed);
            }
            return Ok(session);
        }

        if expect_startup_header {
            let status =
                tokio::time::timeout(startup_timeout, startup_rx.wait_for(Option::is_some))
                    .await
                    .map_err(|_| SdkError::Timeout)?
                    .map_err(|_| SdkError::Closed)?;
            if let Some(Err(error)) = status.as_ref() {
                return Err(error.duplicate());
            }
        } else {
            let probe = startup_timeout.min(NO_HEADER_PROBE_WINDOW);
            if let Ok(Ok(status)) =
                tokio::time::timeout(probe, startup_rx.wait_for(Option::is_some)).await
                && let Some(Err(error)) = status.as_ref()
            {
                return Err(error.duplicate());
            }
        }
        Ok(session)
    }

    /// 直接查询当前会话的 ID（从启动 `session` 头、`system_init` 或结果帧自动捕获）。
    pub fn session_id(&self) -> Option<String> {
        self.transport.meta_snapshot().session_id
    }

    /// 获取最近一次收到的 `system_init` 元数据（如有）。
    pub fn system_init(&self) -> Option<SystemInitMetadata> {
        self.transport.meta_snapshot().system_init
    }

    /// 获取连接期 `initialize` 握手协商结果（如有）。
    pub fn initialize_response(&self) -> Option<InitializeResponse> {
        self.transport.meta_snapshot().initialize_response
    }

    /// 返回当前会话已注册的宿主自定义工具定义列表。
    pub fn registered_tools(&self) -> &[ToolDefinition] {
        &self.registered_tools
    }

    /// 发送一轮纯文本或多模态用户消息。上一轮的结果到达后即可开始下一轮。
    pub async fn query(&self, prompt: impl Into<QueryInput>) -> Result<Query, SdkError> {
        self.query_with_options(prompt, QueryOptions::default())
            .await
    }

    /// 发送一轮多模态输入块（文本、图片与本地附件）。
    pub async fn query_blocks(&self, blocks: Vec<InputBlock>) -> Result<Query, SdkError> {
        self.query_with_options(QueryInput::blocks(blocks), QueryOptions::default())
            .await
    }

    /// 发送一轮携带按轮选项（`query_id`、按轮 `json_schema` 或 `CancellationToken`）的查询。
    pub async fn query_with_options(
        &self,
        input: impl Into<QueryInput>,
        options: QueryOptions,
    ) -> Result<Query, SdkError> {
        let line = input.into().to_json_line(&options).await?;
        self.transport.query(line, options.cancel).await
    }

    /// 在当前会话中获取一轮完整答复，保留会话供后续查询使用。
    pub async fn prompt(&self, prompt: impl Into<QueryInput>) -> Result<PromptResult, SdkError> {
        let mut streamed = String::new();
        let result = self
            .query(prompt)
            .await?
            .collect_text(|delta| streamed.push_str(delta))
            .await?;
        let text = if result.result.is_empty() {
            streamed
        } else {
            result.result.clone()
        };
        Ok(PromptResult {
            text,
            result,
            diagnostics: self.diagnostics(),
        })
    }

    /// 在当前会话中发送多模态输入块并获取一轮完整答复。
    pub async fn prompt_blocks(&self, blocks: Vec<InputBlock>) -> Result<PromptResult, SdkError> {
        self.prompt(QueryInput::blocks(blocks)).await
    }

    /// 在当前会话中发起一轮结构化查询，自动检查错误结果并反序列化为泛型类型 `T`。
    pub async fn prompt_structured<T: DeserializeOwned>(
        &self,
        input: impl Into<QueryInput>,
        schema: Option<Value>,
    ) -> Result<StructuredPromptResult<T>, SdkError> {
        let mut options = QueryOptions::new();
        if let Some(schema) = schema {
            options = options.json_schema(schema);
        }
        let mut streamed = String::new();
        let result = self
            .query_with_options(input, options)
            .await?
            .collect_text(|delta| streamed.push_str(delta))
            .await?
            .into_ok()?;
        let data = result.require_structured_output::<T>()?;
        let text = if result.result.is_empty() {
            streamed
        } else {
            result.result.clone()
        };
        Ok(StructuredPromptResult {
            data,
            text,
            result,
            diagnostics: self.diagnostics(),
        })
    }

    /// 运行一轮查询并返回聚合后的文本、思考、Bash 输出、工具调用与审批事件摘要。
    pub async fn run_turn(&self, input: impl Into<QueryInput>) -> Result<TurnSummary, SdkError> {
        self.query(input).await?.collect_turn().await
    }

    /// 读取当前捕获的诊断。需要关停后的快照时，可使用 [`Self::close_with_diagnostics`]。
    pub fn diagnostics(&self) -> SessionDiagnostics {
        SessionDiagnostics {
            stderr: self.process.stderr_tail(),
        }
    }

    /// 中断当前查询并等待子进程确认。
    pub async fn interrupt(&self) -> Result<(), SdkError> {
        self.transport
            .request(ControlRequestPayload::Interrupt)?
            .wait()
            .await
    }

    /// 请求结束会话并等待子进程回收。
    ///
    /// 默认等待五秒自行退出。Unix 上随后发送 SIGTERM，再等两秒后强制终止。
    /// 可通过 [`KianaOptions`] 配置两个等待时长。
    pub async fn close(mut self) -> Result<(), SdkError> {
        self.finish_close(self.graceful_shutdown_timeout, self.termination_timeout)
            .await
    }

    /// 关闭会话并返回关停完成时捕获的诊断，包括成功退出时的标准错误。
    pub async fn close_with_diagnostics(mut self) -> Result<SessionDiagnostics, SdkError> {
        self.finish_close(self.graceful_shutdown_timeout, self.termination_timeout)
            .await?;
        Ok(self.diagnostics())
    }

    /// 关闭会话，为此次关停指定优雅退出和终止阶段的等待时间。
    pub async fn close_with_timeouts(
        mut self,
        graceful: Duration,
        termination: Duration,
    ) -> Result<(), SdkError> {
        self.finish_close(graceful, termination).await
    }

    async fn finish_close(
        &mut self,
        graceful: Duration,
        termination: Duration,
    ) -> Result<(), SdkError> {
        let response = self.transport.request(ControlRequestPayload::EndSession);
        self.process.close(graceful, termination).await?;
        let acknowledgement = match response {
            Ok(response) => response.wait().await,
            Err(error) => Err(error),
        };
        match acknowledgement {
            Err(SdkError::Closed) => {
                let mut detail = String::from("Kiana exited before acknowledging end_session");
                let stderr = self.process.stderr_tail();
                if !stderr.is_empty() {
                    detail.push_str(". Stderr: ");
                    detail.push_str(&stderr);
                }
                Err(SdkError::Protocol(detail))
            }
            result => result,
        }
    }
}

impl Drop for KianaSession {
    fn drop(&mut self) {
        self.transport.shutdown();
        self.process
            .begin_shutdown(self.graceful_shutdown_timeout, self.termination_timeout);
    }
}
