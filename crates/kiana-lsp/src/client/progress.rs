//! Tracks LSP work-progress notifications and dynamic registrations.

use std::sync::Mutex;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_PROGRESS_TOKENS: usize = 128;

/// Numeric or string completion token assigned to server work.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ProgressToken {
    /// 数字形式的进度令牌。
    Number(i64),
    /// 字符串形式的进度令牌。
    String(String),
}

impl ProgressToken {
    fn parse(value: &Value) -> Option<Self> {
        match value {
            Value::String(token) => Some(Self::String(token.clone())),
            Value::Number(token) => token.as_i64().map(Self::Number),
            _ => None,
        }
    }
}

/// The current status and presentation details for one server work item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkDoneProgress {
    /// 这条工作进度的令牌，与服务器的 create 通知对应。
    pub token: ProgressToken,
    /// 进度条标题。
    pub title: String,
    /// 当前进度的补充说明；没给时为 `None`。
    pub message: Option<String>,
    /// 完成百分比（0-100）；服务器没给时为 `None`。
    pub percentage: Option<u8>,
    /// 这个工作项是否可取消。
    pub cancellable: bool,
}

#[derive(Default)]
pub(crate) struct ProgressTracker(Mutex<IndexMap<ProgressToken, Option<WorkDoneProgress>>>);

impl ProgressTracker {
    pub(crate) fn snapshot(&self) -> Vec<WorkDoneProgress> {
        crate::lock_unpoisoned(&self.0)
            .values()
            .flatten()
            .cloned()
            .collect()
    }

    pub(super) fn create(&self, token: &Value) -> bool {
        let Some(token) = ProgressToken::parse(token) else {
            return false;
        };
        let mut entries = crate::lock_unpoisoned(&self.0);
        if entries.len() >= MAX_PROGRESS_TOKENS || entries.contains_key(&token) {
            return false;
        }
        entries.insert(token, None);
        true
    }

    pub(super) fn update(&self, params: &Value) {
        let Some(token) = ProgressToken::parse(&params["token"]) else {
            return;
        };
        let value = &params["value"];
        let percentage = || {
            value["percentage"]
                .as_u64()
                .filter(|&p| p <= 100)
                .map(|p| p as u8)
        };
        let message = || value["message"].as_str().map(str::to_owned);
        let cancellable = value["cancellable"].as_bool();
        let mut entries = crate::lock_unpoisoned(&self.0);
        match value["kind"].as_str() {
            Some("begin") => {
                if let Some(title) = value["title"].as_str()
                    && (entries.contains_key(&token) || entries.len() < MAX_PROGRESS_TOKENS)
                {
                    entries.insert(
                        token.clone(),
                        Some(WorkDoneProgress {
                            token,
                            title: title.to_owned(),
                            message: message(),
                            percentage: percentage(),
                            cancellable: cancellable.unwrap_or(false),
                        }),
                    );
                }
            }
            Some("report") => {
                if let Some(Some(progress)) = entries.get_mut(&token) {
                    progress.percentage = percentage().or(progress.percentage);
                    if let Some(message) = message() {
                        progress.message = Some(message);
                    }
                    progress.cancellable = cancellable.unwrap_or(progress.cancellable);
                }
            }
            Some("end") => {
                entries.shift_remove(&token);
            }
            _ => {}
        }
    }
}

#[derive(Default)]
pub(super) struct Registrations(Mutex<IndexMap<String, (String, Value)>>);

impl Registrations {
    pub(super) fn options(&self, method: &str) -> Vec<Value> {
        crate::lock_unpoisoned(&self.0)
            .values()
            .filter(|(registered, _)| registered == method)
            .map(|(_, options)| options.clone())
            .collect()
    }

    pub(super) fn register(&self, params: &Value) {
        let Some(registrations) = params["registrations"].as_array() else {
            return;
        };
        let mut entries = crate::lock_unpoisoned(&self.0);
        for registration in registrations {
            if let (Some(id), Some(method)) =
                (registration["id"].as_str(), registration["method"].as_str())
            {
                entries.insert(
                    id.to_owned(),
                    (method.to_owned(), registration["registerOptions"].clone()),
                );
            }
        }
    }

    pub(super) fn unregister(&self, params: &Value) {
        // LSP specifies the misspelled key; accept its corrected spelling as well.
        let Some(registrations) = params
            .get("unregisterations")
            .or_else(|| params.get("unregistrations"))
            .and_then(Value::as_array)
        else {
            return;
        };
        let mut entries = crate::lock_unpoisoned(&self.0);
        for registration in registrations {
            if let Some(id) = registration["id"].as_str()
                && entries
                    .get(id)
                    .is_some_and(|(method, _)| registration["method"] == method.as_str())
            {
                entries.shift_remove(id);
            }
        }
    }
}
