use super::*;
use kiana_session::personal_home::AgendaPreview;

impl Form {
    pub(in crate::app::work_tui) fn agenda(preview: AgendaPreview) -> Self {
        Self::new(
            "添加本机待办？",
            preview.summary.clone(),
            vec![Field::choices(
                "保存安排",
                "no",
                vec![("no".into(), "取消".into()), ("yes".into(), "确认".into())],
            )],
            Edit::Agenda(Box::new(preview)),
            None,
        )
    }
}
