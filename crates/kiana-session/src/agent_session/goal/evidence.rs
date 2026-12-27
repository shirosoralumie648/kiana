use super::*;
use tokio_util::sync::CancellationToken;

/// 路径看起来像测试文件吗（受保护路径的兜底判断）。
pub fn is_test_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/").to_lowercase();
    let name = normalized.rsplit('/').next().unwrap_or(&normalized);
    normalized.starts_with("tests/")
        || normalized.contains("/tests/")
        || normalized.starts_with("test/")
        || normalized.contains("/test/")
        || normalized.contains("/__tests__/")
        || normalized.contains("/testdata/")
        || name.starts_with("test_")
        || name.ends_with("_test.rs")
        || name.ends_with("_tests.rs")
        || name.ends_with("_test.go")
        || name.ends_with("_test.py")
        || name.contains(".test.")
        || name.contains(".spec.")
}

/// 解析 `git status --porcelain` 的输出为路径列表。
pub fn changed_paths(porcelain: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for line in porcelain.lines() {
        if line.len() < 4 {
            continue;
        }
        let rest = &line[3..];
        let path = rest.rsplit(" -> ").next().unwrap_or(rest).trim();
        let path = path.trim_matches('"');
        if !path.is_empty() {
            paths.push(path.to_string());
        }
    }
    paths
}

/// `changed` 里的受保护路径。基线脏文件不再永久跳过（改没改看 [[current_protected_violations]] 的指纹比较）。
pub fn protected_violations(state: &SessionGoalState, changed: &[String]) -> Vec<String> {
    let mut violations = Vec::new();
    for path in changed {
        if is_protected(state, path) && !violations.contains(path) {
            violations.push(path.clone());
        }
    }
    violations
}

pub struct GoalGitSnapshot {
    pub head: Option<String>,
    pub changed: Vec<String>,
}

#[expect(
    clippy::disallowed_methods,
    reason = "只读 git 快照，参数固定，不经 shell"
)]
pub(super) fn git_output(cwd: &Path, args: &[&str]) -> Option<String> {
    let output = match Command::new("git").arg("-C").arg(cwd).args(args).output() {
        Ok(output) => output,
        Err(error) => {
            kiana_core::tracing::debug!(
                target: "kiana::goal_state",
                "git {args:?} failed to start: {error}"
            );
            return None;
        }
    };
    if !output.status.success() {
        kiana_core::tracing::debug!(
            target: "kiana::goal_state",
            "git {args:?} exited with {:?}: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// 读当前 git 快照；不在 git 仓库里返回 None（那就按“没有自动检查”交辅助模型）。
pub fn goal_git_snapshot(cwd: &Path) -> Option<GoalGitSnapshot> {
    let head = git_output(cwd, &["rev-parse", "HEAD"])
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    let status = git_output(cwd, &["status", "--porcelain"])?;
    Some(GoalGitSnapshot {
        head,
        changed: changed_paths(&status),
    })
}

/// 持久化到会话条目的数据（带 schemaVersion）。
pub fn entry_data(state: &SessionGoalState) -> Result<Value, kiana_json::ParseError> {
    let mut data = serde_json::to_value(state).map_err(|error| {
        kiana_core::tracing::warn!(
            target: "kiana::goal_state",
            "{}: serialize failed: {error}",
            GOAL_STATE_ENTRY
        );
        kiana_json::ParseError::new(error.to_string())
    })?;
    if let Some(object) = data.as_object_mut() {
        object.insert("schemaVersion".to_string(), json!(SCHEMA_VERSION));
    }
    kiana_json::parse(&kiana_json::stringify(&kiana_json::sort_js_keys(&data))).inspect_err(
        |error| {
            kiana_core::tracing::warn!(
                target: "kiana::goal_state",
                "{}: encode failed: {error}",
                GOAL_STATE_ENTRY
            );
        },
    )
}

pub fn fold(entries: &[SessionEntry]) -> SessionGoalState {
    let mut state = SessionGoalState::default();
    for entry in entries {
        if let SessionEntry::Custom(custom) = entry {
            observe_entry(&mut state, &custom.custom_type, custom.data.as_ref());
        }
    }
    state
}

pub fn observe_entry(state: &mut SessionGoalState, custom_type: &str, data: Option<&Value>) {
    if custom_type != GOAL_STATE_ENTRY {
        return;
    }
    match decode_v1(data) {
        Ok(next) if next.revision >= state.revision => *state = next,
        Ok(_) => {}
        Err(reason) => kiana_core::tracing::warn!(
            target: "kiana::goal_state",
            "{}: {reason}",
            GOAL_STATE_ENTRY
        ),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GoalError {
    #[error("goal revision limit reached")]
    RevisionLimit,
    #[error("invalid goal state data")]
    Invalid,
    #[error("unsupported schemaVersion {0}")]
    UnsupportedVersion(u64),
    #[error("goal state encode failed: {0}")]
    Encode(#[source] kiana_json::ParseError),
    #[error("failed to persist goal state: {0}")]
    Persist(#[source] kiana_session_core::session_manager::SessionManagerError),
}
fn decode_v1(data: Option<&Value>) -> Result<SessionGoalState, GoalError> {
    let data = data
        .filter(|data| data.is_object())
        .ok_or(GoalError::Invalid)?;
    let version = data
        .get("schemaVersion")
        .and_then(Value::as_u64)
        .ok_or(GoalError::Invalid)?;
    if version != SCHEMA_VERSION {
        return Err(GoalError::UnsupportedVersion(version));
    }
    let state = SessionGoalState::deserialize(data).map_err(|_| GoalError::Invalid)?;
    if state.goal_id.trim().is_empty()
        || state.objective.trim().is_empty()
        || !(1..=MAX_GOAL_REVISION).contains(&state.revision)
    {
        return Err(GoalError::Invalid);
    }
    Ok(state)
}

impl AgentSession {
    pub fn goal_state(&self) -> SessionGoalState {
        self.core
            .with_session(|manager| fold(&manager.get_branch(None)))
    }

    /// 把新状态写进会话条目。
    pub fn save_goal_state(&self, state: SessionGoalState) -> Result<SessionGoalState, GoalError> {
        let mut state = state;
        let revision = state
            .revision
            .checked_add(1)
            .filter(|revision| *revision <= MAX_GOAL_REVISION)
            .ok_or(GoalError::RevisionLimit)?;
        state.revision = revision;
        state.updated_at = now_ms();
        let data = entry_data(&state).map_err(GoalError::Encode)?;
        self.with_session_manager_mut(|manager| {
            manager.append_custom_entry(GOAL_STATE_ENTRY, Some(data.clone()))
        })
        .map_err(GoalError::Persist)?;
        Ok(state)
    }
}

fn clip_text(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let clipped: String = text.chars().take(limit).collect();
    format!("{clipped}…（已截断）")
}

fn goal_records(session: &AgentSession) -> String {
    let messages = session.messages();
    let start = messages.len().saturating_sub(40);
    let mut out = String::new();
    for message in &messages[start..] {
        let text = match serde_json::to_value(message) {
            Ok(value) => kiana_json::stringify(&value),
            Err(error) => {
                kiana_core::tracing::warn!(
                    target: "kiana::goal_state",
                    "goal record serialize failed: {error}"
                );
                format!("{message:?}")
            }
        };
        out.push_str(&clip_text(&text, 1200));
        out.push('\n');
    }
    if out.is_empty() {
        out.push_str("（还没有会话记录）");
    }
    out
}

fn judge_prompt(
    session: &AgentSession,
    state: &SessionGoalState,
    requirement: &GoalRequirement,
    round_evidence: &[GoalEvidence],
) -> String {
    let cwd = session.session_cwd();
    let mut prompt = String::new();
    prompt.push_str("你是长期目标的验收助手。逐条判断下面这条要求是否已经被真实记录证明完成。\n");
    prompt.push_str("不要相信模型自己的声明，只看真实记录。\n\n");
    prompt.push_str(&format!("用户原始目标：{}\n", state.objective));
    prompt.push_str(&format!(
        "这一条要求：{} {}\n",
        requirement.id, requirement.text
    ));
    if !state.constraints.is_empty() {
        prompt.push_str(&format!("约束：{}\n", state.constraints.join("；")));
    }
    prompt.push_str(&format!(
        "受保护路径：{}\n",
        if state.protected_paths.is_empty() {
            "（无）".to_string()
        } else {
            state.protected_paths.join("、")
        }
    ));
    if !state.protected_violations.is_empty() {
        prompt.push_str(&format!(
            "受保护路径已被改动（不算完成）：{}\n",
            state.protected_violations.join("、")
        ));
    }
    prompt.push_str("\n上一轮的自动检查结果：\n");
    if state.last_evidence.is_empty() {
        prompt.push_str("（无）\n");
    }
    for item in &state.last_evidence {
        prompt.push_str(&format!(
            "- {} {}：{}\n",
            item.requirement_id,
            if item.passed { "通过" } else { "未通过" },
            clip_text(&item.detail, 600)
        ));
    }
    if !round_evidence.is_empty() {
        prompt.push_str("\n这一轮刚跑完的自动检查结果：\n");
        for item in round_evidence {
            prompt.push_str(&format!(
                "- {} {}：{}\n",
                item.requirement_id,
                if item.passed { "通过" } else { "未通过" },
                clip_text(&item.detail, 600)
            ));
        }
    }
    prompt.push_str("\n当前的 git 状态：\n");
    prompt.push_str(&goal_git_summary(state, Path::new(&cwd)));
    prompt.push_str("\n这一轮的真实记录：\n");
    prompt.push_str(&goal_records(session));
    prompt
        .push_str("\n\n只输出一个 JSON：{\"passed\": true 或 false, \"reason\": \"一句话说明\"}。");
    prompt
}

/// 对一条不能自动检查的要求，让辅助模型对照真实记录判断。
async fn judge_requirement(
    session: &AgentSession,
    state: &SessionGoalState,
    requirement: &GoalRequirement,
    token: &CancellationToken,
    round_evidence: &[GoalEvidence],
) -> (GoalEvidence, f64) {
    let round = state.round;
    let fallback = |detail: String| GoalEvidence {
        requirement_id: requirement.id.clone(),
        round,
        passed: false,
        source: GoalEvidenceSource::Manual,
        detail: format!("{MANUAL_EVIDENCE_PREFIX}{detail}"),
    };
    let Some(model) = session.model() else {
        return (
            fallback("没有可用模型，无法判断（用 /login 配置模型）。".to_string()),
            0.0,
        );
    };
    let prompt = judge_prompt(session, state, requirement, round_evidence);
    let context = Context {
        system_prompt: Some("只输出 JSON，不要解释。".to_string()),
        messages: vec![Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(prompt),
            timestamp: now_ms(),
        })],
        tools: None,
    };
    let signal = session
        .core
        .agent
        .signal()
        .unwrap_or_default()
        .child_token();
    let _guard = signal.clone().drop_guard();
    let options = SimpleStreamOptions {
        base: StreamOptions {
            signal: Some(signal),
            max_tokens: Some(1024),
            ..Default::default()
        },
        reasoning: ai_thinking_level(session.thinking_level()),
        ..Default::default()
    };
    let response = tokio::select! {
        _ = token.cancelled() => return (fallback("验收被取消，未完成判断。".to_string()), 0.0),
        response = session
            .model_runtime()
            .complete_simple(&model, &context, options.into()) => response,
    };
    let cost = response.usage.cost.total;
    if response.stop_reason != StopReason::Stop {
        return (fallback("辅助模型没有完成判断。".to_string()), cost);
    }
    let text = content_text_assistant(&response.content, "");
    match parse_judge(&text) {
        Some((passed, reason)) => (
            GoalEvidence {
                requirement_id: requirement.id.clone(),
                round,
                passed,
                source: GoalEvidenceSource::Manual,
                detail: format!("{MANUAL_EVIDENCE_PREFIX}{reason}"),
            },
            cost,
        ),
        None => (
            fallback(format!("辅助模型输出无法解析：{}", clip_text(&text, 200))),
            cost,
        ),
    }
}

fn parse_judge(text: &str) -> Option<(bool, String)> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end < start {
        return None;
    }
    let value: Value = kiana_json::parse(&text[start..=end]).ok()?;
    let passed = value.get("passed").and_then(Value::as_bool)?;
    let reason = value
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    Some((passed, reason))
}

async fn run_goal_check(
    session: &AgentSession,
    requirement: &GoalRequirement,
    check: &GoalCheck,
    round: u32,
    token: &CancellationToken,
) -> GoalEvidence {
    // 走会经过现有权限/审批的路径（不是用户亲手输入的 bash）；无 UI 时 fail-closed。
    let result = session
        .execute_bash_with_cancel(
            check.command.clone(),
            None,
            Some(ExecuteBashOptions {
                exclude_from_context: Some(true),
                ..Default::default()
            }),
            token.clone(),
        )
        .await;
    match result {
        Ok(result) => {
            let passed = !result.cancelled
                && result.exit_code == Some(0)
                && check
                    .expect_output
                    .as_deref()
                    .is_none_or(|needle| result.output.contains(needle));
            let detail = if result.cancelled {
                format!("自动检查被取消：`{}`", check.command)
            } else {
                format!(
                    "自动检查：`{}` 退出码 {:?}，输出：{}",
                    check.command,
                    result.exit_code,
                    clip_text(&result.output, 400)
                )
            };
            GoalEvidence {
                requirement_id: requirement.id.clone(),
                round,
                passed,
                source: GoalEvidenceSource::Auto,
                detail,
            }
        }
        Err(error) => GoalEvidence {
            requirement_id: requirement.id.clone(),
            round,
            passed: false,
            source: GoalEvidenceSource::Auto,
            detail: format!(
                "自动检查未获批准或未执行：{error}（命令：`{}`）",
                check.command
            ),
        },
    }
}

/// 这一轮的全部验收：能自动检查的真的重跑命令，不能的交给辅助模型。自动检查命令没经用户确认前不执行。返回（证据，辅助模型调用花费）。
pub async fn collect_goal_evidence(
    session: &AgentSession,
    state: &SessionGoalState,
    token: &CancellationToken,
) -> (Vec<GoalEvidence>, f64) {
    let mut auto: Vec<(usize, GoalEvidence)> = Vec::new();
    for (index, requirement) in state.requirements.iter().enumerate() {
        match &requirement.check {
            Some(check) if state.checks_confirmed => auto.push((
                index,
                run_goal_check(session, requirement, check, state.round, token).await,
            )),
            Some(check) => auto.push((
                index,
                GoalEvidence {
                    requirement_id: requirement.id.clone(),
                    round: state.round,
                    passed: false,
                    source: GoalEvidenceSource::Auto,
                    detail: format!("自动检查还没确认，未执行：`{}`", check.command),
                },
            )),
            None => {}
        }
    }
    let auto_evidence: Vec<GoalEvidence> = auto.iter().map(|(_, item)| item.clone()).collect();
    let mut cost = 0.0;
    let mut manual: Vec<(usize, GoalEvidence)> = Vec::new();
    for (index, requirement) in state.requirements.iter().enumerate() {
        if requirement.check.is_none() {
            let (item, spent) =
                judge_requirement(session, state, requirement, token, &auto_evidence).await;
            cost += spent;
            manual.push((index, item));
        }
    }
    let mut all = auto;
    all.extend(manual);
    all.sort_by_key(|(index, _)| *index);
    let mut evidence: Vec<GoalEvidence> = all.into_iter().map(|(_, item)| item).collect();
    if goal_git_snapshot(Path::new(&session.session_cwd())).is_none() {
        evidence.push(GoalEvidence {
            requirement_id: "__git__".to_string(),
            round: state.round,
            passed: false,
            source: GoalEvidenceSource::Manual,
            detail: format!(
                "{MANUAL_EVIDENCE_PREFIX}当前目录不是 git 仓库或 git 不可用，没有 git 状态可查；受保护路径改用文件指纹对比。"
            ),
        });
    }
    (evidence, cost)
}

/// 让模型把 `/goal <目标>` 拆成逐条可验收的要求，并为每条提议自动检查命令。
/// 模型不可用或输出解析失败时返回 None（调用方回退本地拆条）。返回（要求，调用花费）。
pub async fn draft_goal_requirements(
    session: &AgentSession,
    objective: &str,
    token: Option<&CancellationToken>,
) -> Option<(Vec<GoalRequirement>, f64)> {
    let model = session.model()?;
    let prompt = format!(
        "把下面这个长期目标拆成逐条可验收的要求，并为每条给出一条可以直接重跑的自动检查命令（没有合适的就给 null）。\n\
         保留用户原文和所有约束，不要漏掉约束。用户写了明确命令时优先用用户的命令。\n\
         如果检查的输出里必须有某段文字才算通过，用 expectOutput 写出来（没有就给 null）。\n\
         用户的目标：{objective}\n\n\
         只输出一个 JSON：{{\"requirements\": [{{\"text\": \"要求\", \"check\": \"命令或 null\", \"expectOutput\": \"输出里必须包含的文字或 null\"}}]}}。"
    );
    let context = Context {
        system_prompt: Some("只输出 JSON，不要解释。".to_string()),
        messages: vec![Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(prompt),
            timestamp: now_ms(),
        })],
        tools: None,
    };
    let signal = session
        .core
        .agent
        .signal()
        .unwrap_or_default()
        .child_token();
    let _guard = signal.clone().drop_guard();
    let options = SimpleStreamOptions {
        base: StreamOptions {
            signal: Some(signal),
            max_tokens: Some(2048),
            ..Default::default()
        },
        reasoning: ai_thinking_level(session.thinking_level()),
        ..Default::default()
    };
    let cancel = token.cloned().unwrap_or_default();
    let response = tokio::select! {
        _ = cancel.cancelled() => return None,
        response = session
            .model_runtime()
            .complete_simple(&model, &context, options.into()) => response,
    };
    let cost = response.usage.cost.total;
    if response.stop_reason != StopReason::Stop {
        return None;
    }
    parse_draft(&content_text_assistant(&response.content, ""))
        .map(|requirements| (requirements, cost))
}

pub fn parse_draft(text: &str) -> Option<Vec<GoalRequirement>> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end < start {
        return None;
    }
    let value: Value = kiana_json::parse(&text[start..=end]).ok()?;
    let items = value.get("requirements")?.as_array()?;
    let mut out: Vec<GoalRequirement> = Vec::new();
    for item in items {
        let Some(text) = item.get("text").and_then(Value::as_str) else {
            continue;
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let expect_output = item
            .get("expectOutput")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        let check = item
            .get("check")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|command| !command.is_empty())
            .map(|command| GoalCheck {
                command: command.to_string(),
                expect_output: expect_output.clone(),
            });
        out.push(GoalRequirement {
            id: format!("r{}", out.len() + 1),
            text: text.to_string(),
            check,
        });
    }
    (!out.is_empty()).then_some(out)
}
