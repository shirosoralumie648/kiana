//! Optional local display preference. A successful frame, not a model turn,
//! starts the observation. Dismissing the document never picks a style.
use super::*;
use crate::terminal_ui::style::{Hint, Mint, wrap};
use kiana_session::personal_home::{
    ReportPreferenceAnswer as Answer, ReportPreferencePrompt, ReportStyle,
};
use kiana_tui::text::visible_width;

#[derive(Default)]
pub(super) struct BriefPrompt {
    pending: Option<String>,
    offer: Option<(String, ReportPreferencePrompt)>,
}

const ACTIONS: [(&str, &str, Answer); 5] = [
    ("精简", "brief", Answer::Save(ReportStyle::Brief)),
    ("均衡", "balanced", Answer::Save(ReportStyle::Balanced)),
    ("详细", "detailed", Answer::Save(ReportStyle::Detailed)),
    ("跳过", "skip", Answer::Skip),
    ("不再问", "decline", Answer::Decline),
];

impl Ui {
    pub(super) fn open_project_brief(&mut self, target: Option<&str>) -> Result<()> {
        let (text, owner) = self.session.desk_project_brief(target)?;
        self.go(Page::Document("Work   /   portfolio".into(), text));
        self.brief_prompt.pending = owner;
        Ok(())
    }

    pub(super) fn after_brief_paint(&mut self, cols: usize, rows: usize) {
        if cols < 40
            || rows < 15
            || self.approvals.active()
            || self.controls.is_some()
            || self.help.is_some()
            || self.ultra.visible()
            || self.cmd.is_some()
        {
            return;
        }
        if let Some(owner) = self.brief_prompt.pending.take()
            && let Ok(Some(prompt)) = self.session.after_desk_brief(&owner)
        {
            self.brief_prompt.offer = Some((owner, prompt));
        }
    }

    pub(super) fn answer_brief(&mut self, selection: &str) -> Result<()> {
        let (_, _, answer) = ACTIONS
            .iter()
            .find(|(_, name, _)| *name == selection)
            .ok_or("可选 brief、balanced、detailed、skip 或 decline。")?;
        let (owner, prompt) = self
            .brief_prompt
            .offer
            .as_ref()
            .ok_or("当前没有待处理的简报提示。")?;
        self.session
            .answer_brief_prompt(owner, prompt.revision, *answer)?;
        self.brief_prompt.offer = None;
        self.message = match answer {
            Answer::Save(style) => format!("本机汇报风格已保存 · {}", style.as_str()),
            Answer::Skip => "已跳过，七天内不会再提示。".into(),
            Answer::Decline => "已关闭简报样式提示。".into(),
        };
        Ok(())
    }
}

impl BriefPrompt {
    pub(super) fn lines(
        &self,
        t: Theme,
        w: usize,
        before: &mut Vec<String>,
        hits: &mut Hits<Target>,
    ) {
        let Some((_, prompt)) = &self.offer else {
            return;
        };
        for line in wrap(prompt.message, w) {
            before.push(t.ink(Hint, &line));
        }
        let mut menu = String::new();
        for (i, (label, _, _)) in ACTIONS.iter().enumerate() {
            let text = format!("{} {}  ", i + 1, label);
            let n = visible_width(&text);
            if visible_width(&menu) + n > w {
                before.push(t.ink(Mint, &menu));
                menu.clear();
            }
            hits.row(
                visible_width(&menu),
                before.len(),
                n,
                Target::BriefAnswer(i),
            );
            menu.push_str(&text);
        }
        before.push(t.ink(Mint, &menu));
    }
}

impl Ui {
    pub(super) fn choose_brief_answer(&mut self, index: usize) -> Result<()> {
        let choice = ACTIONS.get(index).ok_or("未找到这项偏好。")?;
        self.answer_brief(choice.1)
    }

    pub(super) fn brief_answer_key(&mut self, key: &str) -> Option<Result<()>> {
        self.brief_prompt.offer.as_ref()?;
        match key.as_bytes() {
            [n @ b'1'..=b'5'] => Some(self.choose_brief_answer(usize::from(*n - b'1'))),
            _ => None,
        }
    }
}
