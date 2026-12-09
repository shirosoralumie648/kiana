//! MCP task handles, status, retention parameters, and related-task metadata.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Extensions carried by requests and results originating from an existing task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelatedTask {
    pub task_id: String,
}

impl RelatedTask {
    /// Metadata key defined by the MCP tasks specification.
    pub const META_KEY: &'static str = "io.modelcontextprotocol/related-task";

    /// Extract related-task metadata from an optional `_meta` map.
    pub fn from_meta(meta: Option<&Map<String, Value>>) -> Option<Self> {
        serde_json::from_value(meta?.get(Self::META_KEY)?.clone()).ok()
    }

    /// Insert this related-task reference into a `_meta` map.
    pub fn insert_into_meta(&self, meta: &mut Map<String, Value>) {
        if let Ok(value) = serde_json::to_value(self) {
            meta.insert(Self::META_KEY.to_owned(), value);
        }
    }
}

/// Server-advertised task capabilities. Presence of an object enables its operation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ServerTaskCapabilities {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub list: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requests: Option<ServerTaskRequests>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Server request families that accept task augmentation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ServerTaskRequests {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<ServerToolTasks>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Server tool operations that accept task augmentation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ServerToolTasks {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ServerTaskCapabilities {
    pub fn supports_tools_call(&self) -> bool {
        self.requests
            .as_ref()
            .and_then(|requests| requests.tools.as_ref())
            .is_some_and(|tools| tools.call.is_some())
    }
}

/// Requested retention for a task-augmented request in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TaskParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttl: Option<u64>,
}

/// Execution state of a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Working,
    InputRequired,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

/// Task state. Used for `tasks/get`, `tasks/cancel`, and `notifications/tasks/status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub task_id: String,
    pub status: TaskStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_message: Option<String>,
    pub created_at: String,
    pub last_updated_at: String,
    /// Actual retention in milliseconds. `None` serializes as unlimited (`null`).
    pub ttl: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poll_interval: Option<u64>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Initial acknowledgment for a task-augmented request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateTaskResult {
    pub task: Task,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A page of tasks visible to the client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListTasksResult {
    pub tasks: Vec<Task>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(rename = "_meta", skip_serializing_if = "Option::is_none")]
    pub meta: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
