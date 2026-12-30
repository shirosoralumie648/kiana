//! Read the receiving project's limits without running project code. The
//! receiver checks its actual policy before claim, including trust changes.
use super::*;
use kiana_config::trust::manager::{ProjectTrustStore, has_trust_requiring_project_resources};
use kiana_policy::{PermissionEngine, PermissionFlags, PermissionMode};
use kiana_server::daemon::DispatchPolicy;
use kiana_session::agent_session::AgentSession;

const REVIEWED: &str = "KIANA_INTERNAL_DISPATCH_LIMITS";

fn limits(settings: &SettingsManager, mode: Option<PermissionMode>) -> DispatchPolicy {
    let engagement = settings.get_work_engagement_settings();
    let mut caps = Vec::new();
    if let Some(b) =
        kiana_session::agent_session_services::budget_config_from_settings(&settings.get_settings())
    {
        if let Some(n) = b.max_tokens {
            caps.push(format!("{n} token"));
        }
        if let Some(n) = b.max_turns {
            caps.push(format!("{n} 轮"));
        }
        if let Some(n) = b.max_cost_usd {
            caps.push(format!("{n} USD"));
        }
        if let Some(n) = b.max_wall_clock_ms {
            caps.push(format!("{n} ms"));
        }
    }
    DispatchPolicy {
        mode: mode.map_or("off", |m| m.as_str()).into(),
        engagement: engagement.policy.as_str().into(),
        project_pm_budget: engagement.project_pm_budget,
        budget: if caps.is_empty() {
            "未设置会话上限".into()
        } else {
            caps.join(" · ")
        },
    }
}

pub(super) fn preview(path: &Path, agent: &Path, no_config: bool) -> Option<DispatchPolicy> {
    let cwd = path.to_str()?;
    let agent = agent.to_str()?;
    let trusted = !has_trust_requiring_project_resources(cwd)
        || ProjectTrustStore::new(agent).get(cwd).ok()? == Some(true);
    let settings = SettingsManager::create_with_policy_and_options(
        cwd,
        agent,
        SettingsLoadPolicy {
            read_only: true,
            skip_user_project_local: no_config,
        },
        SettingsManagerCreateOptions {
            project_trusted: Some(trusted),
        },
    );
    let config = settings.resolved();
    let permissions = config.value().get("permissions");
    let mode = if PermissionEngine::configuration_disables(cwd, permissions) {
        None
    } else {
        Some(
            PermissionEngine::from_settings_and_flags(
                cwd,
                permissions,
                &PermissionFlags::default(),
            )
            .map_or(PermissionMode::Workspace, |p| p.mode()),
        )
    };
    Some(limits(&settings, mode))
}

fn pin(
    id: &str,
    policy: &DispatchPolicy,
    model: Option<&kiana_server::daemon::DispatchModel>,
) -> String {
    let value = match model {
        Some(model) => json!([id, policy, model]),
        None => json!([id, policy]),
    };
    sha256_hex(kiana_json::stringify_native(&value).as_bytes())
}

pub(crate) fn check(session: &AgentSession, id: &str) -> Result<(), String> {
    if let Some(expected) = std::env::var_os(REVIEWED) {
        let current = limits(&session.settings_manager(), session.permission_mode());
        let selected = session
            .selected_model()
            .map(|m| kiana_server::daemon::DispatchModel {
                provider: m.provider.as_str().to_owned(),
                id: m.id,
            });
        if expected.to_str() != Some(pin(id, &current, selected.as_ref()).as_str())
            && expected.to_str() != Some(pin(id, &current, None).as_str())
        {
            return Err("模型、执行权限或预算已改变，未接单。请重新核对派工卡。".into());
        }
    }
    Ok(())
}

pub(super) fn launch(
    job: &Job<'_>,
    agent: &Path,
    custom: Option<&Path>,
    no_config: bool,
    policy: &DispatchPolicy,
    model: &kiana_server::daemon::DispatchModel,
) -> Option<()> {
    let exe = std::env::current_exe().ok()?;
    let mut cmd = take_process(job, &exe, agent, custom, no_config, Some(model));
    // This explicit decision owns the launch. Closing the rendering client
    // must not cancel a Work or replay it.
    detach(&mut cmd);
    let root = kiana_session::workspace_home::root(agent, custom);
    // 日志打不开时 redirect_log 已退回丢弃输出，派工照常。
    let _ = redirect_log(&mut cmd, &root, job.id);
    cmd.env(REVIEWED, pin(job.id, policy, Some(model)));
    let mut child = cmd.spawn().ok()?;
    tokio::task::spawn_local(async move {
        // The exit code is not a verdict. The project ledger and reconcile
        // remain authoritative, including when the child exits before claim.
        let _ = child.wait().await;
    });
    Some(())
}

/// Same reviewed take process as the desk. The executor keeps the child
/// handle to observe interruption. The verdict comes from the Work ledger.
pub(crate) fn launch_executor(
    id: &str,
    path: PathBuf,
    step: BatchStep,
    agent: &Path,
    custom: Option<&Path>,
) -> Result<tokio::process::Child, &'static str> {
    let policy = preview(&path, agent, false).ok_or("policy_unavailable")?;
    if matches!(policy.mode.as_str(), "off" | "bypass") {
        return Err("permission_policy_disabled");
    }
    let job = Job {
        id,
        path,
        step,
        sources: Vec::new(),
    };
    let exe = std::env::current_exe().map_err(|_| "executor_unavailable")?;
    let mut cmd = take_process(&job, &exe, agent, custom, false, None);
    let root = kiana_session::workspace_home::root(agent, custom);
    let _ = redirect_log(&mut cmd, &root, id);
    cmd.env(REVIEWED, pin(id, &policy, None))
        .spawn()
        .map_err(|_| "spawn_failed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_server::daemon::DispatchModel;

    #[test]
    fn review_pin_binds_model_and_preserves_limits() {
        let mut policy = DispatchPolicy {
            mode: "workspace".into(),
            engagement: "auto".into(),
            project_pm_budget: 1000,
            budget: "500 token".into(),
        };
        let mut model = DispatchModel {
            provider: "provider-a".into(),
            id: "model-a".into(),
        };
        let reviewed = pin("ticket-1", &policy, Some(&model));
        model.id = "model-b".into();
        assert_ne!(reviewed, pin("ticket-1", &policy, Some(&model)));
        model.id = "model-a".into();
        policy.project_pm_budget += 1;
        assert_ne!(reviewed, pin("ticket-1", &policy, Some(&model)));
        assert_ne!(reviewed, pin("ticket-2", &policy, Some(&model)));
    }
}
