//! Type-checked client operations for modern MCP features.

use std::future::Future;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::auth_provider::McpTransportError;
use crate::jsonrpc::{JsonRpcErrorCodes, McpError};
use crate::protocol_types::{
    CallToolResult, CompleteParams, CompleteResult, CreateTaskResult, ListTasksResult,
    LoggingLevel, ResourceSubscriptionParams, SetLoggingLevelParams, Task, TaskParams, TaskSupport,
    Tool,
};

use super::{McpClient, McpRequestOptions};
use crate::client::validation::validate_call_tool_result;

impl McpClient {
    /// Subscribe to update notifications for a resource URI.
    pub fn subscribe_resource(
        &self,
        uri: &str,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<(), McpTransportError>> + Send + use<> {
        let request = self.typed_request::<Map<String, Value>>(
            "resources/subscribe",
            Some(json!(ResourceSubscriptionParams { uri: uri.into() })),
            options,
        );
        async move { request.await.map(drop) }
    }

    /// Stop receiving update notifications for a resource URI.
    pub fn unsubscribe_resource(
        &self,
        uri: &str,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<(), McpTransportError>> + Send + use<> {
        let request = self.typed_request::<Map<String, Value>>(
            "resources/unsubscribe",
            Some(json!(ResourceSubscriptionParams { uri: uri.into() })),
            options,
        );
        async move { request.await.map(drop) }
    }

    /// Set the minimum severity of messages sent by the server.
    pub fn set_logging_level(
        &self,
        level: LoggingLevel,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<(), McpTransportError>> + Send + use<> {
        let request = self.typed_request::<Map<String, Value>>(
            "logging/setLevel",
            Some(json!(SetLoggingLevelParams { level })),
            options,
        );
        async move { request.await.map(drop) }
    }

    /// Ask the server to complete an argument of a prompt or resource template.
    pub fn complete(
        &self,
        params: &CompleteParams,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<CompleteResult, McpTransportError>> + Send + use<> {
        self.typed_request("completion/complete", Some(json!(params)), options)
    }

    /// Start a long-running tool call. The server and tool must advertise task support.
    pub fn call_tool_as_task(
        &self,
        tool: &Tool,
        arguments: Option<Map<String, Value>>,
        task: TaskParams,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<CreateTaskResult, McpTransportError>> + Send + use<> {
        let mut params = Map::new();
        params.insert("name".to_owned(), Value::String(tool.name.clone()));
        if let Some(arguments) = arguments {
            params.insert("arguments".to_owned(), Value::Object(arguments));
        }
        params.insert("task".to_owned(), json!(task));
        let support = tool
            .execution
            .as_ref()
            .and_then(|execution| execution.task_support);
        let allowed = matches!(support, Some(TaskSupport::Required | TaskSupport::Optional))
            && self
                .server_capabilities()
                .and_then(|capabilities| capabilities.task_capabilities())
                .is_some_and(|capabilities| capabilities.supports_tools_call());
        let request =
            allowed.then(|| self.typed_request("tools/call", Some(Value::Object(params)), options));
        async move {
            match request {
                Some(request) => request.await,
                None => Err(McpError::new(
                    JsonRpcErrorCodes::METHOD_NOT_FOUND,
                    "MCP server and tool must advertise task-augmented tools/call",
                )
                .into()),
            }
        }
    }

    /// Poll a task for its latest status.
    pub fn get_task(
        &self,
        task_id: &str,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<Task, McpTransportError>> + Send + use<> {
        self.typed_request("tasks/get", Some(json!({ "taskId": task_id })), options)
    }

    /// Retrieve the underlying request's result. The server may wait for the task to finish.
    pub fn get_task_result(
        &self,
        task_id: &str,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<Value, McpTransportError>> + Send + use<> {
        self.request("tasks/result", Some(json!({ "taskId": task_id })), options)
    }

    /// Retrieve and validate the result of a task created by `tools/call`.
    pub fn get_tool_task_result(
        &self,
        task_id: &str,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<CallToolResult, McpTransportError>> + Send + use<> {
        let request = self.get_task_result(task_id, options);
        async move { validate_call_tool_result(&request.await?) }
    }

    /// List tasks visible to the client. Pass the returned cursor to fetch the next page.
    pub fn list_tasks(
        &self,
        cursor: Option<&str>,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<ListTasksResult, McpTransportError>> + Send + use<> {
        let request = self.typed_request::<ListTasksResult>(
            "tasks/list",
            cursor.map(|cursor| json!({ "cursor": cursor })),
            options,
        );
        async move {
            let mut result = request.await?;
            result.next_cursor = result.next_cursor.filter(|cursor| !cursor.is_empty());
            Ok(result)
        }
    }

    /// Ask the server to cancel a task and return its new status.
    pub fn cancel_task(
        &self,
        task_id: &str,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<Task, McpTransportError>> + Send + use<> {
        self.typed_request("tasks/cancel", Some(json!({ "taskId": task_id })), options)
    }

    /// Let the server know that it should refresh its view of the client's roots.
    pub async fn notify_roots_list_changed(&self) -> Result<(), McpTransportError> {
        self.notify("notifications/roots/list_changed", None).await
    }

    fn typed_request<T: DeserializeOwned>(
        &self,
        method: &'static str,
        params: Option<Value>,
        options: &McpRequestOptions,
    ) -> impl Future<Output = Result<T, McpTransportError>> + Send + use<T> {
        let request = self.request(method, params, options);
        async move {
            serde_json::from_value(request.await?).map_err(|error| {
                McpError::new(
                    JsonRpcErrorCodes::INVALID_REQUEST,
                    format!("Invalid MCP {method} result: {error}"),
                )
                .into()
            })
        }
    }
}
