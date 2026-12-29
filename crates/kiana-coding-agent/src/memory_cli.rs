//! Standalone commands for inspecting and maintaining persistent memory.

use kiana_config::settings::SettingsManager;
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_selectors::external_editor::{
    ExternalEditorOptions, ExternalEditorResult, edit_in_external_editor,
};
use kiana_session::memory_admin::{
    MemoryAdmin, MemoryAdminError, MemoryAuditView, MemoryEntryView, MemoryRebuildView,
    MemoryScope, MemoryScopeList, MemoryStatus, RecallAction, RecallState, format_audit,
    format_list, format_overview, format_rebuild, format_show, format_status,
};
use kiana_session::memory_config::resolve_memory_settings_for_session_with_override;
use serde_json::{Value, json};

use crate::package_manager_cli::{
    CommandSettingsOptions, PackageCommandOutcome, PackageCommandRuntimeOptions,
    create_command_settings_manager,
};

const USAGE: &str = "\
Usage: kiana memory [command]
  status [--json]
  list [--scope user|project|all] [--json]
  show <id> [--scope user|project|all] [--json]
  overview --scope user|project [--json]
  source <id>@<revision> --scope user|project [--json]
  edit <id> [--scope user|project]
  withhold <id> --scope user|project [--days N] [--json]
  resume <id> --scope user|project [--json]
  revalidate <id> --scope user|project [--json]
  rebuild [--scope user|project|all] [--force] [--json]
  audit [--scope user|project|all] [--limit N] [--json]";
const DEFAULT_AUDIT_LIMIT: usize = 20;

#[derive(Clone, Copy)]
enum Command<'a> {
    Help,
    Status,
    List(Option<MemoryScope>),
    Show(Option<MemoryScope>, &'a str),
    Overview(MemoryScope),
    Source(MemoryScope, &'a str),
    Edit(MemoryScope, &'a str),
    Recall(MemoryScope, &'a str, RecallAction),
    Rebuild(Option<MemoryScope>, bool),
    Audit(Option<MemoryScope>, usize),
}

impl<'a> Command<'a> {
    fn parse(args: &'a [String]) -> Option<(Self, bool)> {
        let mut args = args.iter().map(String::as_str);
        let name = args.next().unwrap_or("status");
        if matches!(name, "--help" | "-h") && args.len() == 0 {
            return Some((Self::Help, false));
        }
        if !matches!(
            name,
            "status"
                | "list"
                | "show"
                | "overview"
                | "source"
                | "edit"
                | "rebuild"
                | "audit"
                | "withhold"
                | "resume"
                | "revalidate"
        ) {
            return None;
        }
        if args.len() == 1
            && args
                .clone()
                .next()
                .is_some_and(|arg| matches!(arg, "--help" | "-h"))
        {
            return Some((Self::Help, false));
        }

        let change = matches!(name, "withhold" | "resume" | "revalidate");
        let id = if change || matches!(name, "show" | "edit" | "source") {
            Some(args.next().filter(|id| !id.starts_with('-'))?)
        } else {
            None
        };
        let mut scope = None;
        let mut json = false;
        let mut force = false;
        let mut limit = None;
        let mut days = None;
        while let Some(arg) = args.next() {
            match arg {
                "--scope" if scope.is_none() && name != "status" => {
                    scope = Some(match args.next()? {
                        "project" => Some(MemoryScope::Project),
                        "user" => Some(MemoryScope::User),
                        "all" if !change && name != "edit" => None,
                        _ => return None,
                    });
                }
                "--days" if days.is_none() && name == "withhold" => {
                    days = Some(args.next()?.parse::<u32>().ok().filter(|n| *n > 0)?);
                }
                "--json" if !json && name != "edit" => json = true,
                "--force" if !force && name == "rebuild" => force = true,
                "--limit" if limit.is_none() && name == "audit" => {
                    limit = Some(args.next()?.parse().ok()?)
                }
                _ => return None,
            }
        }
        let entry_scope = scope.unwrap_or(Some(MemoryScope::Project));
        let command = match name {
            "status" => Self::Status,
            "list" => Self::List(scope.flatten()),
            "show" => Self::Show(entry_scope, id?),
            "overview" => Self::Overview(scope??),
            "source" => Self::Source(scope??, id?),
            "edit" => Self::Edit(entry_scope?, id?),
            "withhold" => Self::Recall(scope??, id?, RecallAction::Withhold { days }),
            "resume" => Self::Recall(scope??, id?, RecallAction::Resume),
            "revalidate" => Self::Recall(scope??, id?, RecallAction::Revalidate),
            "rebuild" => Self::Rebuild(scope.flatten(), force),
            "audit" => Self::Audit(scope.flatten(), limit.unwrap_or(DEFAULT_AUDIT_LIMIT)),
            _ => return None,
        };
        Some((command, json))
    }
}

/// Handle arguments following `kiana memory`, writing output through the CLI runtime.
pub async fn handle_memory_command(
    args: Vec<String>,
    options: PackageCommandRuntimeOptions,
) -> PackageCommandOutcome {
    handle_memory_command_with_policy(args, options, SettingsLoadPolicy::default()).await
}

pub(crate) async fn handle_memory_command_with_policy(
    args: Vec<String>,
    options: PackageCommandRuntimeOptions,
    policy: SettingsLoadPolicy,
) -> PackageCommandOutcome {
    let output = options.output;
    let Some((command, json)) = Command::parse(&args) else {
        output.write_line_stderr(USAGE);
        return PackageCommandOutcome::FAILED;
    };
    if matches!(command, Command::Help) {
        output.write_line_stdout(USAGE);
        return PackageCommandOutcome::HANDLED;
    }

    let settings = match create_command_settings_manager(
        CommandSettingsOptions {
            cwd: options.cwd.clone(),
            agent_dir: options.agent_dir,
            project_trust_override: None,
            // Standalone memory commands use existing trust decisions without running
            // project extensions or persisting new trust decisions.
            use_saved_project_trust_only: true,
            extension_factories: options.extension_factories,
        },
        &output,
        policy,
    )
    .await
    {
        Ok(result) => result.settings_manager,
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            return PackageCommandOutcome::FAILED;
        }
    };
    let resolution =
        resolve_memory_settings_for_session_with_override(&settings, &options.cwd, None);
    let admin = MemoryAdmin::from_resolution(resolution, options.cwd, None);

    match execute(command, json, &admin, &settings).await {
        Ok(text) => {
            if !text.is_empty() {
                output.write_line_stdout(&text);
            }
            PackageCommandOutcome::HANDLED
        }
        Err(error) => {
            output.write_line_stderr(&format_error(command, &error));
            PackageCommandOutcome::FAILED
        }
    }
}

#[path = "memory_cli/home.rs"]
mod home;
#[path = "memory_cli/preference_scope.rs"]
mod preference_scope;

/// In raw terminal mode, leave external-editor ownership to the CLI.
pub(crate) async fn terminal(
    session: &kiana_session::AgentSession,
    args: &str,
) -> Result<String, String> {
    if matches!(
        args.split_whitespace().next(),
        Some("history" | "history-use" | "history-cancel" | "history-source")
    ) {
        return session.memory_history_command(args).await;
    }
    if args.starts_with("scope ") || args.starts_with("scope-check ") {
        return preference_scope::terminal_scope(session, args);
    }
    match args.trim() {
        "" => return Ok(home::home(session)),
        "on" => {
            let message = session.set_memory_enabled(true)?;
            session.refresh_memory();
            return Ok(message);
        }
        "off" => {
            let message = session.set_memory_enabled(false)?;
            session.refresh_memory();
            return Ok(message);
        }
        "undo" => return session.undo_last_memory(),
        _ => {}
    }
    let args: Vec<_> = args.split_whitespace().map(str::to_owned).collect();
    let (command, json) = Command::parse(&args).ok_or(USAGE)?;
    if matches!(command, Command::Edit(..)) {
        return Err("请在单独终端使用 kiana memory edit <编号> 打开外部编辑器。".into());
    }
    if matches!(command, Command::Help) {
        return Ok(format!(
            "{USAGE}\n终端界面使用 /memory check 检查其他记忆，选好范围再输入文字。\n在受信项目 Agent 中可用 /memory history、/memory history-use <预览码> 和 /memory history-cancel。"
        ));
    }
    if matches!(command, Command::Recall(..))
        && session.permission_mode() == Some(kiana_policy::PermissionMode::ReadOnly)
    {
        return Err("只读模式不能更改记忆的召回状态。".into());
    }
    if matches!(command, Command::Rebuild(..))
        && session.permission_mode() == Some(kiana_policy::PermissionMode::ReadOnly)
    {
        return Err("只读模式不能重建记忆。".into());
    }
    let output = execute(
        command,
        json,
        &session.memory_admin(),
        &session.settings_manager(),
    )
    .await
    .map_err(|e| format_error(command, &e))?;
    if matches!(command, Command::Recall(..)) {
        session.refresh_memory();
    }
    Ok(output)
}

async fn execute(
    command: Command<'_>,
    json: bool,
    admin: &MemoryAdmin,
    settings: &SettingsManager,
) -> Result<String, MemoryAdminError> {
    Ok(match command {
        Command::Help => USAGE.to_owned(),
        Command::Status => render(json, &admin.status()?, format_status, status_json),
        Command::List(scope) => {
            let scopes = admin.list(scope)?;
            render(json, scopes.as_slice(), format_list, list_json)
        }
        Command::Show(scope, id) => {
            let project = MemoryScope::Project;
            let (scope, entry) = match admin.show(scope.unwrap_or(project), id) {
                Err(MemoryAdminError::NotFound { .. }) if scope.is_none() => {
                    (MemoryScope::User, admin.show(MemoryScope::User, id)?)
                }
                result => (scope.unwrap_or(project), result?),
            };
            if json {
                kiana_json::stringify(&show_json(scope, &entry))
            } else {
                format_show(&entry)
            }
        }
        Command::Overview(scope) => {
            let audit = admin.overview(scope)?;
            if json {
                kiana_json::stringify(&json!({"scope":scope.as_str(),"overview":audit}))
            } else {
                format_overview(scope, &audit)
            }
        }
        Command::Source(scope, reference) => {
            let entry = admin.overview_source(scope, reference)?;
            if json {
                kiana_json::stringify(&show_json(scope, &entry))
            } else {
                format_show(&entry)
            }
        }
        Command::Recall(scope, id, action) => {
            let entry = admin.change_recall(scope, id, action)?;
            if json {
                let mut value = json!({"scope":scope.as_str(),"id":id,"revision":entry.revision});
                add_recall_state(&mut value, entry.recall);
                kiana_json::stringify(&value)
            } else {
                let message = match action {
                    RecallAction::Withhold { .. } => format!(
                        "{}。可用 /memory resume {id} --scope {} 恢复。",
                        entry.recall.label(),
                        scope.as_str()
                    ),
                    RecallAction::Resume => "已解除停用。原有有效期和复核条件仍适用。".to_owned(),
                    RecallAction::Revalidate => {
                        "已复核此条记忆，其他依赖项仍需分别复核。".to_owned()
                    }
                };
                format!("{} / {id}  {message}", scope.as_str())
            }
        }
        Command::Edit(scope, id) => edit_entry(admin, settings, scope, id).await?,
        Command::Rebuild(scope, force) => render_scopes(
            json,
            run_scopes(scope, |scope| admin.rebuild(scope, force))?,
            format_rebuild,
            rebuild_json,
        ),
        Command::Audit(scope, limit) => render_scopes(
            json,
            run_scopes(scope, |scope| admin.audit(scope, limit))?,
            |view| format_audit(view, limit),
            audit_json,
        ),
    })
}

fn format_error(command: Command<'_>, error: &MemoryAdminError) -> String {
    let MemoryAdminError::NotFound { scope, id } = error else {
        return error.to_string();
    };
    if matches!(command, Command::Show(None, _)) {
        return format!("Memory entry not found: {id} (all scopes).");
    }
    let other_scope = match scope {
        MemoryScope::Project => MemoryScope::User,
        MemoryScope::User => MemoryScope::Project,
    };
    format!(
        "Memory entry not found: {id} ({} scope). Try --scope {}.",
        scope.as_str(),
        other_scope.as_str()
    )
}

fn run_scopes<T>(
    scope: Option<MemoryScope>,
    mut run: impl FnMut(MemoryScope) -> Result<T, MemoryAdminError>,
) -> Result<Vec<T>, MemoryAdminError> {
    if let Some(scope) = scope {
        return Ok(vec![run(scope)?]);
    }
    let project = match run(MemoryScope::Project) {
        Ok(view) => Ok(view),
        Err(error @ MemoryAdminError::Absent { .. }) => Err(error),
        Err(error) => return Err(error),
    };
    match (project, run(MemoryScope::User)) {
        (Ok(project), Ok(user)) => Ok(vec![project, user]),
        (Ok(view), Err(MemoryAdminError::Absent { .. })) | (Err(_), Ok(view)) => Ok(vec![view]),
        (Err(project), Err(MemoryAdminError::Absent { .. })) => Err(project),
        (_, Err(error)) => Err(error),
    }
}

async fn edit_entry(
    admin: &MemoryAdmin,
    settings: &SettingsManager,
    scope: MemoryScope,
    id: &str,
) -> Result<String, MemoryAdminError> {
    let original = admin.entry_text(scope, id).map_err(|error| match error {
        MemoryAdminError::Absent { .. } => MemoryAdminError::NotFound {
            scope,
            id: id.to_owned(),
        },
        error => error,
    })?;
    let edited = edit_in_external_editor(ExternalEditorOptions {
        command: settings.get_external_editor_command(),
        content: original.clone(),
    })
    .await
    .map_err(|error| MemoryAdminError::EditorFailed(error.to_string()))?;
    let ExternalEditorResult::Complete { content } = edited else {
        return Err(MemoryAdminError::EditorFailed(String::new()));
    };
    // The shared editor removes one trailing newline and an optional BOM.
    let unmarked = kiana_core::text::strip_bom(&original);
    if content == unmarked.strip_suffix('\n').unwrap_or(&unmarked) {
        return Ok(String::new());
    }

    let current = admin.entry_text(scope, id).map_err(|error| match error {
        MemoryAdminError::NotFound { .. } | MemoryAdminError::Absent { .. } => {
            MemoryAdminError::PinnedEntryChanged
        }
        error => error,
    })?;
    if current != original {
        return Err(MemoryAdminError::PinnedEntryChanged);
    }
    let outcome = admin.replace_from_text(scope, id, &content)?;
    Ok(format!(
        "Updated memory entry {} (revision {}, {} scope).",
        outcome.id,
        outcome.revision,
        outcome.scope.as_str()
    ))
}

fn render<T: ?Sized>(
    json: bool,
    view: &T,
    text: impl FnOnce(&T) -> String,
    value: impl FnOnce(&T) -> Value,
) -> String {
    if json {
        kiana_json::stringify(&value(view))
    } else {
        text(view)
    }
}

fn render_scopes<T>(
    json: bool,
    views: Vec<T>,
    text: impl FnMut(&T) -> String,
    value: impl FnMut(&T) -> Value,
) -> String {
    if json {
        let mut values: Vec<_> = views.iter().map(value).collect();
        let result = if values.len() == 1 {
            values.pop().expect("one scope result")
        } else {
            Value::Array(values)
        };
        kiana_json::stringify(&result)
    } else {
        views.iter().map(text).collect::<Vec<_>>().join("\n")
    }
}

fn status_json(status: &MemoryStatus) -> Value {
    let scopes: Vec<_> = status
        .scopes
        .iter()
        .map(|scope| {
            json!({
                "scope": scope.scope.as_str(),
                "root": scope.root.to_string_lossy(),
                "exists": scope.exists,
                "revision": scope.revision,
                "entries": scope.entries,
                "summaryBytes": scope.summary_bytes,
            })
        })
        .collect();
    let writes = &status.writes;
    let mut sources = Vec::new();
    if writes.auto_approve_extraction {
        sources.push("extraction");
    }
    if writes.auto_approve_tool {
        sources.push("tool");
    }
    json!({
        "enabled": status.enabled,
        "autoExtract": status.auto_extract,
        "scopes": scopes,
        "writes": {
            "requireApproval": writes.require_approval,
            "rememberApproval": writes.remember_approval,
            "autoApproveSources": sources,
        },
        "diagnostics": status.diagnostics,
        "lastExtraction": status.last_extraction.as_ref().map(|view| json!({
            "status": view.status,
            "entriesWritten": view.entries_written,
            "unmergedUpdates": view.unmerged_updates,
            "watermarkMs": view.watermark_ms,
            "errors": view.errors,
        })),
    })
}

fn add_recall_state(value: &mut Value, state: RecallState) {
    if let Some(until) = state.withheld_until_ms {
        value["withheld"] = json!(true);
        value["withheldUntilMs"] = json!((until != 0).then_some(until));
    }
    if state.needs_review {
        value["requiresReverification"] = json!(true);
    }
}

fn list_json(scopes: &[MemoryScopeList]) -> Value {
    let scopes: Vec<_> = scopes
        .iter()
        .map(|scope| {
            let entries: Vec<_> = scope
                .entries
                .iter()
                .map(|entry| {
                    let mut item = json!({
                        "id": entry.id,
                        "name": entry.name,
                        "description": entry.description,
                        "type": entry.mtype,
                        "path": entry.path.to_string_lossy(),
                        "bytes": entry.bytes,
                    });
                    add_recall_state(&mut item, entry.recall);
                    item
                })
                .collect();
            json!({
                "scope": scope.scope.as_str(),
                "root": scope.root.to_string_lossy(),
                "exists": scope.exists,
                "revision": scope.revision,
                "entries": entries,
            })
        })
        .collect();
    json!({ "scopes": scopes })
}

fn show_json(scope: MemoryScope, entry: &MemoryEntryView) -> Value {
    let mut item = json!({
        "scope": scope.as_str(),
        "path": entry.path.to_string_lossy(),
        "bytes": entry.bytes,
        "entry": {
            "id": entry.id,
            "name": entry.name,
            "description": entry.description,
            "type": entry.mtype,
            "revision": entry.revision,
            "body": entry.body,
        },
    });
    add_recall_state(&mut item["entry"], entry.recall);
    if let Some(scope) = &entry.preference_scope {
        item["entry"]["preference_scope"] = json!(scope);
    }
    item
}

fn audit_json(view: &MemoryAuditView) -> Value {
    json!({
        "scope": view.scope.as_str(),
        "records": view.records,
    })
}

fn rebuild_json(view: &MemoryRebuildView) -> Value {
    json!({
        "scope": view.scope.as_str(),
        "changed": view.changed,
        "revision": view.revision,
        "entries": view.entries,
        "backup": view.backup.as_deref().map(std::path::Path::to_string_lossy),
    })
}
