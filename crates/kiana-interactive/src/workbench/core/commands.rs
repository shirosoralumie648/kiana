use kiana_config::keybindings::work_keybinding_slash_equivalents;
use kiana_session_core::work_protocol::{
    commands::{
        ApprovalDecide, ApprovalDecision, ApprovalRevokeGrant, FocusRelease, FocusRenew, FocusUse,
        WorkCommand, WorkCommandRequest,
    },
    envelope::Request,
    errors::{ErrorCode, ProtocolError, SuggestedAction, UiError},
    foreground::{FocusResolution, ForegroundSnapshot},
    manifest,
    partitions::{
        DetailKind, DetailReadParams, InboxKind, MemoryCandidateState, PreviewRequest, ReadParams,
    },
};
use kiana_tui::sanitizer::sanitize_single_line;
use serde_json::{Map, Value};

use super::inbox::InboxView;
use super::layout::BoardContent;
use super::source::request;
use super::store::{Workbench, project_error};

const WP21_READ: &str =
    "docs/plans/plan/v2/WP21-control-plane-protocol.v2.md#67-读面分区分页与只读下钻";
const WP21_WRITE: &str =
    "docs/plans/plan/v2/WP21-control-plane-protocol.v2.md#68-写面统一命令幂等与-cas";
const WP15_COMMANDS: &str =
    "docs/plans/plan/v2/WP15-commands-tui.v2.md#命令映射tui-词汇--wp21-封闭枚举wp15-唯一真源";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalAction {
    Open,
    Board,
    List,
    Focus,
    CurrentRun,
    Link,
    Help,
    FocusCandidate(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandRoute {
    Local(LocalAction),
    Read(&'static [&'static str]),
    Detail(DetailKind),
    WriteMethod(&'static str),
    Approval(ApprovalDecision),
    Work(WorkCommand),
    Unconnected {
        phase: &'static str,
        doc_url: &'static str,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutedCommand<'a> {
    pub route: CommandRoute,
    pub args: Vec<&'a str>,
}

pub fn parse(input: &str) -> Result<Option<RoutedCommand<'_>>, UiError> {
    let mut words = input.split_whitespace();
    if words.next() != Some("/work") {
        return Ok(None);
    }
    let name = words.next().unwrap_or("");
    let mut args: Vec<_> = words.collect();
    let route = resolve(name, &mut args)?;
    Ok(Some(RoutedCommand { route, args }))
}

pub fn keybinding(id: &str) -> Option<CommandRoute> {
    if let Some(entry) = work_keybinding_slash_equivalents()
        .iter()
        .find(|entry| entry.id == id)
    {
        if let Some(index) = id.strip_prefix("app.work.focus.") {
            return Some(CommandRoute::Local(LocalAction::FocusCandidate(
                index.parse::<usize>().ok()?.checked_sub(1)?,
            )));
        }
        return parse(entry.slash_equivalent)
            .ok()
            .flatten()
            .map(|route| route.route);
    }
    let mut action = id.strip_prefix("app.work.")?.split('.');
    let name = action.next().filter(|name| !name.is_empty())?;
    let mut args = action.collect::<Vec<_>>();
    let route = resolve(name, &mut args).ok()?;
    args.is_empty().then_some(route)
}

pub fn candidate_focus_request(
    snapshot: &ForegroundSnapshot,
    content: &BoardContent,
    index: usize,
    expected_focus_epoch: u64,
    idempotency_key: String,
) -> Result<Request, ProtocolError> {
    if snapshot.focus != FocusResolution::Required || index >= 9 || idempotency_key.is_empty() {
        return Err(ProtocolError::new(ErrorCode::InvalidParams));
    }
    let candidates = content.focus_candidates(&snapshot.candidates);
    let candidate = candidates
        .get(index)
        .ok_or_else(|| ProtocolError::new(ErrorCode::NotFound))?;
    request(
        &idempotency_key,
        "focus.use",
        &FocusUse {
            work_uid: candidate.work_uid.clone(),
            expected_focus_epoch,
            idempotency_key: Some(idempotency_key.clone()),
        },
    )
}

fn resolve(name: &str, args: &mut Vec<&str>) -> Result<CommandRoute, UiError> {
    use CommandRoute::{Approval, Detail, Local, Read, Work, WriteMethod};
    use LocalAction::{Board, CurrentRun, Focus, Help, Link, List, Open};
    use WorkCommand::*;

    let next = args.first().copied().unwrap_or("");
    let mut consume_action = true;
    let route = match (name, next) {
        ("accept", _) => {
            return Err(usage(
                "acceptance_gate_required",
                "/work status",
                "action.open_acceptance_gate",
            ));
        }
        ("reject", _) => {
            return Err(usage(
                "request_change_required",
                "/work rework",
                "action.request_change",
            ));
        }
        ("acceptance", "close" | "reconcile") => Work(AcceptanceCloseOrReconcile),
        ("acceptance", "accept-unverified") => Work(AcceptanceAcceptUnverified),
        ("acceptance", "replan") => Work(AcceptanceReplan),
        ("plan", "diff") => Read(&["plan.diff"]),
        ("plan", "approve") => Work(PlanApprove),
        ("plan", "reject") => Work(PlanReject),
        ("plan", "force-accept") => Work(PlanForceAccept),
        ("plan", "change-goal") => Work(PlanChangeGoal),
        ("focus", "use") => WriteMethod("focus.use"),
        ("focus", "renew") => WriteMethod("focus.renew"),
        ("focus", "release") => WriteMethod("focus.release"),
        ("inbox", "read" | "--read") => WriteMethod("inbox.read"),
        ("inbox", "ack" | "--ack") => WriteMethod("inbox.ack"),
        ("receipts", "get") => Read(&["receipts.get"]),
        ("receipts", "detail") => Detail(DetailKind::Receipt),
        ("approvals", "detail") => Detail(DetailKind::Approval),
        ("facts", "correct") => Work(FactCorrect),
        ("facts", "invalidate") => blocked("S4", WP21_WRITE),
        ("budget", "top-up" | "--top-up" | "top-up-temporary") => Work(BudgetTopupTemporary),
        ("budget", "top-up-permanent") => Work(BudgetTopupPermanent),
        ("budget", "accept-partial" | "--accept-partial") => Work(BudgetAcceptPartial),
        ("budget", "wait" | "--wait") => Work(BudgetWait),
        ("budget", "release" | "--release") => blocked("S5", WP21_WRITE),
        ("memory", "approve") => Work(MemoryCandidatePromote),
        ("memory", "suppress") => Work(MemoryCandidateDiscard),
        ("memory", "delete" | "--search") => blocked("S5", WP21_WRITE),
        ("handoff", "generate") => blocked("S5", WP21_WRITE),
        ("grants", "revoke") => WriteMethod("approval.revoke_grant"),
        ("runs", "history" | "--all") => blocked("S4", WP21_READ),
        _ => {
            consume_action = false;
            match name {
                "" => Local(Open),
                "?" | "help" => Local(Help),
                "board" => Local(Board),
                "list" => Local(List),
                "runs" => Local(CurrentRun),
                "focus" => Local(Focus),
                "link" => Local(Link),
                "use" => WriteMethod("focus.use"),
                "status" => Read(&[
                    "work.header",
                    "plan.frontier",
                    "acceptance.get",
                    "budget.get",
                    "receipts.list",
                    "return_view.get",
                ]),
                "plan" => Read(&["plan.frontier"]),
                "acceptance" => Read(&["acceptance.get"]),
                "inbox" => Read(&["inbox.list"]),
                "approvals" => Read(&["foreground.snapshot", "inbox.list"]),
                "evidence" => Detail(DetailKind::Evidence),
                "receipts" => Read(&["receipts.list"]),
                "facts" => Read(&["facts.list"]),
                "budget" => Read(&["budget.get"]),
                "compile" => Read(&["compile.report"]),
                "subpm" => Read(&["sub_pm.tree"]),
                "handoff" => Read(&["handoff.get"]),
                "memory" => Read(&["memory_candidates.list"]),
                "return" => Read(&["return_view.get"]),
                "decisions" => Read(&["decisions.list"]),
                "audit" => Detail(DetailKind::Audit),
                "submit" => Work(AcceptanceSubmit),
                "verify" => Work(AcceptanceProve),
                "rework" => Work(ReviewRequestChange),
                "close" => Work(WorkArchive),
                "pause" => Work(RunPause),
                "resume" => Work(RunResume),
                "approve" | "deny" => {
                    if option(args, "--decision-seq")
                        .and_then(|value| value.parse::<u64>().ok())
                        .is_none()
                    {
                        return Err(usage(
                            "decision_seq_required",
                            "/work approvals",
                            "action.open_approvals",
                        ));
                    }
                    Approval(if name == "approve" {
                        ApprovalDecision::AllowOnce
                    } else {
                        ApprovalDecision::Deny
                    })
                }
                "create" => blocked("S1", WP21_WRITE),
                "grants" => blocked("S3", WP21_READ),
                "fork" | "contract" => blocked("S4", WP21_WRITE),
                "pin" | "unpin" | "workspace" | "recovery" | "portfolio" => {
                    blocked("S5", WP15_COMMANDS)
                }
                "run-now" | "abandon" | "schedule" | "profile" | "connector" | "model"
                | "integration" => blocked("S6", WP15_COMMANDS),
                _ => {
                    return Err(usage(
                        "unknown_work_command",
                        "/work help",
                        "action.work_help",
                    ));
                }
            }
        }
    };
    if consume_action {
        args.remove(0);
    }
    Ok(route)
}

fn option<'a>(args: &[&'a str], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|arg| *arg == name)
        .and_then(|index| args.get(index + 1).copied())
}

impl RoutedCommand<'_> {
    pub fn read_requests(
        &self,
        id: &str,
        focused_work: Option<&str>,
        panel_fields: &Map<String, Value>,
    ) -> Result<Vec<Request>, ProtocolError> {
        let mut fields = panel_fields.clone();
        let target = self
            .args
            .first()
            .copied()
            .filter(|arg| !arg.starts_with('-'));
        let mut work_uid = target.or(focused_work);
        match self.route {
            CommandRoute::Detail(kind) => {
                if let Some(target) = target {
                    fields.insert("id".into(), Value::String(target.into()));
                }
                if kind == DetailKind::Evidence && self.args.contains(&"--layer") {
                    let preview = match option(&self.args, "--layer") {
                        Some("1") => None,
                        Some("2") => Some(PreviewRequest::Text { max_bytes: 4096 }),
                        Some("3") => Some(PreviewRequest::Text {
                            max_bytes: if fields.get("cursor").and_then(Value::as_str).is_some() {
                                65_536
                            } else {
                                4096
                            },
                        }),
                        _ => return Err(ProtocolError::new(ErrorCode::InvalidParams)),
                    };
                    if let Some(preview) = preview {
                        fields.insert(
                            "view".into(),
                            serde_json::to_value(preview)
                                .map_err(|_| ProtocolError::new(ErrorCode::InvalidParams))?,
                        );
                    }
                }
            }
            CommandRoute::Read(["receipts.get"]) => {
                work_uid = focused_work;
                if let Some(target) = target {
                    fields.insert("receipt_id".into(), Value::String(target.into()));
                }
            }
            CommandRoute::Read(["memory_candidates.list"]) if self.args.contains(&"--pending") => {
                fields.insert(
                    "state".into(),
                    Value::String(MemoryCandidateState::Proposed.as_str().into()),
                );
            }
            CommandRoute::Read(["foreground.snapshot", "inbox.list"]) => {
                fields.insert(
                    "kind".into(),
                    Value::String(InboxKind::Approval.as_str().into()),
                );
                if !self.args.contains(&"--all") {
                    fields.entry("read").or_insert(Value::Bool(false));
                }
            }
            _ => {}
        }
        self.route.read_requests(id, work_uid, &fields)
    }

    pub fn prepare_method_write(
        &self,
        expected_focus_epoch: Option<u64>,
        idempotency_key: String,
    ) -> Result<PendingWrite, ProtocolError> {
        if idempotency_key.is_empty() {
            return Err(ProtocolError::new(ErrorCode::InvalidParams));
        }
        let target = || {
            self.args
                .first()
                .copied()
                .filter(|arg| !arg.starts_with('-'))
                .map(str::to_owned)
                .ok_or_else(|| ProtocolError::new(ErrorCode::InvalidParams))
        };
        let focus_epoch =
            || expected_focus_epoch.ok_or_else(|| ProtocolError::new(ErrorCode::InvalidParams));
        let key = || Some(idempotency_key.clone());
        let pending = match self.route {
            CommandRoute::WriteMethod("focus.use") => request(
                &idempotency_key,
                "focus.use",
                &FocusUse {
                    work_uid: target()?,
                    expected_focus_epoch: focus_epoch()?,
                    idempotency_key: key(),
                },
            ),
            CommandRoute::WriteMethod("focus.renew") => request(
                &idempotency_key,
                "focus.renew",
                &FocusRenew {
                    expected_focus_epoch: focus_epoch()?,
                    idempotency_key: key(),
                },
            ),
            CommandRoute::WriteMethod("focus.release") => request(
                &idempotency_key,
                "focus.release",
                &FocusRelease {
                    expected_focus_epoch: focus_epoch()?,
                    idempotency_key: key(),
                },
            ),
            CommandRoute::WriteMethod("inbox.read") => {
                InboxView::read_request(vec![target()?], idempotency_key)
            }
            CommandRoute::WriteMethod("inbox.ack") => {
                InboxView::ack_request(vec![target()?], idempotency_key)
            }
            CommandRoute::WriteMethod("approval.revoke_grant") => request(
                &idempotency_key,
                "approval.revoke_grant",
                &ApprovalRevokeGrant {
                    grant_id: target()?,
                    idempotency_key: key(),
                },
            ),
            CommandRoute::Approval(decision) => request(
                &idempotency_key,
                "approval.decide",
                &ApprovalDecide {
                    approval_id: target()?,
                    decision_seq: option(&self.args, "--decision-seq")
                        .and_then(|seq| seq.parse().ok())
                        .ok_or_else(|| ProtocolError::new(ErrorCode::InvalidParams))?,
                    decision,
                    scope: None,
                    reason: option(&self.args, "--reason").map(str::to_owned),
                    idempotency_key: key(),
                },
            ),
            CommandRoute::Unconnected { .. } => {
                return Err(ProtocolError::new(ErrorCode::FeatureDeferred));
            }
            _ => return Err(ProtocolError::new(ErrorCode::InvalidParams)),
        }?;
        let label = format!(
            "{} · {}",
            pending.method,
            self.args.first().copied().unwrap_or("")
        );
        Ok(PendingWrite {
            label: sanitize_single_line(label.trim_end_matches(" · ")),
            request: pending,
        })
    }
}

fn blocked(phase: &'static str, doc_url: &'static str) -> CommandRoute {
    CommandRoute::Unconnected { phase, doc_url }
}

fn usage(reason: &str, redirect: &str, label_key: &str) -> UiError {
    let mut error = project_error(&ProtocolError::new(ErrorCode::InvalidParams), "");
    error.reason = reason.into();
    error.suggested_action = Some(SuggestedAction {
        command: redirect.into(),
        label_key: label_key.into(),
    });
    error
}

impl CommandRoute {
    pub fn availability(self, features: &[String]) -> Self {
        match self {
            Self::Read(["sub_pm.tree"])
                if !features.iter().any(|feature| feature == "sub_pm.tree") =>
            {
                blocked("S5", WP21_READ)
            }
            _ => self,
        }
    }

    pub fn unconnected_label(self) -> Option<String> {
        match self {
            Self::Unconnected { phase, doc_url } => {
                Some(format!("Unconnected · {phase} · {doc_url}"))
            }
            _ => None,
        }
    }

    /// Collect a read route's validated requests. The host supplies panel-specific
    /// fields such as the selected run, cached ETag or evidence preview settings.
    pub fn read_requests(
        self,
        id: &str,
        work_uid: Option<&str>,
        fields: &Map<String, Value>,
    ) -> Result<Vec<Request>, ProtocolError> {
        match self {
            Self::Read(methods) => methods
                .iter()
                .map(|&method| {
                    let spec = &manifest()["methods"][method];
                    let shape = &manifest()["types"][spec["request"].as_str().unwrap_or_default()];
                    let mut params = fields
                        .iter()
                        .filter(|(field, _)| shape["properties"].get(*field).is_some())
                        .map(|(field, value)| (field.clone(), value.clone()))
                        .collect::<Map<_, _>>();
                    if shape["properties"].get("work_uid").is_some() {
                        params.insert(
                            "work_uid".into(),
                            Value::String(
                                work_uid
                                    .filter(|uid| !uid.is_empty())
                                    .ok_or_else(|| ProtocolError::new(ErrorCode::InvalidParams))?
                                    .into(),
                            ),
                        );
                    }
                    request(format!("{id}:{method}"), method, &params)
                })
                .collect(),
            Self::Detail(kind) => {
                let detail_id = fields
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| ProtocolError::new(ErrorCode::InvalidParams))?;
                let view = fields
                    .get("view")
                    .cloned()
                    .map(serde_json::from_value::<PreviewRequest>)
                    .transpose()
                    .map_err(|_| ProtocolError::new(ErrorCode::InvalidParams))?;
                let page: ReadParams = serde_json::from_value(Value::Object(fields.clone()))
                    .map_err(|_| ProtocolError::new(ErrorCode::InvalidParams))?;
                if let Some(view) = &view {
                    view.validate(page.cursor.is_some())
                        .map_err(ProtocolError::new)?;
                }
                let params = DetailReadParams {
                    kind,
                    id: detail_id.into(),
                    view,
                    page,
                };
                Ok(vec![request(id, "detail.read", &params)?])
            }
            Self::Unconnected { .. } => Err(ProtocolError::new(ErrorCode::FeatureDeferred)),
            _ => Err(ProtocolError::new(ErrorCode::InvalidParams)),
        }
    }

    pub fn prepare_work_write(
        self,
        mut params: WorkCommandRequest,
    ) -> Result<PendingWrite, ProtocolError> {
        let Self::Work(command) = self else {
            return Err(ProtocolError::new(ErrorCode::InvalidParams));
        };
        params.command = command;
        params.validate().map_err(ProtocolError::new)?;
        let revision = params
            .expected_revision
            .ok_or_else(|| ProtocolError::new(ErrorCode::InvalidParams))?;
        if matches!(
            command,
            WorkCommand::PlanApprove
                | WorkCommand::PlanReject
                | WorkCommand::PlanForceAccept
                | WorkCommand::PlanChangeGoal
        ) && params.expected_graph_rev.is_none()
        {
            return Err(ProtocolError::new(ErrorCode::InvalidParams));
        }
        Ok(PendingWrite {
            label: sanitize_single_line(&format!(
                "{} · Revision {revision} · {}",
                params.work_uid,
                command.as_str()
            )),
            request: request(&params.idempotency_key, "work.command", &params)?,
        })
    }
}

pub struct PendingWrite {
    label: String,
    request: Request,
}

impl PendingWrite {
    pub fn label(&self) -> &str {
        &self.label
    }

    pub async fn confirm(self, workbench: &Workbench) -> Result<Value, ProtocolError> {
        workbench.command(self.request).await
    }
}
