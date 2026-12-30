//! A desk may address a registered project, or the current checkout if
//! none are registered. The host's allowlist and any reviewed card remain
//! authoritative. A comparison consumes the draft only at confirmation.
use super::*;
use crate::terminal_ui::ultra::Project;
use kiana_server::daemon::DispatchChoice;

const STALE: &str = "项目、派工卡或权限已变化，请重新核对。";

pub(super) fn eligible(view: &Value) -> bool {
    let card = &view["card"];
    view["private"] != true
        && view["comparisonAllowed"] == true
        && view["policy"].is_object()
        && view["deferred"] != true
        && card["linked"] == true
        && card["assignment"].is_null()
        && card["ticket"].is_null()
        && card["parent"].is_null()
        && ["sources", "after"]
            .iter()
            .all(|k| card[*k].as_array().is_some_and(Vec::is_empty))
}

impl Ui {
    pub(super) async fn compare(&mut self, args: &str, card: Option<Value>) -> Result<()> {
        if self.ultra.resume() {
            return Ok(());
        }
        if self.client.busy() || self.pending.is_some() || self.local.busy() {
            return Err("请等当前项目请求或对话结束。".into());
        }
        let mut goal = args.to_string();
        let exec = self.local.executor.clone();
        let allowed = exec.as_ref().map(|e| e.projects()).unwrap_or_default();
        let aliases = if allowed.is_empty() {
            self.session.desk_overview()?["projects"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        } else {
            allowed
        };
        let alias = if let Some(view) = &card {
            if !eligible(view) {
                return Err("仅支持无依赖、未指定团队成员的本地新派工。".into());
            }
            let data = &view["card"];
            let mut parts = vec![data["objective"].as_str().ok_or(STALE)?.to_string()];
            for (label, items) in [
                ("验收", &data["checks"]),
                ("约束", &data["charter"]["constraints"]),
                ("禁止", &data["charter"]["mustNot"]),
            ] {
                let text = dispatch::strings(items);
                if !text.is_empty() {
                    parts.push(format!("{label}：{text}"))
                }
            }
            goal = parts
                .join(" · ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            Some(data["project"].as_str().ok_or(STALE)?.to_string())
        } else if let Some(address) = args.strip_prefix('@') {
            let (name, text) = address
                .split_once(char::is_whitespace)
                .ok_or("用法 /ultra @项目 目标")?;
            goal = text.trim().to_owned();
            Some(name.to_owned())
        } else {
            match aliases.as_slice() {
                [] => None,
                [name] => Some(name.clone()),
                _ => return Err(format!("请选择 /ultra @项目 目标 · {}", aliases.join("、"))),
            }
        };
        let cwd = if let Some(name) = &alias {
            exec.as_ref()
                .and_then(|e| e.comparison_project(name))
                .ok_or("项目未登记、未授权或目录已变化。")?
        } else {
            std::env::current_dir().map_err(|e| e.to_string())?
        };
        let pinned = cwd.clone();
        let client = self.client.clone();
        let from_card = card.is_some();
        let issued = Instant::now();
        let project = Project::work(self.session.clone(), cwd, move |consume| {
            if let Some(name) = &alias
                && exec
                    .as_ref()
                    .and_then(|e| e.comparison_project(name))
                    .as_ref()
                    != Some(&pinned)
            {
                return Err(STALE.into());
            }
            if consume && let Some(expected) = &card {
                if issued.elapsed() > Duration::from_secs(120) {
                    return Err(STALE.into());
                }
                let fresh = client.review_dispatch(exec.as_deref(), None, None)?;
                let current = fresh.terminal_view();
                if !eligible(&current) || &current != expected {
                    return Err(STALE.into());
                }
                // No duplicate ticket or ordinary child dispatch. Only the
                // comparison approved on the replacement screen may run.
                client.resolve_dispatch(exec.as_deref(), fresh, DispatchChoice::Discard)?;
            }
            Ok(())
        })?;
        self.ultra.open(project, &goal).await?;
        if from_card {
            self.card = None;
            self.previous();
        }
        Ok(())
    }
}
