//! Filters file changes against the server's registered watches and operation patterns.

use std::path::Path;

use ignore::gitignore::GitignoreBuilder;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{LspClient, LspError};

const WATCHED_FILES: &str = "workspace/didChangeWatchedFiles";

/// An on-disk change mapped to the LSP watched-file event kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChangeKind {
    /// 文件内容发生变化。
    Changed,
    /// 文件被保存。
    Saved,
    /// 新建了文件。
    Created,
    /// 文件被删除。
    Deleted,
}

impl FileChangeKind {
    fn file_change_type(self) -> u64 {
        match self {
            Self::Created => 1,
            Self::Changed | Self::Saved => 2,
            Self::Deleted => 3,
        }
    }

    fn file_operation(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Created => Some(("workspace/didCreateFiles", "didCreate")),
            Self::Deleted => Some(("workspace/didDeleteFiles", "didDelete")),
            Self::Changed | Self::Saved => None,
        }
    }
}

impl LspClient {
    /// Synchronizes a file after a change to disk. A create sends workspace notifications, and
    /// a delete closes any tracked document before notifying the workspace.
    pub async fn notify_file_change(
        &self,
        path: &Path,
        kind: FileChangeKind,
        cancellation: &CancellationToken,
    ) -> Result<Url, LspError> {
        let _operation = self.lock_documents(cancellation).await?;
        let uri = self.document_uri(path)?;
        let capabilities = self.sync_capabilities();
        match kind {
            FileChangeKind::Changed => {
                self.sync_document(path, &uri, capabilities, true, cancellation)
                    .await?;
            }
            FileChangeKind::Saved => {
                self.save_tracked_document(path, &uri, capabilities, cancellation)
                    .await?;
            }
            FileChangeKind::Created => {}
            FileChangeKind::Deleted => {
                let notify = capabilities.open_close && self.document_version(&uri).is_some();
                self.close_tracked_document(&uri, notify)?;
            }
        }
        self.notify_workspace_file_change(&uri, kind)?;
        Ok(uri)
    }

    fn notify_workspace_file_change(
        &self,
        uri: &Url,
        kind: FileChangeKind,
    ) -> Result<(), LspError> {
        let Ok(path) = uri.to_file_path() else {
            return Ok(());
        };
        let root = &self.inner.project_root;
        let file_operation_sent = if let Some((method, capability)) = kind.file_operation() {
            let static_options =
                &self.server_capabilities()["workspace"]["fileOperations"][capability];
            let dynamic_options = self.dynamic_registrations(method);
            let matches = std::iter::once(static_options)
                .chain(&dynamic_options)
                .any(|options| matches_file_operation(options, uri, &path, root));
            if matches {
                self.notify(method, json!({"files": [{"uri": uri.as_str()}]}))?;
            }
            matches
        } else {
            false
        };
        let event_type = kind.file_change_type();
        let watchers = self.dynamic_registrations(WATCHED_FILES);
        // Legacy servers use watched file notifications for workspace file lifecycle events.
        if (watchers.is_empty() && kind.file_operation().is_some() && !file_operation_sent)
            || watchers
                .iter()
                .flat_map(|registration| registration["watchers"].as_array().into_iter().flatten())
                .any(|watcher| matches_watcher(watcher, &path, root, event_type))
        {
            self.notify(
                WATCHED_FILES,
                json!({"changes": [{"uri": uri.as_str(), "type": event_type}]}),
            )?;
        }
        Ok(())
    }
}

fn matches_file_operation(options: &Value, uri: &Url, path: &Path, root: &Path) -> bool {
    options["filters"].as_array().is_some_and(|filters| {
        filters.iter().any(|filter| {
            let pattern = &filter["pattern"];
            filter["scheme"]
                .as_str()
                .is_none_or(|scheme| scheme == uri.scheme())
                && pattern["matches"]
                    .as_str()
                    .is_none_or(|kind| kind == "file")
                && pattern["glob"].as_str().is_some_and(|glob| {
                    matches_glob(glob, path, root, pattern["options"]["ignoreCase"] == true)
                })
        })
    })
}

fn matches_watcher(watcher: &Value, path: &Path, root: &Path, event_type: u64) -> bool {
    let event_mask = 1 << (event_type - 1);
    if watcher["kind"].as_u64().unwrap_or(7) & event_mask == 0 {
        return false;
    }
    let glob = &watcher["globPattern"];
    if let Some(pattern) = glob.as_str() {
        return matches_glob(pattern, path, root, false);
    }
    let base_uri = glob["baseUri"]
        .as_str()
        .or_else(|| glob["baseUri"]["uri"].as_str());
    let Some(base_path) = base_uri
        .and_then(|uri| Url::parse(uri).ok())
        .and_then(|uri| uri.to_file_path().ok())
    else {
        return false;
    };
    glob["pattern"]
        .as_str()
        .is_some_and(|pattern| matches_glob(pattern, path, &base_path, false))
}

fn matches_glob(glob: &str, path: &Path, root: &Path, ignore_case: bool) -> bool {
    let base = if glob.starts_with('/') {
        path.ancestors().last().unwrap_or(root)
    } else {
        root
    };
    let Ok(relative) = path.strip_prefix(base) else {
        return false;
    };
    // A leading slash anchors the pattern in GitignoreBuilder without changing LSP glob syntax.
    let pattern = format!("/{}", glob.trim_start_matches('/'));
    let mut builder = GitignoreBuilder::new("");
    builder
        .case_insensitive(ignore_case)
        .and_then(|builder| builder.add_line(None, &pattern))
        .and_then(|builder| builder.build())
        .is_ok_and(|matcher| matcher.matched(relative, false).is_ignore())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_lsp_filters_and_registered_event_kinds() {
        let root = Path::new("/project");
        let path = root.join("nested/current.RS");
        let uri = Url::parse("file:///project/nested/current.RS").unwrap();
        let options = json!({"filters": [{
            "scheme": "file", "pattern": {"glob": "**/*.{rs,cpp}", "matches": "file", "options": {"ignoreCase": true}}
        }]});
        assert!(matches_file_operation(&options, &uri, &path, root));
        assert!(!matches_file_operation(
            &options,
            &uri,
            &root.join("lib.txt"),
            root
        ));
        assert!(matches_glob(
            "**/[!a]*.rs",
            &root.join("crates/src/lib.rs"),
            root,
            false
        ));
        assert!(!matches_glob(
            "*.rs",
            &root.join("crates/src/lib.rs"),
            root,
            false
        ));

        #[cfg(unix)]
        {
            let watcher = json!({"globPattern": {
                "baseUri": {"uri": "file:///project/nested", "name": "nested"},
                "pattern": "*.RS"
            }, "kind": 5});
            assert!(matches_watcher(&watcher, &path, root, 1));
            assert!(!matches_watcher(&watcher, &path, root, 2));
            assert!(matches_watcher(&watcher, &path, root, 3));
            assert!(!matches_watcher(&watcher, &root.join("other.RS"), root, 1));
        }
    }
}
