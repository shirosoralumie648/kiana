//! Only interchangeable read-only workers compete automatically. An explicit
//! role, higher authority, a model change or too little evidence wins over a hint.
use super::{AgentSession, Row, TaskKind};
use crate::agent_definition::AgentDefinitionSource;
use kiana_pm_core::{Outcome, recent_rate};

impl AgentSession {
    pub(crate) async fn recommend_worker(&self, brief: &str) -> Option<&'static str> {
        let kind = TaskKind::classify(brief);
        // Never redirect a request that needs a writable executor.
        if kind != TaskKind::Research
            || !["只读", "不修改", "read-only", "read only"]
                .iter()
                .any(|s| brief.to_lowercase().contains(s))
        {
            return None;
        }
        let candidates = ["explore", "reviewer"];
        let mut models = Vec::new();
        for name in candidates {
            let definition = self.load_subagent_definition(name).ok()?;
            if definition.source != AgentDefinitionSource::Builtin || !definition.is_read_only() {
                return None;
            }
            let model = self.resolve_subagent_model(&definition).ok()?;
            models.push(format!("{}/{}", model.provider, model.id));
        }
        let rows = self.history_rows().await.ok()?;
        rank(&rows, kind, candidates, &models)
    }
}

fn rank(
    rows: &[Row],
    kind: TaskKind,
    candidates: [&'static str; 2],
    models: &[String],
) -> Option<&'static str> {
    let scores: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let index = candidates.iter().position(|&agent| agent == row.agent)?;
            if row.model != *models.get(index)? {
                return None;
            }
            Some(Outcome {
                project: "local".into(),
                device: row.agent.clone(),
                kind: row.kind,
                passed: row.passed?,
            })
        })
        .collect();
    let [first, second] = candidates;
    let a = recent_rate(&scores, "local", first, kind)?;
    let b = recent_rate(&scores, "local", second, kind)?;
    match (a.passed * b.total).cmp(&(b.passed * a.total)) {
        std::cmp::Ordering::Greater => Some(first),
        std::cmp::Ordering::Less => Some(second),
        std::cmp::Ordering::Equal => None,
    }
}

#[test]
fn compare_only_the_same_task_and_current_model() {
    let candidates = ["explore", "reviewer"];
    let models = ["provider/model".to_string(), "provider/model".to_string()];
    let mut rows: Vec<Row> = vec![];
    let pick = |rows: &[Row]| rank(rows, TaskKind::Research, candidates, &models);
    for i in 0..3 {
        for agent in candidates {
            rows.push(Row {
                device: "local",
                agent: agent.to_string(),
                model: models[0].clone(),
                kind: TaskKind::Research,
                run_id: format!("{agent}-{i}"),
                receipt: Some(format!("{agent}-{i}-receipt")),
                passed: Some(agent == "reviewer" || i == 1),
                failure: None,
                reworks: 0,
                elapsed_ms: 20,
                tokens: 120,
                finished_at_ms: i,
            });
        }
        if i < 2 {
            assert_eq!(pick(&rows), None);
        }
    }
    assert_eq!(pick(&rows), Some("reviewer"));
    rows[0].model = "other".into();
    assert_eq!(pick(&rows), None);
    rows[0].model.clone_from(&models[0]);
    rows[0].kind = TaskKind::Edit;
    assert_eq!(pick(&rows), None);
    rows.clear();
    assert_eq!(pick(&rows), None);
}
