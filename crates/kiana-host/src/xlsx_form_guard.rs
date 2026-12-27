//! `xlsx_form` 的宿主侧守卫：`fill` / `repair` 的 `output` 不得是 Work 的受保护文件。
//!
//! 受保护文件由 Work 的 `goal_contract.must_not` 里 `protect-file:` 条款声明
//! （`kiana_session::work_d0::control::protection` 的文本约定）。守卫在扩展执行前判，
//! 命中就返回原因并拒绝，不落盘。

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use kiana_extensions::builtins::xlsx_form::index::XlsxFormGuard;
use kiana_session::agent_session::AgentSession;
use kiana_session::subagent::work_store::WorkHeader;
use kiana_session::work_d0::intent::GoalContract;
use kiana_session::work_engine::WorkEngineError;
use serde_json::Value;

/// `protect-file:` 条款的固定前缀（`work_d0::control::protection` 里的同名常量是私有的）。
const PROTECT_FILE_PREFIX: &str = "protect-file:";

/// 一个会话的 `xlsx_form` 守卫状态：保存会话句柄，按 Work 的 `protect-file:` 条款判定。
pub struct XlsxFormGuardState {
    cwd: String,
    session: Mutex<Option<AgentSession>>,
}

impl XlsxFormGuardState {
    /// 建一个还没绑定会话的守卫状态；`create_session` 拿到会话后再 [`Self::bind`]。
    pub fn new(cwd: String) -> Arc<Self> {
        Arc::new(Self {
            cwd,
            session: Mutex::new(None),
        })
    }

    /// 绑定本次创建出来的会话。
    pub fn bind(&self, session: &AgentSession) {
        *self
            .session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(session.clone());
    }

    /// 给扩展用的守卫：`call` 只持弱引用，`anchor` 由工厂闭包保活到加载器释放。
    pub fn guard(self: &Arc<Self>) -> XlsxFormGuard {
        let weak = Arc::downgrade(self);
        XlsxFormGuard {
            call: Arc::new(move |params: Value| {
                let weak = weak.clone();
                Box::pin(async move {
                    match weak.upgrade() {
                        Some(state) => state.check(&params).await,
                        None => None,
                    }
                })
            }),
            anchor: self.clone(),
        }
    }

    async fn check(&self, params: &Value) -> Option<String> {
        let action = params.get("action").and_then(Value::as_str)?;
        if action != "fill" && action != "repair" {
            return None;
        }
        let output = params.get("output").and_then(Value::as_str)?;
        let session = self
            .session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()?;
        evaluate_headers(&self.cwd, output, session.work_engine().list().await)
    }
}

/// 把 `work_engine().list()` 的结果转成拒绝原因：无账本放行，读取失败一律拒绝。
fn evaluate_headers(
    cwd: &str,
    output: &str,
    headers: Result<Vec<WorkHeader>, WorkEngineError>,
) -> Option<String> {
    let headers = match headers {
        Ok(headers) => headers,
        Err(WorkEngineError::LedgerDisabled) => return None,
        Err(error) => return Some(format!("读取 Work 受保护文件失败，已拒绝写入：{error}")),
    };
    let contracts: Vec<&GoalContract> = headers
        .iter()
        .filter_map(|header| header.control.goal_contract.as_ref())
        .collect();
    protected_output_reason(cwd, output, &contracts)
}

/// `output` 命中任一契约的 `protect-file:` 条款时返回拒绝原因。
fn protected_output_reason(cwd: &str, output: &str, contracts: &[&GoalContract]) -> Option<String> {
    let target = normalize_path(cwd, output);
    for contract in contracts {
        for path in contract
            .must_not()
            .values()
            .filter_map(|clause| clause.text().strip_prefix(PROTECT_FILE_PREFIX))
        {
            if normalize_path(cwd, path) == target {
                return Some(format!("output 不能是当前 Work 的受保护文件：{path}"));
            }
        }
    }
    None
}

/// 按 `cwd` 把 `path` 解析成绝对路径并做词法归一化（不访问文件系统）。
fn normalize_path(cwd: &str, path: &str) -> PathBuf {
    let path = Path::new(path);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        Path::new(cwd).join(path)
    };
    let mut normalized = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contract(must_not: &[&str]) -> GoalContract {
        let must_not: Vec<String> = must_not.iter().map(|text| text.to_string()).collect();
        GoalContract::from_work_spec("填表", &[], &[], &must_not).unwrap()
    }

    #[test]
    fn protected_output_is_rejected() {
        let contract = contract(&["protect-file:config.toml"]);
        let contracts = [&contract];
        assert!(protected_output_reason("/work/project", "config.toml", &contracts).is_some());
        assert!(protected_output_reason("/work/project", "./config.toml", &contracts).is_some());
        assert!(protected_output_reason("/work/project", "out.xlsx", &contracts).is_none());
        assert!(
            protected_output_reason("/work/project", "../other/config.toml", &contracts).is_none()
        );
    }

    #[test]
    fn normalized_paths_ignore_dot_segments() {
        let cwd = "/work/project";
        assert_eq!(
            normalize_path(cwd, "a/../config.toml"),
            normalize_path(cwd, "config.toml")
        );
        assert_eq!(
            normalize_path(cwd, "/work/project/config.toml"),
            normalize_path(cwd, "config.toml")
        );
        assert_ne!(
            normalize_path(cwd, "other/config.toml"),
            normalize_path(cwd, "config.toml")
        );
    }

    #[tokio::test]
    async fn guard_allows_when_no_session_is_bound() {
        let state = XlsxFormGuardState::new("/work/project".to_string());
        let guard = state.guard();
        let params = serde_json::json!({"action": "fill", "output": "out.xlsx"});
        assert!((guard.call)(params).await.is_none());
    }

    #[test]
    fn list_errors_reject_except_disabled_ledger() {
        assert!(
            evaluate_headers(
                "/work/project",
                "out.xlsx",
                Err(WorkEngineError::LedgerDisabled)
            )
            .is_none()
        );
        let denied = evaluate_headers(
            "/work/project",
            "out.xlsx",
            Err(WorkEngineError::State("账本损坏".to_string())),
        )
        .expect("非 LedgerDisabled 的 list 错误应拒绝写入");
        assert!(denied.contains("已拒绝写入"));
    }

    #[tokio::test]
    async fn bound_session_with_protect_file_contract_rejects_fill_and_repair() {
        use kiana_config::settings::SettingsManager;
        use kiana_config::settings::schema::Settings;
        use kiana_session_core::session_manager::SessionManager;

        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        let state_dir = dir.path().join("continuity");
        let local = tokio::task::LocalSet::new();
        let session = local
            .run_until(async {
                let session = kiana_session::sdk::create_agent_session(
                    kiana_session::sdk::CreateAgentSessionOptions {
                        cwd: Some(cwd.clone()),
                        agent_dir: Some(cwd.clone()),
                        continuity: Some(kiana_session::continuity::ContinuityOptions::new(
                            state_dir,
                        )),
                        session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
                        settings_manager: Some(SettingsManager::in_memory(Settings::default())),
                        no_tools: Some(kiana_session::sdk::NoTools::All),
                        ..Default::default()
                    },
                )
                .await
                .unwrap()
                .session;
                session
                    .work_engine()
                    .create_with_contract(
                        "填表",
                        Vec::new(),
                        Vec::new(),
                        vec!["protect-file:config.toml".to_string()],
                    )
                    .await
                    .unwrap();
                session
            })
            .await;
        let state = XlsxFormGuardState::new(cwd.clone());
        state.bind(&session);
        let guard = state.guard();

        for action in ["fill", "repair"] {
            let denied =
                (guard.call)(serde_json::json!({"action": action, "output": "config.toml"})).await;
            assert!(denied.is_some(), "{action} 应被拒绝");
        }
        for action in ["preview", "verify"] {
            let allowed =
                (guard.call)(serde_json::json!({"action": action, "output": "config.toml"})).await;
            assert!(allowed.is_none(), "{action} 应放行");
        }
        let allowed =
            (guard.call)(serde_json::json!({"action": "fill", "output": "out.xlsx"})).await;
        assert!(allowed.is_none());
        session.dispose();
    }
}
