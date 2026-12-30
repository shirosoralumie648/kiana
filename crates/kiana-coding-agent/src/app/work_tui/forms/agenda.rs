use super::*;
use kiana_session::personal_home::AgendaPreview;
use std::cell::Cell;

#[derive(Clone)]
pub(super) struct Confirmation {
    preview: AgendaPreview,
    rendered: Cell<bool>,
    painted: Option<(usize, usize)>,
}

impl Confirmation {
    pub(super) fn submit(&self, ui: &mut Ui, save: bool) -> Result<()> {
        if save && self.painted.is_none() {
            return Err("请放大窗口看完整安排，再确认保存。".into());
        }
        ui.form = None;
        if save {
            let input = ui.draft().text.trim().to_owned();
            if !ui.submit_typed_agenda(&input, Some(&self.preview))? {
                return Err("草稿或工作台已变化，请重新核对。".into());
            }
        }
        Ok(())
    }
}

impl Form {
    // 记录本帧实际放得下的内容，直到屏幕完成绘制才可确认。
    pub(in crate::app::work_tui) fn agenda_fits(&self, fits: bool) -> bool {
        if let Edit::Agenda(confirm) = &self.edit {
            confirm.rendered.set(fits);
            return fits;
        }
        true
    }

    pub(in crate::app::work_tui) fn finish_agenda_paint(
        &mut self,
        size: (usize, usize),
        active: bool,
    ) {
        if let Edit::Agenda(confirm) = &mut self.edit {
            confirm.painted = (confirm.rendered.take() && active).then_some(size);
        }
    }

    pub(in crate::app::work_tui) fn check_agenda_size(&mut self, size: (usize, usize)) {
        if let Edit::Agenda(confirm) = &mut self.edit
            && confirm.painted != Some(size)
        {
            confirm.painted = None;
        }
    }

    pub(in crate::app::work_tui) fn agenda(preview: AgendaPreview) -> Self {
        Self::new(
            "添加本机待办？",
            preview.summary.clone(),
            vec![Field::choices(
                "保存安排",
                "no",
                vec![("no".into(), "取消".into()), ("yes".into(), "确认".into())],
            )],
            Edit::Agenda(Box::new(Confirmation {
                preview,
                rendered: Cell::new(false),
                painted: None,
            })),
            None,
        )
    }
}
