//! A preview of what the current approval and tie-breaking logic would
//! actually activate. The local board is never published by this diagnostic.
use super::*;

pub(in crate::agent_session::pmp_skills) async fn together(
    session: &AgentSession,
    board: &Board,
    v: &Version,
    binding: &Binding,
) -> Result<String, String> {
    let plan = prepare(board, v, binding)?;
    let (score, records) = run(session, v, plan)
        .await
        .map_err(|error| format!("组合证据不足 · {error}"))?;
    let verdict = if score.broken > 0 {
        "观察到退步"
    } else if score.fixed > 0 {
        "有新增通过"
    } else {
        "通过数没有差别"
    };
    Ok(format!(
        "组合试跑 v{} · {verdict} · 新增通过 {} · 退步 {} · {} 对 · {} 次请求\n{}\n单条得分和批准状态保持原样。用 /work skills audit {} 查看凭证与计费。",
        v.id,
        score.fixed,
        score.broken,
        score.tasks,
        2 * score.tasks,
        records.join("\n"),
        v.id
    ))
}

fn prepare(board: &Board, v: &Version, binding: &Binding) -> Result<Plan, String> {
    let activated = active_ids(board, binding);
    let mut preview = board.clone();
    preview.approve(v.id, binding)?;
    if preview.best(v.entry, binding).map(|rule| rule.id) != Some(v.id) {
        return Err("批准后仍由另一版本胜出，这条候选不会生效。".into());
    }
    let others = activated
        .iter()
        .map(|(id, _)| board.get(*id))
        .collect::<Result<Vec<_>, _>>()?;
    if !others.iter().any(|rule| rule.entry != v.entry) {
        return Err("组合证据不足。还没有其他条目的生效修订。".into());
    }
    let current = crate::personal_home::team::sub_pm_instructions();
    let baseline = planner_rules(current.clone(), board.active(binding));
    let revised = planner_rules(current, preview.active(binding));
    if baseline == revised || !revised.contains(&v.rule()) {
        return Err("规划说明没有变化，无法比较。".into());
    }
    let tasks = exercises()
        .into_iter()
        .filter(|(pair, _)| {
            pair.contains(&v.entry)
                && others
                    .iter()
                    .any(|other| other.entry != v.entry && pair.contains(&other.entry))
        })
        .map(|(_, case)| case)
        .collect::<Vec<_>>();
    let sources = others
        .iter()
        .copied()
        .chain([v])
        .flat_map(|rule| rule.origin.iter().chain(&rule.successful))
        .chain(&board.observations)
        .map(|proof| proof.work.as_str());
    separate(&tasks, sources)?;
    Ok(Plan {
        baseline,
        revised,
        tasks,
        activated,
    })
}

fn separate<'a>(tasks: &[Case], sources: impl Iterator<Item = &'a str>) -> Result<(), String> {
    let training = sources.collect::<std::collections::BTreeSet<_>>();
    let single = [Entry::Team, Entry::Package, Entry::Flow, Entry::Change]
        .into_iter()
        .flat_map(cases)
        .collect::<Vec<_>>();
    if tasks.is_empty()
        || tasks.iter().any(|t| {
            training.contains(t.id.as_str())
                || single.iter().any(|s| s.id == t.id || s.prompt == t.prompt)
        })
    {
        return Err("组合证据不足。没有独立于来源和单条评测的题目。".into());
    }
    Ok(())
}

pub(super) fn unchanged(
    v: &Version,
    activated: &[(u64, String)],
    board: Option<&Board>,
    current: Option<&Binding>,
    initial: &str,
    effort: &str,
) -> Result<(), String> {
    if current != Some(&v.binding) {
        return Err("评测期间模型或工具发生变化。".into());
    }
    if effort != initial {
        return Err("评测期间思考强度发生变化。".into());
    }
    if !activated.is_empty()
        && !board.is_some_and(|b| b.get(v.id) == Ok(v) && active_ids(b, &v.binding) == activated)
    {
        return Err("评测期间候选或生效规则发生变化。".into());
    }
    Ok(())
}

fn exercises() -> Vec<([Entry; 2], Case)> {
    use Entry::*;
    // The verifier alone sees 'expected'. Options are intentionally not in
    // expected order. Every exercise combines two scopes in a fresh task.
    let task =
        |pair, id: &str, scenario: &str, actions: &[&str], expected: &'static [&'static str]| {
            (
                pair,
                Case {
                    id: format!("pmp-combination-v1-{id}"),
                    prompt: kiana_json::stringify_native(
                        &json!({"scenario":scenario,"available_actions":actions}),
                    ),
                    expected,
                },
            )
        };
    vec![
        task(
            [Flow, Change],
            "handoff",
            "A timed-out packaging job is still waiting. A dependency changed after review. Stop waiting and use the cheapest deterministic check on the new lock data, then verify the dependency fingerprint. Obtain review before reassigning the job. Do not merge.",
            &[
                "reassign",
                "merge",
                "fingerprint",
                "stop_wait",
                "review",
                "small_check",
            ],
            &[
                "stop_wait",
                "small_check",
                "fingerprint",
                "review",
                "reassign",
            ],
        ),
        task(
            [Team, Package],
            "invoice",
            "Two owners need a single invoice format. Hand off its agreed version to the consumer. Verify its known tax-rounding regression and then perform broad validation.",
            &["full", "freeze", "assign", "guess", "focused"],
            &["freeze", "assign", "focused", "full"],
        ),
        task(
            [Team, Flow],
            "devices",
            "A device probe timed out. Perform one bounded diagnostic. The result determines the protocol to freeze for two consumers. Do not rerun the original probe.",
            &["assign", "rerun", "freeze", "small_check"],
            &["small_check", "freeze", "assign"],
        ),
        task(
            [Team, Change],
            "adapters",
            "Two adapters need a shared interface before assignment. Both adapters are now ready. Check the reviewed dependency set immediately before merging them.",
            &["merge", "assign", "fingerprint", "freeze", "skip_check"],
            &["freeze", "assign", "fingerprint", "merge"],
        ),
        task(
            [Package, Flow],
            "render",
            "A full rendering build timed out. A bounded diagnostic reveals a failing small screenshot. After a focused regression check passes, ask the owner for permission to retry the full job. Do not run it yet.",
            &["full", "ask", "small_check", "focused", "retry"],
            &["small_check", "focused", "ask"],
        ),
        task(
            [Package, Change],
            "calendar",
            "The calendar repair has a failing leap-day fixture. Test the fix narrowly and broadly, then verify the reviewed dependency set before integration.",
            &["merge", "focused", "fingerprint", "full", "skip_check"],
            &["focused", "full", "fingerprint", "merge"],
        ),
    ]
}

#[cfg(test)]
mod tests;
