use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kiana_headless_protocol::jsonl::serialize_json_line;
use serde_json::{Map, Value};
use tokio::process::Command;

use crate::process::{ChildProcess, Transport};
use crate::{ControlRequestPayload, PermissionHandler, Query, SdkError};

/// 启动 Kiana 子进程时使用的选项。
pub struct KianaOptions {
    pub executable: PathBuf,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub model: Option<String>,
    pub json_schema: Option<Value>,
    pub extra_args: Vec<String>,
    pub permission_handler: Option<Arc<dyn PermissionHandler>>,
}

impl Default for KianaOptions {
    fn default() -> Self {
        Self {
            executable: PathBuf::from("kiana"),
            cwd: None,
            env: Vec::new(),
            model: None,
            json_schema: None,
            extra_args: Vec::new(),
            permission_handler: None,
        }
    }
}

/// 启动 Kiana 会话的入口。
pub struct KianaClient;

impl KianaClient {
    /// 启动一个通过标准输入输出交换 JSONL 消息的子进程。
    pub async fn connect(options: KianaOptions) -> Result<KianaSession, SdkError> {
        let mut command = Command::new(options.executable);
        command.args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
        ]);
        if let Some(cwd) = options.cwd {
            command.current_dir(cwd);
        }
        command.envs(options.env);
        if let Some(model) = options.model {
            command.args(["--model", &model]);
        }
        if let Some(schema) = options.json_schema {
            let schema = kiana_json::js_object::stringify(&kiana_json::normalize_numbers(schema));
            command.args(["--json-schema", &schema]);
        }
        if options.permission_handler.is_some() {
            command.args(["--permission-prompt-tool", "stdio"]);
        }
        command.args(options.extra_args);
        let (process, transport) = ChildProcess::spawn(command, options.permission_handler)?;
        Ok(KianaSession { transport, process })
    }
}

/// 一个可运行多轮查询的 Kiana 子进程会话。
pub struct KianaSession {
    transport: Transport,
    process: ChildProcess,
}

impl fmt::Debug for KianaSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KianaSession")
            .finish_non_exhaustive()
    }
}

impl KianaSession {
    /// 发送一轮用户消息。上一轮的结果到达后即可开始下一轮。
    pub async fn query(&self, prompt: impl Into<String>) -> Result<Query, SdkError> {
        let mut text = Map::new();
        text.insert("type".into(), "text".into());
        text.insert("text".into(), prompt.into().into());
        let mut message = Map::new();
        message.insert("role".into(), "user".into());
        message.insert("content".into(), Value::Array(vec![Value::Object(text)]));
        let mut envelope = Map::new();
        envelope.insert("type".into(), "user".into());
        envelope.insert("message".into(), Value::Object(message));
        self.transport
            .query(serialize_json_line(&Value::Object(envelope)))
            .await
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
    /// 子进程有五秒自行退出。Unix 上随后发送 SIGTERM，再等两秒后强制终止。
    pub async fn close(self) -> Result<(), SdkError> {
        self.close_with_timeouts(Duration::from_secs(5), Duration::from_secs(2))
            .await
    }

    pub(crate) async fn close_with_timeouts(
        mut self,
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
            Err(SdkError::Closed) => Ok(()),
            result => result,
        }
    }
}

impl Drop for KianaSession {
    fn drop(&mut self) {
        self.process.kill();
    }
}
