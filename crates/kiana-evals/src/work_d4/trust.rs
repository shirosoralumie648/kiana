//! Work 的单机准入适配。宿主先校验来源和作用域，再由 WP04 裁决规则。

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use kiana_policy::{
    ActionKind, PERMISSION_PATHS_ARG, PermissionDecision, PermissionEngine, PermissionRequest,
    request_floor_denial, resolve_permission_path,
};
use kiana_sandbox::{case_insensitive_filesystem, path_is_within};
use serde_json::{Value, json};

use kiana_session::work_d0::canonical_json_digest;
use kiana_session::work_d0::ledger::{LedgerRequest, WorkWriter};

use super::approval_v3::{
    ActionView, ApprovalStoreV3, ApprovalV3Error, execution_permit, wp04_denial,
};
use super::{
    ActionDigest, Admission, ApprovalBindingV3, ApprovalTransport, Deadline, DenyReason,
    ScopeDigest, TrustLabel,
};

/// 由宿主从来源元数据建立的信任上下文。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrustContext {
    label: TrustLabel,
}

impl Default for TrustContext {
    fn default() -> Self {
        Self::from_host(TrustLabel::Unknown)
    }
}

impl TrustContext {
    /// 附加宿主已经判定的来源标签。
    pub const fn from_host(label: TrustLabel) -> Self {
        Self { label }
    }

    pub const fn label(&self) -> TrustLabel {
        self.label
    }

    /// 合并来源标签。没有已知来源时默认 Unknown。
    pub fn derive_label(sources: &[TrustLabel]) -> TrustLabel {
        sources.iter().copied().min().unwrap_or(TrustLabel::Unknown)
    }

    /// 派生上下文时保留上游标签作为信任上限。
    pub fn derive(&self, sources: &[TrustLabel]) -> Self {
        let label = sources
            .iter()
            .copied()
            .fold(self.label(), TrustLabel::weakest);
        Self::from_host(label)
    }

    /// 文本声明只能接受校验，不能替换宿主附加的标签。
    pub fn reject_forged_label_upgrade(
        &self,
        claimed: TrustLabel,
    ) -> Result<TrustLabel, DenyReason> {
        let label = self.label();
        if claimed > label {
            return Err(DenyReason::UntrustedSource { label });
        }
        Ok(label)
    }
}

/// 项目定义以 WP07 的当前信任布尔值为准。本地用户定义沿用 LocalUser。
pub fn gate_project_definition(
    is_project_trusted: bool,
    source_is_project: bool,
) -> Result<TrustLabel, DenyReason> {
    match (source_is_project, is_project_trusted) {
        (false, _) => Ok(TrustLabel::LocalUser),
        (true, true) => Ok(TrustLabel::TrustedProject),
        (true, false) => Err(DenyReason::UntrustedSource {
            label: TrustLabel::Untrusted,
        }),
    }
}

/// 宿主注册的工具调用。额外路径由宿主按工具语法提取，例如补丁目标。
pub struct TypedAction {
    tool: String,
    args: Value,
    cwd: PathBuf,
    builtin: bool,
    additional_paths: Vec<PathBuf>,
}

impl TypedAction {
    /// 工具来源和工作目录来自宿主；工具参数本身可来自模型。
    pub fn from_tool_call(
        tool: impl Into<String>,
        args: Value,
        cwd: impl Into<PathBuf>,
        builtin: bool,
    ) -> Self {
        Self {
            tool: tool.into(),
            args,
            cwd: cwd.into(),
            builtin,
            additional_paths: Vec::new(),
        }
    }

    /// 补充 WP04 无法从工具普通路径参数中提取的目标。
    pub fn with_additional_paths(mut self, paths: Vec<PathBuf>) -> Self {
        self.additional_paths = paths;
        self
    }

    /// 执行端使用同一准入适配器重新取当前绑定和 WP04 结论。
    pub fn current_view(
        &self,
        engine: &PermissionEngine,
        context: &LocalAdmissionContext<'_>,
        run_active: bool,
        run_cancelled: bool,
    ) -> Result<ActionView, DenyReason> {
        let (binding, decision) = self.evaluate(engine, context)?;
        Ok(ActionView {
            binding,
            run_active,
            run_cancelled,
            wp04_denied: decision.is_deny(),
        })
    }

    fn evaluate(
        &self,
        engine: &PermissionEngine,
        context: &LocalAdmissionContext<'_>,
    ) -> Result<(ApprovalBindingV3, PermissionDecision), DenyReason> {
        if !context.sandbox_allows || context.binding.run != context.binding.attempt.run {
            return Err(out_of_scope());
        }

        let root = WorkRoot::new(context.work_root)?;
        let cwd = root.resolve(&self.cwd)?;
        if !cwd.is_dir() {
            return Err(out_of_scope());
        }

        let mut args = self.args.clone();
        if args.get(PERMISSION_PATHS_ARG).is_some() {
            // 补充路径只通过宿主的 typed 字段进入规则请求。
            return Err(out_of_scope());
        }
        let mut request =
            PermissionRequest::from_tool_call_with(&self.tool, &args, &self.cwd, self.builtin);
        let privileged = request.action != ActionKind::Read;
        // 自定义工具和进程无法仅凭名称证明只读。
        if context.detached && (privileged || !request.builtin) {
            return Err(DenyReason::DetachedReadOnly);
        }
        let label = context.trust.label();
        if (privileged || !request.builtin)
            && matches!(label, TrustLabel::Unknown | TrustLabel::Untrusted)
        {
            return Err(DenyReason::UntrustedSource { label });
        }

        // WP04 的路径解析可能折叠词法组件。此处先核对参数，再保留请求中的词法路径供规则匹配。
        normalize_path_args(request.action, &root, &self.cwd, &mut args)?;
        if let Some(shell) = request.shell_analysis() {
            for command in &shell.subcommands {
                if command.words.iter().any(|word| {
                    has_parent_component(word)
                        || word
                            .split_once('=')
                            .is_some_and(|(_, value)| has_parent_component(value))
                }) || command
                    .redirections
                    .iter()
                    .any(|redirect| redirect.target.as_deref().is_some_and(has_parent_component))
                {
                    return Err(out_of_scope());
                }
            }
        }
        for path in &self.additional_paths {
            let raw = path.to_str().ok_or_else(out_of_scope)?;
            request.paths.push(checked_permission_path(&self.cwd, raw)?);
        }
        if request.action == ActionKind::Write && request.paths.is_empty() {
            return Err(out_of_scope());
        }

        let paths = root.resolve_all(&request.paths)?;
        let read_paths = root.resolve_all(&request.read_paths)?;
        let mut binding = context.binding.clone();
        binding.action = ActionDigest(canonical_json_digest(&json!({
            "tool": request.tool_name,
            "builtin": request.builtin,
            "action": request.action,
            "cwd": cwd,
            "paths": paths,
            "readPaths": read_paths,
            "args": args,
        })));
        binding.scope = ScopeDigest(canonical_json_digest(&json!({
            "root": root.canonical,
            "scope": context.binding.scope,
        })));

        let decision = engine.evaluate(&request);
        let decision = if !decision.is_deny()
            && request_floor_denial(
                &request,
                std::slice::from_ref(&root.canonical),
                engine.mode().is_bypass(),
            )
            .is_some()
        {
            PermissionDecision::Deny {
                reason: "Denied by the sensitive path policy".into(),
            }
        } else {
            engine.evaluate(&request)
        };
        Ok((binding, decision))
    }
}

/// Work 的当前宿主权限。binding 的 action 和 scope 由适配器重新绑定到规范化输入。
pub struct LocalAdmissionContext<'a> {
    pub work_root: &'a Path,
    pub binding: &'a ApprovalBindingV3,
    pub trust: TrustContext,
    pub detached: bool,
    pub sandbox_allows: bool,
    pub transport: ApprovalTransport,
}

/// 评估本地调用。WP04 的 Ask 只有在显式交互 transport 下才进入审批写线。
pub fn evaluate_local_admission(
    engine: &PermissionEngine,
    store: &mut ApprovalStoreV3,
    writer: &mut dyn WorkWriter,
    request: LedgerRequest,
    action: &TypedAction,
    context: &LocalAdmissionContext<'_>,
    expires_at: Deadline,
) -> Result<Admission, ApprovalV3Error> {
    if request.work_uid != context.binding.work {
        let reason = out_of_scope();
        store.audit_admission_denial(&reason);
        return Ok(Admission::Deny(reason));
    }
    let result = match action.evaluate(engine, context) {
        Err(reason) => Admission::Deny(reason),
        Ok((binding, decision)) => match decision {
            PermissionDecision::Deny { .. } => Admission::Deny(wp04_denial()),
            PermissionDecision::Ask { .. } if context.transport == ApprovalTransport::Headless => {
                Admission::Deny(DenyReason::HeadlessNoApprover)
            }
            PermissionDecision::Ask { .. } => {
                let pending =
                    store.begin_approval(writer, request.expected, request, binding, expires_at)?;
                Admission::Ask(pending.approval_id)
            }
            PermissionDecision::Allow { .. } => Admission::Allowed(execution_permit(binding, None)),
        },
    };
    if let Admission::Deny(reason) = &result {
        store.audit_admission_denial(reason);
    }
    Ok(result)
}

struct WorkRoot<'a> {
    input: &'a Path,
    canonical: PathBuf,
}

impl<'a> WorkRoot<'a> {
    fn new(input: &'a Path) -> Result<Self, DenyReason> {
        validate_path(input)?;
        if !input.is_absolute() {
            return Err(out_of_scope());
        }
        let canonical = input.canonicalize().map_err(|_| out_of_scope())?;
        validate_path(&canonical)?;
        if !canonical.is_dir() {
            return Err(out_of_scope());
        }
        Ok(Self { input, canonical })
    }

    fn resolve(&self, path: &Path) -> Result<PathBuf, DenyReason> {
        validate_path(path)?;
        if !path.is_absolute() {
            return Err(out_of_scope());
        }
        let relative = path
            .strip_prefix(self.input)
            .or_else(|_| path.strip_prefix(&self.canonical))
            .map_err(|_| out_of_scope())?;
        let mut resolved = self.canonical.clone();
        for component in relative.components() {
            resolved.push(component);
            match fs::symlink_metadata(&resolved) {
                Ok(metadata) if metadata.is_symlink() => {
                    resolved = resolved.canonicalize().map_err(|_| out_of_scope())?;
                    if !path_is_within(&self.canonical, &resolved, case_insensitive_filesystem()) {
                        return Err(out_of_scope());
                    }
                }
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(_) => return Err(out_of_scope()),
            }
        }
        validate_path(&resolved)?;
        Ok(resolved)
    }

    fn resolve_all(&self, paths: &[PathBuf]) -> Result<Vec<PathBuf>, DenyReason> {
        let mut resolved = paths
            .iter()
            .map(|path| self.resolve(path))
            .collect::<Result<Vec<_>, _>>()?;
        resolved.sort();
        resolved.dedup();
        Ok(resolved)
    }
}

fn normalize_path_args(
    action: ActionKind,
    root: &WorkRoot<'_>,
    cwd: &Path,
    args: &mut Value,
) -> Result<(), DenyReason> {
    match action {
        ActionKind::Read | ActionKind::Write => {
            for key in ["path", "file_path", "filePath", "notebook_path"] {
                if let Some(value) = args.get_mut(key) {
                    normalize_path_arg(root, cwd, value)?;
                }
            }
        }
        ActionKind::Mcp | ActionKind::Other => validate_custom_paths(root, cwd, args, false)?,
        ActionKind::Execute | ActionKind::Network => {}
    }
    Ok(())
}

fn validate_custom_paths(
    root: &WorkRoot<'_>,
    cwd: &Path,
    value: &Value,
    path_like: bool,
) -> Result<(), DenyReason> {
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                let key = key.to_ascii_lowercase();
                let path_like = ["path", "file", "dir", "cwd", "folder"]
                    .iter()
                    .any(|part| key.contains(part));
                validate_custom_paths(root, cwd, value, path_like)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                validate_custom_paths(root, cwd, item, path_like)?;
            }
        }
        Value::String(raw) if path_like => {
            // WP04 的路径启发式也可能命中普通参数。绑定仍保留扩展调用的精确值。
            root.resolve(&checked_permission_path(cwd, raw)?)?;
        }
        _ => {}
    }
    Ok(())
}

fn normalize_path_arg(
    root: &WorkRoot<'_>,
    cwd: &Path,
    value: &mut Value,
) -> Result<(), DenyReason> {
    let raw = value.as_str().ok_or_else(out_of_scope)?;
    let path = root.resolve(&checked_permission_path(cwd, raw)?)?;
    *value = Value::String(path.to_str().ok_or_else(out_of_scope)?.into());
    Ok(())
}

fn checked_permission_path(cwd: &Path, raw: &str) -> Result<PathBuf, DenyReason> {
    let text = raw.strip_prefix('@').unwrap_or(raw);
    validate_path(Path::new(text))?;
    // WP04 会展开 shell 的主目录变量，普通文件工具会将它们当成字面路径。
    if matches!(text.split(['/', '\\']).next(), Some("$HOME" | "${HOME}")) {
        return Err(out_of_scope());
    }
    Ok(resolve_permission_path(cwd, raw))
}

fn validate_path(path: &Path) -> Result<(), DenyReason> {
    let text = path.to_str().ok_or_else(out_of_scope)?;
    if text.trim().is_empty()
        || text.contains('\0')
        || text.contains("://")
        || (!cfg!(windows) && text.contains('\\'))
        || has_parent_component(text.trim().trim_start_matches('@'))
        || (!path.is_absolute() && matches!(path.components().next(), Some(Component::Prefix(_))))
    {
        return Err(out_of_scope());
    }
    Ok(())
}

fn has_parent_component(text: &str) -> bool {
    text.split(['/', '\\']).any(|part| part == "..")
}

fn out_of_scope() -> DenyReason {
    DenyReason::OutOfScope {
        message: "Action path, sandbox, or attempt is outside the Work scope".into(),
    }
}
