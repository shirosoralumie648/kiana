//! Decodes diagnostics and retains per-document reports from the language server.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{FileChangeKind, LspClient};
use crate::LspError;
use crate::normalize::{Location, Range};

const METHOD: &str = "textDocument/diagnostic";
const WAIT_METHOD: &str = "wait for stable document diagnostics";

/// Language Server Protocol priority levels for diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub enum DiagnosticSeverity {
    /// 诊断严重度最高：编译或语法错误。
    #[default]
    Error = 1,
    /// 警告级诊断，不阻断运行。
    Warning = 2,
    /// 信息级诊断，仅作提示。
    Information = 3,
    /// 最轻的提示级诊断，通常是可选的改进建议。
    Hint = 4,
}

impl TryFrom<u8> for DiagnosticSeverity {
    type Error = &'static str;

    fn try_from(value: u8) -> Result<Self, &'static str> {
        match value {
            1 => Ok(Self::Error),
            2 => Ok(Self::Warning),
            3 => Ok(Self::Information),
            4 => Ok(Self::Hint),
            _ => Err("invalid diagnostic severity"),
        }
    }
}

impl From<DiagnosticSeverity> for u8 {
    fn from(severity: DiagnosticSeverity) -> Self {
        severity as Self
    }
}

/// The server's numeric or string identifier for a diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DiagnosticCode {
    /// 服务器以数字表示的诊断代码。
    Number(i32),
    /// 服务器以字符串表示的诊断代码。
    Text(String),
}

/// Link to additional information about a diagnostic code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticCodeDescription {
    /// 诊断代码的说明页面地址。
    pub href: String,
}

/// An additional source location and message associated with a diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticRelatedInformation {
    /// 这条关联信息指向的源位置。
    pub location: Location,
    /// 关联信息的说明文字。
    pub message: String,
}

/// A server-reported finding at a source range, with optional severity, code, and related data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostic {
    /// Zero-based LSP positions in UTF-16 code units.
    pub range: Range,
    /// 诊断严重度；服务器未给出时默认为 `Error`。
    #[serde(default)]
    pub severity: DiagnosticSeverity,
    /// 服务器给的诊断代码；没给时为 `None`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<DiagnosticCode>,
    /// 诊断代码的文档链接；没给时为 `None`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_description: Option<DiagnosticCodeDescription>,
    /// 产生这条诊断的工具或服务器名。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// 诊断的正文说明。
    pub message: String,
    /// LSP 诊断标签（如 Unnecessary、Deprecated）的数值编码。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<u32>,
    /// 与该诊断相关的其他位置和消息。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related_information: Vec<DiagnosticRelatedInformation>,
    /// 服务器附带的任意附加数据，原样透传。
    #[serde(
        default,
        deserialize_with = "present_data",
        skip_serializing_if = "Option::is_none"
    )]
    pub data: Option<Value>,
}

fn present_data<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

/// Diagnostics published for a document with the version reported by the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticReport {
    /// 报告所属文档的 URI。
    pub uri: String,
    /// 服务器给出的文档版本号；未给出时为 `None`。
    pub version: Option<i32>,
    /// 这条报告是否来自服务器推送的 `textDocument/publishDiagnostics`。
    pub from_push: bool,
    /// 这条报告是否来自客户端拉取的 `textDocument/diagnostic`。
    pub from_pull: bool,
    /// 该文档当前的诊断列表。
    pub diagnostics: Vec<Diagnostic>,
}

impl LspClient {
    /// Returns the latest cached Push and Pull diagnostics for a document URI.
    pub fn diagnostics(&self, uri: &Url) -> Vec<Value> {
        self.inner.connection.diagnostics.items(uri)
    }

    /// Requests an LSP document diagnostic report for a URI and updates the cache.
    pub async fn pull_diagnostics(
        &self,
        uri: &Url,
        cancellation: &CancellationToken,
    ) -> Result<Vec<Value>, LspError> {
        let store = &self.inner.connection.diagnostics;
        let pull = {
            // Document changes advance the revision and enqueue their notification under this
            // lock. A pull for that revision must be ordered after the notification.
            let _operation = self.lock_documents(cancellation).await?;
            store.begin_pull(uri)
        };
        let mut params = json!({"textDocument": {"uri": uri.as_str()}});
        if let Some(identifier) =
            self.server_capabilities()["diagnosticProvider"]["identifier"].as_str()
        {
            params["identifier"] = json!(identifier);
        }
        if let Some(id) = pull
            .previous
            .as_ref()
            .and_then(|report| report.id.as_deref())
        {
            params["previousResultId"] = json!(id);
        }
        let report = PullReport::parse(self.request(METHOD, params, cancellation).await?, &pull)?;
        let items = report.items.to_vec();
        store.finish_pull(uri, &pull, report);
        Ok(items)
    }

    /// Waits for an actual report at the current revision and a subsequent quiet window.
    /// An explicit empty report is a success. A server that has reported nothing times out.
    /// Unversioned Push reports cannot be matched to an exact document version on the wire.
    pub async fn wait_for_diagnostics_stable(
        &self,
        uri: &Url,
        quiet_window: Duration,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticReport, LspError> {
        self.wait_for_diagnostics(uri, quiet_window, timeout, None, cancellation)
            .await
    }

    async fn wait_for_diagnostics(
        &self,
        uri: &Url,
        quiet_window: Duration,
        timeout: Duration,
        fresh_since: Option<Instant>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticReport, LspError> {
        let connection = &self.inner.connection;
        let started = Instant::now();
        let wait =
            self.wait_for_diagnostic_report(uri, started, quiet_window, fresh_since, cancellation);
        tokio::select! {
            biased;
            () = cancellation.cancelled() => Err(LspError::Cancelled),
            () = connection.closed.cancelled() => Err(connection.closed_error()),
            result = tokio::time::timeout(timeout, wait) => {
                match result {
                    Ok(report) => report,
                    Err(_) => connection.diagnostics.settled_report(uri, started, quiet_window, fresh_since)
                        .ok_or_else(|| LspError::timeout(WAIT_METHOD, timeout))?
                        .into_diagnostics(uri),
                }
            }
        }
    }

    /// Synchronizes an on-disk save and waits for structured diagnostics.
    pub async fn notify_file_saved_and_diagnose(
        &self,
        path: &std::path::Path,
        quiet_window: Duration,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticReport, LspError> {
        let before_save = Instant::now();
        let uri = self
            .notify_file_change(path, FileChangeKind::Saved, cancellation)
            .await?;
        self.wait_for_diagnostics(&uri, quiet_window, timeout, Some(before_save), cancellation)
            .await
    }

    async fn wait_for_diagnostic_report(
        &self,
        uri: &Url,
        started: Instant,
        quiet_window: Duration,
        fresh_since: Option<Instant>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticReport, LspError> {
        let store = &self.inner.connection.diagnostics;
        let mut changes = store.changes.subscribe();
        let mut pull_revision = None;
        let mut pending_pull = None;
        let provider = &self.server_capabilities()["diagnosticProvider"];
        let can_pull = provider.is_object() || provider == true;

        loop {
            let (revision, received) = store.observation(uri, fresh_since);
            if can_pull && pull_revision != Some(revision) {
                pull_revision = Some(revision);
                pending_pull = Some(Box::pin(self.pull_diagnostics(uri, cancellation)));
            }
            let settle_at =
                received.and_then(|received| received.max(started).checked_add(quiet_window));

            tokio::select! {
                _ = changes.changed() => {}
                _ = async { pending_pull.as_mut().expect("pending diagnostic pull").await },
                    if pending_pull.is_some() => {
                    // A failed pull does not rule out a Push report from the same server.
                    pending_pull = None;
                }
                () = async { tokio::time::sleep_until(settle_at.expect("reported diagnostics")).await },
                    if pending_pull.is_none() && settle_at.is_some() => {
                    if let Some(report) = store.settled_report(uri, started, quiet_window, fresh_since) {
                        return report.into_diagnostics(uri);
                    }
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct DiagnosticStore {
    documents: Mutex<HashMap<Url, DocumentDiagnostics>>,
    sequence: AtomicU64,
    changes: watch::Sender<()>,
}

#[derive(Default)]
struct DocumentDiagnostics {
    revision: u64,
    version: Option<i32>,
    pushed: Option<PushReport>,
    pulled: Option<PullReport>,
}

struct PushReport {
    version: Option<i32>,
    items: Vec<Value>,
    received_at: Instant,
}

#[derive(Clone)]
struct PullReport {
    id: Option<String>,
    items: Arc<[Value]>,
    revision: u64,
    request: u64,
    requested_at: Instant,
    received_at: Instant,
}

struct PendingPull {
    previous: Option<PullReport>,
    revision: u64,
    request: u64,
    requested_at: Instant,
}

struct ReportSnapshot {
    version: Option<i32>,
    from_push: bool,
    from_pull: bool,
    items: Vec<Value>,
}

impl DiagnosticStore {
    pub(super) fn publish(&self, params: &Value) {
        let Some(uri) = params["uri"].as_str().and_then(|uri| Url::parse(uri).ok()) else {
            return;
        };
        let Some(items) = params["diagnostics"].as_array() else {
            return;
        };
        let version = match params.get("version") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let Some(version) = value.as_i64().and_then(|value| i32::try_from(value).ok())
                else {
                    return;
                };
                Some(version)
            }
        };
        let mut documents = crate::lock_unpoisoned(&self.documents);
        let document = documents.entry(uri).or_insert_with(|| self.new_document());
        let pushed_version = document.pushed.as_ref().and_then(|report| report.version);
        if let Some(version) = version
            && (document.version.is_some_and(|current| current != version)
                || pushed_version.is_some_and(|current| current > version))
        {
            return;
        }
        document.pushed = Some(PushReport {
            version,
            items: items.clone(),
            received_at: Instant::now(),
        });
        self.changes.send_replace(());
    }

    pub(super) fn set_document_version(&self, uri: &Url, version: i32) {
        let mut documents = crate::lock_unpoisoned(&self.documents);
        let document = documents.entry(uri.clone()).or_default();
        document.version = Some(version);
        document.revision = self.next_sequence();
        document.pushed = None;
        self.changes.send_replace(());
    }

    pub(super) fn close_document(&self, uri: &Url) {
        if crate::lock_unpoisoned(&self.documents)
            .remove(uri)
            .is_some()
        {
            self.changes.send_replace(());
        }
    }

    fn items(&self, uri: &Url) -> Vec<Value> {
        let documents = crate::lock_unpoisoned(&self.documents);
        let Some(document) = documents.get(uri) else {
            return Vec::new();
        };
        document.snapshot(None).items
    }

    fn observation(&self, uri: &Url, fresh_since: Option<Instant>) -> (u64, Option<Instant>) {
        let mut documents = crate::lock_unpoisoned(&self.documents);
        let document = documents
            .entry(uri.clone())
            .or_insert_with(|| self.new_document());
        (document.revision, document.latest_receipt(fresh_since))
    }

    fn settled_report(
        &self,
        uri: &Url,
        started: Instant,
        quiet_window: Duration,
        fresh_since: Option<Instant>,
    ) -> Option<ReportSnapshot> {
        let documents = crate::lock_unpoisoned(&self.documents);
        let document = documents.get(uri)?;
        let received = document.latest_receipt(fresh_since)?.max(started);
        (received.elapsed() >= quiet_window).then(|| document.snapshot(fresh_since))
    }

    fn begin_pull(&self, uri: &Url) -> PendingPull {
        let mut documents = crate::lock_unpoisoned(&self.documents);
        let document = documents
            .entry(uri.clone())
            .or_insert_with(|| self.new_document());
        PendingPull {
            previous: document.pulled.clone(),
            revision: document.revision,
            request: self.next_sequence(),
            requested_at: Instant::now(),
        }
    }

    fn finish_pull(&self, uri: &Url, pull: &PendingPull, report: PullReport) {
        if let Some(document) = crate::lock_unpoisoned(&self.documents).get_mut(uri)
            && document.revision == pull.revision
            && document
                .pulled
                .as_ref()
                .is_none_or(|current| current.request < pull.request)
        {
            document.pulled = Some(report);
            self.changes.send_replace(());
        }
    }

    fn new_document(&self) -> DocumentDiagnostics {
        DocumentDiagnostics {
            revision: self.next_sequence(),
            ..DocumentDiagnostics::default()
        }
    }

    fn next_sequence(&self) -> u64 {
        self.sequence.fetch_add(1, Ordering::Relaxed) + 1
    }
}

impl DocumentDiagnostics {
    fn reports(&self, fresh_since: Option<Instant>) -> (Option<&PushReport>, Option<&PullReport>) {
        let pushed = self
            .pushed
            .as_ref()
            .filter(|report| fresh_since.is_none_or(|since| report.received_at >= since));
        let pulled = self.pulled.as_ref().filter(|report| {
            report.revision == self.revision
                && fresh_since.is_none_or(|since| report.requested_at >= since)
        });
        (pushed, pulled)
    }

    fn latest_receipt(&self, fresh_since: Option<Instant>) -> Option<Instant> {
        let (pushed, pulled) = self.reports(fresh_since);
        pushed
            .map(|report| report.received_at)
            .max(pulled.map(|report| report.received_at))
    }

    fn snapshot(&self, fresh_since: Option<Instant>) -> ReportSnapshot {
        let (pushed, pulled) = self.reports(fresh_since);
        let mut seen = HashSet::new();
        let items = pushed
            .into_iter()
            .flat_map(|report| &report.items)
            .chain(pulled.into_iter().flat_map(|report| report.items.iter()))
            .filter(|item| seen.insert(*item))
            .cloned()
            .collect();
        ReportSnapshot {
            version: self
                .version
                .or_else(|| pushed.and_then(|report| report.version)),
            from_push: pushed.is_some(),
            from_pull: pulled.is_some(),
            items,
        }
    }
}

impl ReportSnapshot {
    fn into_diagnostics(self, uri: &Url) -> Result<DiagnosticReport, LspError> {
        let mut diagnostics = self
            .items
            .into_iter()
            .map(serde_json::from_value::<Diagnostic>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| LspError::InvalidResponse {
                method: METHOD,
                message: error.to_string(),
            })?;
        diagnostics.sort_by_key(|item| {
            let Range { start, end } = item.range;
            (
                item.severity,
                start.line,
                start.character,
                end.line,
                end.character,
            )
        });
        Ok(DiagnosticReport {
            uri: uri.as_str().to_owned(),
            version: self.version,
            from_push: self.from_push,
            from_pull: self.from_pull,
            diagnostics,
        })
    }
}

impl PullReport {
    fn parse(mut response: Value, pull: &PendingPull) -> Result<Self, LspError> {
        let id = response["resultId"].as_str().map(str::to_owned);
        let items = match response["kind"].as_str() {
            Some("full") => response
                .as_object_mut()
                .and_then(|report| report.remove("items"))
                .and_then(|items| match items {
                    Value::Array(values) => Some(Arc::from(values)),
                    _ => None,
                }),
            Some("unchanged") if id.is_some() => pull
                .previous
                .as_ref()
                .filter(|previous| previous.id.is_some())
                .map(|previous| Arc::clone(&previous.items)),
            _ => None,
        }
        .ok_or_else(|| LspError::InvalidResponse {
            method: METHOD,
            message:
                "expected a full diagnostic report or an unchanged report for a previous result"
                    .to_owned(),
        })?;
        Ok(Self {
            id,
            items,
            revision: pull.revision,
            request: pull.request,
            requested_at: pull.requested_at,
            received_at: Instant::now(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsolete_push_and_pull_cannot_settle_a_new_document_revision() {
        let store = DiagnosticStore::default();
        let uri = Url::parse("file:///workspace/main.rs").unwrap();
        store.set_document_version(&uri, 1);
        store.publish(&json!({"uri": uri.as_str(), "diagnostics": ["unversioned"]}));
        let old = store.begin_pull(&uri);

        store.set_document_version(&uri, 2);
        let obsolete =
            PullReport::parse(json!({"kind": "full", "items": ["obsolete"]}), &old).unwrap();
        store.finish_pull(&uri, &old, obsolete);
        for version in [json!(1), json!(3), json!("2")] {
            store.publish(&json!({"uri": uri.as_str(), "version": version, "diagnostics": []}));
        }
        assert!(
            store
                .settled_report(&uri, Instant::now(), Duration::ZERO, None)
                .is_none()
        );
        assert!(store.items(&uri).is_empty());

        let current = store.begin_pull(&uri);
        let report =
            PullReport::parse(json!({"kind": "full", "items": ["current"]}), &current).unwrap();
        store.finish_pull(&uri, &current, report);
        store.publish(&json!({"uri": uri.as_str(), "version": 2, "diagnostics": []}));
        let snapshot = store
            .settled_report(&uri, Instant::now(), Duration::ZERO, None)
            .unwrap();
        assert!(snapshot.from_push && snapshot.from_pull);
        assert_eq!(snapshot.items, vec![json!("current")]);
    }

    #[test]
    fn late_pull_requested_before_save_is_excluded_from_fresh_report() {
        let store = DiagnosticStore::default();
        let uri = Url::parse("file:///workspace/main.rs").unwrap();
        store.set_document_version(&uri, 1);
        let fresh_since = Instant::now();
        let mut old = store.begin_pull(&uri);
        old.requested_at = fresh_since - Duration::from_millis(1);
        let report =
            PullReport::parse(json!({"kind": "full", "items": ["stale pull"]}), &old).unwrap();
        store.finish_pull(&uri, &old, report);

        store.publish(&json!({"uri": uri.as_str(), "version": 1, "diagnostics": ["fresh push"]}));
        let snapshot = store
            .settled_report(&uri, Instant::now(), Duration::ZERO, Some(fresh_since))
            .unwrap();
        assert!(snapshot.from_push && !snapshot.from_pull);
        assert_eq!(snapshot.items, vec![json!("fresh push")]);
    }
}
