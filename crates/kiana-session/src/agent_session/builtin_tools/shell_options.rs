//! 为内置 shell 工具装配执行参数和本地或远端操作，明确进程由哪个工作区承载。

use super::*;
mod project_environment;

use kiana_policy::ShellKind;

impl Core {
    pub(in crate::agent_session) fn remote_bash_operations(
        &self,
    ) -> Option<Arc<dyn BashOperations>> {
        use kiana_tools::remote::RemoteSandboxPolicy;
        let remote = self.remote_tools.as_ref()?;
        let resolution = lock(&self.sandbox_resolution);
        let policy = resolution.execution_policy.policy();
        let explicit = resolution.explicit_config
            || std::env::var_os("KIANA_SANDBOX_POLICY").is_some()
            || std::env::var_os("KIANA_SANDBOX").is_some();
        let sandbox = policy.requires_sandbox().then(|| {
            let writable = !policy.writable_roots().is_empty();
            RemoteSandboxPolicy {
                writable_roots: writable
                    .then(|| remote.cwd().to_owned())
                    .into_iter()
                    .collect(),
                read_only_subpaths: if writable {
                    remote
                        .protected_paths(&resolution.execution_policy)
                        .into_iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect()
                } else {
                    Vec::new()
                },
                deny_network: !policy.network_access(),
                // The legacy default is a host workspace sandbox. Explicit restrictions
                // and read-only modes require enforcement on the daemon.
                fail_closed: explicit || !writable,
            }
        });
        Some(remote.bash_operations(sandbox))
    }

    pub(in crate::agent_session) fn builtin_shell_options(
        &self,
        sandbox: Option<Arc<SandboxManager>>,
    ) -> (BashToolOptions, PowerShellToolOptions) {
        let shell_settings = self.settings_manager.get_shell_settings();
        if let Some(operations) = self.remote_bash_operations() {
            return (
                BashToolOptions {
                    operations: Some(operations),
                    command_prefix: self.settings_manager.get_shell_command_prefix(),
                    expose_session_environment: false,
                    timeout_policy: Some(kiana_tools::bash::TimeoutPolicy::from_shell_settings(
                        &shell_settings,
                    )),
                    ..Default::default()
                },
                PowerShellToolOptions::default(),
            );
        }
        let shell_path = shell_settings.path.clone();
        let timeout_policy = kiana_tools::bash::TimeoutPolicy::from_shell_settings(&shell_settings);
        let shell_snapshot = self
            .shell_snapshot
            .get_or_init(|| ShellSnapshot::from_settings(&shell_settings.snapshot).map(Arc::new))
            .clone();
        // `BashToolOptions::sandbox = None` 的含义是“由 KIANA_SANDBOX_POLICY 决定”，
        // 不是“明确不隔离”。会话策略若已经是 DangerFullAccess（例如 bypass 模式），
        // 必须显式给一个不带沙箱的执行器，否则工具会绕过会话策略重新读环境变量。
        let disabled_sandbox = sandbox.as_deref().is_some_and(shell_sandbox_is_disabled);
        let bash_operations: Option<Arc<dyn BashOperations>> = if disabled_sandbox {
            Some(Arc::new(DisabledSandboxShellOperations))
        } else if sandbox.is_none() {
            Some(
                kiana_tools::bash::create_local_bash_operations_with_snapshot(
                    shell_path.as_deref(),
                    shell_snapshot.clone(),
                ),
            )
        } else {
            None
        };
        // PowerShell 与会话里的 bash 共用同一个沙箱 manager；策略明确
        // DangerFullAccess（`sandbox = None`）时显式给无沙箱执行器，避免工具自行读
        // `KIANA_SANDBOX_POLICY` 把会话的 bypass 结论覆盖掉。
        let powershell_operations: Option<Arc<dyn BashOperations>> = if disabled_sandbox {
            Some(Arc::new(DisabledSandboxShellOperations))
        } else {
            sandbox
                .is_none()
                .then(kiana_tools::powershell::create_local_power_shell_operations)
        };
        // 当前 run 的 W3C trace context 注入 bash 子进程（`TRACEPARENT`/`TRACESTATE`）。
        let telemetry_for_bash = Arc::clone(&self.telemetry);
        let trace_context_provider: kiana_tools::bash::TraceContextProvider = Arc::new(move || {
            telemetry_for_bash
                .current_trace_context()
                .map(|trace| (trace.traceparent.to_header(), trace.tracestate))
        });
        let overrides = self.effective_env.child_overrides();
        let spawn_hook: Option<kiana_tools::bash::BashSpawnHook> = if overrides.is_empty() {
            None
        } else {
            let overrides = overrides.clone();
            Some(Arc::new(move |mut ctx| {
                for (name, value) in &overrides {
                    if let Some(value) = value {
                        ctx.env.insert(name.clone(), value.clone());
                    } else {
                        ctx.env.shift_remove(name);
                    }
                }
                ctx
            }))
        };
        let root = PathBuf::from(self.workspace_execution_cwd());
        (
            BashToolOptions {
                read_changes: Some((
                    Arc::clone(&self.read_state),
                    self.instruction_path_filter(true),
                )),
                operations: bash_operations,
                spawn_hook: spawn_hook.clone(),
                prepare_environment: Some(project_environment::prepare(
                    root.clone(),
                    ShellKind::Posix,
                    self.settings_manager.clone(),
                )),
                command_prefix: self.settings_manager.get_shell_command_prefix(),
                shell_path,
                sandbox: sandbox.clone(),
                trace_context: Some(Arc::clone(&trace_context_provider)),
                settings_env: self.effective_env.child_env(),
                timeout_policy: Some(timeout_policy),
                login: shell_settings.login,
                snapshot: shell_snapshot,
                shell_cwd: shell_settings
                    .persist_cwd
                    .then(|| Arc::clone(&self.shell_cwd)),
                workspace_roots: self.bash_cwd_roots(),
                cwd_capture_temp_dir: None,
                shell_cwd_is_scoped: Some(|| kiana_extensions::current_cwd_override().is_some()),
                ..Default::default()
            },
            PowerShellToolOptions {
                operations: powershell_operations,
                spawn_hook,
                prepare_environment: Some(project_environment::prepare(
                    root,
                    ShellKind::PowerShell,
                    self.settings_manager.clone(),
                )),
                settings_env: self.effective_env.child_env(),
                sandbox,
                trace_context: Some(trace_context_provider),
                timeout_policy: Some(timeout_policy),
                ..Default::default()
            },
        )
    }
}
