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

mod cases;
mod frozen;
use cases::{Case, cases};
use frozen::FrozenRun;

struct Pair {
    case: Case,
    baseline: String,
    revised: String,
}

fn library(v: &Version, tasks: &[Case]) -> Result<SkillCardLibrary, String> {
    let origin = v.origin.first().ok_or("修订缺少已验证来源。")?;
    if v.origin
        .iter()
        .any(|proof| tasks.iter().any(|case| case.id == proof.work))
    {
        return Err("留出任务不能参与规则提取。".into());
    }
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
            skill_task_id(&WorkUid(origin.work.clone())),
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
    Ok(library)
}

async fn answer(
    session: &AgentSession,
    v: &Version,
    task: &Case,
    system: &str,
) -> Result<String, String> {
    let core = &session.core;
    if Binding::current(core).as_ref() != Some(&v.binding) {
        return Err("评测期间模型或工具发生变化。".into());
    }
    let model = core.current_model().ok_or("请选择模型。")?;
    let signal = core.agent.signal().unwrap_or_default().child_token();
    let _guard = signal.clone().drop_guard();
    let context = Context {
        system_prompt: Some(format!(
            "{system}\nChoose an ordered subset of the available actions for this planning exercise. Use each at most once. Return only JSON like {{\"steps\":[\"action\"]}}."
        )),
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
            max_tokens: Some(2048),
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
    Ok(text)
}

pub(super) async fn evaluate(session: &AgentSession, v: &Version) -> Result<Score, String> {
    let tasks = cases(v.entry);
    let library = library(v, &tasks)?;
    let skill = v.entry.update().skill();
    let baseline = pmp::instructions(&[skill]);
    let revised = pmp::instructions_with(&[skill], &[(v.entry.update(), v.binding.detailed)]);
    if revised == baseline || !revised.contains(&v.rule()) {
        return Err("修订未能应用到内置条目。".into());
    }
    let mut pairs = Vec::new();
    for (i, case) in tasks.into_iter().enumerate() {
        // Alternate the order and never feed the first result into the other arm.
        let (a, b) = if i % 2 == 0 {
            (
                answer(session, v, &case, &baseline).await?,
                answer(session, v, &case, &revised).await?,
            )
        } else {
            let b = answer(session, v, &case, &revised).await?;
            (answer(session, v, &case, &baseline).await?, b)
        };
        pairs.push(Pair {
            case,
            baseline: a,
            revised: b,
        });
    }
    let id = v.id;
    let revision = v.revision();
    // The verifier borrows its sealed workspace and runner. Keep both arms
    // on the same blocking thread until their issuance records are checked.
    tokio::task::spawn_blocking(move || {
        tokio::runtime::Handle::current().block_on(score(library, id, revision, pairs))
    })
    .await
    .map_err(|_| "无法运行独立验证。")?
}

async fn score(
    mut library: SkillCardLibrary,
    id: u64,
    revision: String,
    pairs: Vec<Pair>,
) -> Result<Score, String> {
    let mut receipts = Vec::new();
    for Pair {
        case,
        baseline,
        revised,
    } in pairs
    {
        let frozen = library
            .get(id)
            .ok_or("无效的技能编号。")?
            .evaluation_revision();
        let a = FrozenRun::new(&case.id, "baseline", &baseline, case.expected, None)?;
        let b = FrozenRun::new(&case.id, "candidate", &revised, case.expected, Some(frozen))?;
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
        receipts.push(format!("{} · {} / {}", case.id, before.id, after.id));
    }
    let (fixed, broken) = library.get(id).ok_or("技能验证失效。")?.comparisons();
    Ok(Score {
        fixed,
        broken,
        tasks: receipts.len(),
        revision,
        receipts,
    })
}
