//! A controlled comparison never enters the conversation, a worker's
//! history, the PM ledger or the user's files. The verdict comes from the
//! independent host suite. There is no model-based judge or tool execution.
use super::super::{content_text_assistant, helpers::ai_thinking_level, now_ms};
use super::*;
use crate::work_d0::WorkUid;
use crate::work_pm_v2::{
    skill_card::*,
    skill_trust::{TrustContext, TrustLabel},
};
use kiana_ai::types::{
    Context, Message, SimpleStreamOptions, StopReason, StreamOptions, UserContent, UserMessage,
    UserRole,
};
use sha2::{Digest, Sha256};

mod audit;
mod cases;
mod combination;
pub(super) use audit::{attempted, report};
pub(super) use combination::together;
mod frozen;
use cases::{Case, cases};
use frozen::FrozenRun;

const MAX_TOKENS: u64 = 2048;
const OUTPUT_FORMAT: &str = r#"Choose an ordered subset of the available actions for this planning exercise. Use each at most once. Return only JSON like {"steps":["action"]}."#;

struct Plan {
    baseline: String,
    revised: String,
    tasks: Vec<Case>,
    activated: Vec<(u64, String)>,
}

struct Answer {
    text: String,
    tokens: u64,
    billed: Option<f64>,
}

struct Pair {
    case: Case,
    baseline: Answer,
    revised: Answer,
}

fn library(v: &Version, tasks: &[Case]) -> Result<SkillCardLibrary, String> {
    let origin = v.origin.first().ok_or("修订缺少已验证来源。")?;
    if v.origin
        .iter()
        .any(|proof| tasks.iter().any(|case| case.id == proof.work))
    {
        return Err("留出任务不能参与规则提取。".into());
    }
    bound_library(v, tasks, &origin.work)
}

fn bound_library(v: &Version, tasks: &[Case], source: &str) -> Result<SkillCardLibrary, String> {
    let mut library =
        SkillCardLibrary::new(tasks.iter().map(|c| skill_task_id(&WorkUid(c.id.clone()))));
    let dep_fingerprint = Sha256::digest(v.revision().as_bytes()).into();
    let failure_kind = match v.entry {
        Entry::Package => FailureKind::Test,
        Entry::Change => FailureKind::Dependency,
        Entry::Flow => FailureKind::Timeout,
        Entry::Team => FailureKind::Contract,
    };
    let route = SkillRoute::new(
        [RouteCondition::Failure(failure_kind)],
        [RouteCondition::Failure(FailureKind::None)],
    )
    .map_err(|e| e.to_string())?;
    // Each library instance is private to one project and candidate.
    library
        .add_candidate(
            v.id,
            SkillScope::RepoScoped {
                repo_id: 1,
                dep_fingerprint,
            },
            route,
            skill_task_id(&WorkUid(source.to_owned())),
            StructuredOutcomeSignal {
                exit_code: 1,
                failure_kind,
                tool_kinds: vec![ToolKind::Test],
                outcome_delta_bp: 0,
                dependency_fingerprint_sha256: dep_fingerprint,
            },
            SkillEvidenceSource {
                trust: TrustContext::from_host(TrustLabel::Host),
                deterministic: DeterministicSignal::TestExit,
            },
        )
        .map_err(|e| e.to_string())?;
    library
        .bind_pmp_rule(v.id, v.entry.update(), v.binding.detailed)
        .map_err(|e| e.to_string())?;
    if let Some(plan) = &v.retention
        && plan
            .required
            .iter()
            .all(|id| tasks.iter().any(|case| &case.id == id))
    {
        library
            .require_holdouts(
                v.id,
                plan.required
                    .iter()
                    .map(|id| skill_task_id(&WorkUid(id.clone()))),
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(library)
}

async fn answer(
    session: &AgentSession,
    v: &Version,
    task: &Case,
    system: &str,
) -> Result<Answer, String> {
    let core = &session.core;
    if Binding::current(core).as_ref() != Some(&v.binding) {
        return Err("评测期间模型或工具发生变化。".into());
    }
    let model = core.current_model().ok_or("请选择模型。")?;
    let signal = core.agent.signal().unwrap_or_default().child_token();
    let _guard = signal.clone().drop_guard();
    let context = Context {
        system_prompt: Some(format!("{system}\n{OUTPUT_FORMAT}")),
        messages: vec![Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(task.prompt.clone()),
            timestamp: now_ms(),
        })],
        tools: None,
    };
    let options = SimpleStreamOptions {
        base: StreamOptions {
            signal: Some(signal),
            max_tokens: Some(MAX_TOKENS),
            ..Default::default()
        },
        reasoning: ai_thinking_level(core.agent.thinking_level()),
        ..Default::default()
    };
    let response = core
        .model_runtime
        .complete_simple(&model, &context, options.into())
        .await;
    if response.stop_reason != StopReason::Stop {
        return Err("留出任务请求未完成，本次对照作废。".into());
    }
    let text = content_text_assistant(&response.content, "");
    if text.len() > 32 * 1024 {
        return Err("评测响应过长。".into());
    }
    let cost = &response.usage.cost;
    Ok(Answer {
        text,
        tokens: response.usage.total_tokens,
        billed: (cost.total_from_provider == Some(true)
            && cost.total.is_finite()
            && cost.total >= 0.0)
            .then_some(cost.total),
    })
}

pub(super) fn case_rows(entry: Entry) -> Vec<(String, String, String)> {
    cases(entry)
        .into_iter()
        .map(|case| {
            let check = digest(&json!([
                case.prompt,
                case.expected,
                include_str!("trial/frozen.rs"),
                OUTPUT_FORMAT,
                MAX_TOKENS
            ]));
            (
                case.id,
                format!("{} · 通过条件 {}", case.prompt, case.expected.join(" → ")),
                check,
            )
        })
        .collect()
}

pub(super) fn retention_plan(
    v: &Version,
    rounds: u8,
    selected: &[usize],
) -> Result<RetentionPlan, String> {
    let rows = case_rows(v.entry);
    let selected: std::collections::BTreeSet<_> = selected.iter().copied().collect();
    if !(1..=3).contains(&rounds)
        || selected.is_empty()
        || selected.iter().any(|i| *i == 0 || *i > rows.len())
    {
        return Err("请指定 1–3 次和有效的题目编号。".into());
    }
    Ok(RetentionPlan {
        schema: 1,
        cases: rows
            .iter()
            .map(|(id, _, check)| (id.clone(), check.clone()))
            .collect(),
        rounds,
        required: selected
            .into_iter()
            .map(|i| rows[i - 1].0.clone())
            .collect(),
        started: false,
    })
}

pub(super) fn check_plan(v: &Version) -> Result<(), String> {
    if let Some(plan) = &v.retention {
        let rows = case_rows(v.entry);
        let actual: Vec<_> = rows.into_iter().map(|(id, _, check)| (id, check)).collect();
        if plan.schema != 1
            || plan.cases != actual
            || !(1..=3).contains(&plan.rounds)
            || plan.required.is_empty()
            || plan
                .required
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != plan.required.len()
            || plan
                .required
                .iter()
                .any(|id| !plan.cases.iter().any(|(case, _)| case == id))
        {
            return Err("保留项题集或判断条件已变化，证据不足，请重新冻结新批次。".into());
        }
    }
    Ok(())
}

pub(super) async fn evaluate(session: &AgentSession, v: &Version) -> Result<Score, String> {
    check_plan(v)?;
    let tasks = cases(v.entry);
    let skill = v.entry.update().skill();
    let baseline = pmp::instructions(&[skill]);
    let revised = pmp::instructions_with(&[skill], &[(v.entry.update(), v.binding.detailed)]);
    if revised == baseline || !revised.contains(&v.rule()) {
        return Err("修订未能应用到内置条目。".into());
    }
    run(
        session,
        v,
        Plan {
            baseline,
            revised,
            tasks,
            activated: vec![],
        },
    )
    .await
    .map(|(score, _)| score)
}

fn effort(session: &AgentSession) -> String {
    format!("{:?}", session.core.agent.thinking_level())
}

async fn run(
    session: &AgentSession,
    v: &Version,
    plan: Plan,
) -> Result<(Score, Vec<String>), String> {
    let library = library(v, &plan.tasks)?;
    let initial = effort(session);
    let spec = audit::Manifest::new(v, &plan, initial.clone());
    let mut journal = audit::Attempt::start(&Repository::for_core(&session.core), spec)?;
    let result = collect(session, v, plan, library, &mut journal, &initial).await;
    match result {
        Ok(score) => {
            let summary = journal.finish(&score)?;
            Ok((score, summary))
        }
        Err(error) => {
            let reason = if Binding::current(&session.core).as_ref() != Some(&v.binding) {
                "模型或工具发生变化"
            } else if error.contains("留出任务请求") {
                "模型请求未完成"
            } else if error.contains("过长") {
                "评测响应过长"
            } else if error.contains("思考") {
                "思考强度已变化"
            } else if error.contains("生效规则") {
                "生效规则已变化"
            } else {
                "独立验证或记录未完成"
            };
            journal.stop(reason)?;
            Err(error)
        }
    }
}

async fn collect(
    session: &AgentSession,
    v: &Version,
    plan: Plan,
    mut library: SkillCardLibrary,
    journal: &mut audit::Attempt,
    initial: &str,
) -> Result<Score, String> {
    let Plan {
        tasks,
        baseline,
        revised,
        activated,
    } = plan;
    let check = || {
        let board = if activated.is_empty() {
            None
        } else {
            Some(Repository::for_core(&session.core).read()?)
        };
        combination::unchanged(
            v,
            &activated,
            board.as_ref(),
            Binding::current(&session.core).as_ref(),
            initial,
            &effort(session),
        )
    };
    let mut receipts = Vec::new();
    let mut pairs = Vec::new();
    let id = v.id;
    for (i, case) in tasks.into_iter().enumerate() {
        check()?;
        let (first, second) = if i % 2 == 0 {
            (&baseline, &revised)
        } else {
            (&revised, &baseline)
        };
        let first = answer(session, v, &case, first).await?;
        check()?;
        let second = answer(session, v, &case, second).await?;
        check()?;
        let (baseline, revised) = if i % 2 == 0 {
            (first, second)
        } else {
            (second, first)
        };
        // Do not wait for later model requests before publishing this pair.
        let (next, verified) = tokio::task::spawn_blocking(move || {
            tokio::runtime::Handle::current().block_on(verify_pair(
                library,
                id,
                Pair {
                    case,
                    baseline,
                    revised,
                },
            ))
        })
        .await
        .map_err(|_| "独立验证被中断。")??;
        library = next;
        let receipt = format!(
            "{} · {} / {}",
            verified.task, verified.baseline.id, verified.candidate.id
        );
        pairs.push(verified.result()?);
        receipts.push(receipt);
        journal.pair(verified)?;
    }
    check()?;
    let (fixed, broken) = library.get(id).ok_or("技能验证失效。")?.comparisons();
    Ok(Score {
        fixed,
        broken,
        tasks: receipts.len(),
        receipts,
        pairs,
        revision: v.revision(),
    })
}

fn active_ids(board: &Board, binding: &Binding) -> Vec<(u64, String)> {
    [Entry::Team, Entry::Package, Entry::Flow, Entry::Change]
        .into_iter()
        .filter_map(|e| board.best(e, binding))
        .map(|v| (v.id, v.revision()))
        .collect()
}

async fn verify_pair(
    mut library: SkillCardLibrary,
    id: u64,
    pair: Pair,
) -> Result<(SkillCardLibrary, audit::CheckedPair), String> {
    let Pair {
        case,
        baseline,
        revised,
    } = pair;
    let frozen = library
        .get(id)
        .ok_or("无效的技能编号。")?
        .evaluation_revision();
    let a = FrozenRun::new(&case.id, "baseline", &baseline.text, case.expected, None)?;
    let b = FrozenRun::new(
        &case.id,
        "candidate",
        &revised.text,
        case.expected,
        Some(frozen),
    )?;
    let host_a = a.verifier();
    let host_b = b.verifier();
    let before = a.verify(&host_a).await?;
    let after = b.verify(&host_b).await?;
    library
        .record_verifier_trial(
            id,
            SkillTrialRun {
                verifier: &host_a,
                request: a.request(),
                receipt: &before,
            },
            SkillTrialRun {
                verifier: &host_b,
                request: b.request(),
                receipt: &after,
            },
        )
        .map_err(|e| e.to_string())?;
    Ok((
        library,
        audit::CheckedPair {
            task: case.id,
            baseline: before,
            candidate: after,
            tokens: [baseline.tokens, revised.tokens],
            billed: [baseline.billed, revised.billed],
            deviations: [
                frozen::deviation(&baseline.text, case.expected),
                frozen::deviation(&revised.text, case.expected),
            ],
        },
    ))
}
