//! Establish the session owner and persist the initial Work definition.

use super::*;

impl AgentSession {
    /// 用户直接创建一个零 Run 的 Work（`/work create` 的编程入口）。
    pub async fn create_work(
        &self,
        objective: impl Into<String>,
        acceptance_criteria: Vec<String>,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        self.create_work_with_contract(objective, acceptance_criteria, Vec::new(), Vec::new())
            .await
    }

    /// Creates a zero-Run Work with optional constraints, `must_not` clauses, and a
    /// structured [`crate::work_d0::intent::GoalContract`] persisted on the Work record.
    pub async fn create_work_with_contract(
        &self,
        objective: impl Into<String>,
        acceptance_criteria: Vec<String>,
        constraints: Vec<String>,
        must_not: Vec<String>,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        self.create_work_record(
            objective.into(),
            acceptance_criteria,
            constraints,
            must_not,
            "user",
        )
        .await
    }

    /// A new goal inferred by the personal PM retains the PM as its author.
    /// The prompt itself remains part of the user's Home transcript.
    pub(crate) async fn create_pm_work(
        &self,
        objective: String,
        criteria: Vec<String>,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        self.create_pm_work_with_contract(objective, criteria, Vec::new(), Vec::new())
            .await
    }

    pub(crate) async fn create_pm_work_with_contract(
        &self,
        objective: String,
        criteria: Vec<String>,
        constraints: Vec<String>,
        must_not: Vec<String>,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        if !self.on_pm_home() || self.execution_refusal().is_some() {
            return Err("PM Home is not available for delegation".into());
        }
        self.create_work_record(objective, criteria, constraints, must_not, "master-pm")
            .await
    }

    async fn create_work_record(
        &self,
        objective: String,
        acceptance_criteria: Vec<String>,
        constraints: Vec<String>,
        must_not: Vec<String>,
        created_by: &str,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        use crate::subagent::work::WorkStore as _;
        use crate::subagent::work_store::{WorkHeader, WorkLifecycle};
        use crate::work_d0::control::{ManualReviewContract, WorkControl};
        use crate::work_d0::intent::GoalContract;
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let objective = objective.trim();
        if objective.is_empty() {
            return Err("work objective must not be empty".to_string());
        }
        let constraints: Vec<String> = constraints
            .into_iter()
            .map(|item| item.trim().to_owned())
            .filter(|item| !item.is_empty())
            .collect();
        let must_not: Vec<String> = must_not
            .into_iter()
            .map(|item| item.trim().to_owned())
            .filter(|item| !item.is_empty())
            .collect();
        let goal_contract =
            GoalContract::from_work_spec(objective, &acceptance_criteria, &constraints, &must_not)
                .map_err(|error| error.to_string())?;
        let control = WorkControl {
            objective: Some(objective.to_string()),
            intent_revision: goal_contract.revision().0,
            protection: crate::work_d0::control::protection::prepare(
                &goal_contract,
                std::path::Path::new(&self.core.cwd),
            )?,
            manual_review_contract: ManualReviewContract::for_new_work(
                created_by,
                &acceptance_criteria,
                &constraints,
                &must_not,
                goal_contract.revision().0,
            ),
            goal_contract: Some(goal_contract),
            management: Some(crate::work_d0::control::management::Management::initial(
                objective,
                &acceptance_criteria,
                self.settings_manager()
                    .get_work_engagement_settings()
                    .project_pm_budget,
            )),
            ..WorkControl::default()
        };
        let session_id = self.core.with_session_mut(|manager| {
            manager
                .persist_work_owner()
                .map_err(|error| error.to_string())?;
            Ok::<_, String>(manager.get_session_id().to_owned())
        })?;
        let work_id = store
            .allocate_work_id(&session_id)
            .await
            .map_err(|error| error.to_string())?;
        let now = crate::subagent::work::WorkClock::now_ms(&crate::subagent::work::SystemWorkClock);
        let header = WorkHeader {
            revision: 1,
            owner_epoch: 1,
            reconciliation: Vec::new(),
            control,
            work_uid: crate::subagent::work_store::new_work_uid(),
            work_id,
            conversation_id: session_id.clone(),
            owner_conversation_id: session_id,
            reference_only: false,
            forked_from: None,
            objective: objective.to_string(),
            constraints,
            acceptance_criteria,
            default_profile: "general-purpose".to_string(),
            state: WorkLifecycle::Open,
            active_run_id: None,
            created_at_ms: now,
            updated_at_ms: now,
            created_by: created_by.to_string(),
            legacy_resumed_from: None,
            detached: false,
            runs: std::collections::BTreeMap::new(),
        };
        let (_, legacy_was_on) = self.core.work_focus_state();
        let header = store
            .create_work(header)
            .await
            .map_err(|error| error.to_string())?;
        self.core.record_known_work_uid(
            &header.owner_conversation_id,
            header.work_id,
            header.work_uid.clone(),
        );
        self.core.invalidate_work_scope();
        if legacy_was_on {
            // 新建 Work 后确定性关闭 LegacyChat（D4：legacy 仅显式且不遮蔽新 Work）。
            self.set_work_legacy(false);
        }
        Ok(header)
    }
}
