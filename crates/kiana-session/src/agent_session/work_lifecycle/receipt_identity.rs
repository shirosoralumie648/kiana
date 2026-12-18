//! 在派工前预留回执所用的会话身份。多阶段任务按阶段分配，恢复任务保留原身份。

use crate::subagent::WorkRecord;

use super::WorkLaunch;

impl WorkLaunch {
    pub(super) fn reserve_worker_sessions(&mut self, record: &mut WorkRecord) -> Vec<String> {
        let new_session_id = || uuid::Uuid::new_v4().to_string();
        match self {
            Self::Fresh {
                runtime_options, ..
            } => {
                let worker = runtime_options
                    .session_id
                    .get_or_insert_with(new_session_id);
                record.worker_session_ids = vec![worker.clone()];
            }
            Self::Stages { definition, .. } => {
                record.worker_session_ids = definition
                    .stages
                    .iter()
                    .flatten()
                    .map(|_| new_session_id())
                    .collect();
            }
            Self::Resume { .. } => {}
        }
        record.worker_session_ids.clone()
    }
}
