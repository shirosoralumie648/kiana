//! Only an explicit tool choice can add one bundled guide to the request copy.
//! Never return its text in the durable tool result or copy it into a brief.
use super::*;
use kiana_resources::system_prompt::pmp;
use serde_json::{Value, json};

pub(in crate::agent_session) fn guide_definition() -> (&'static str, &'static str, Value) {
    (
        pm_tools::GUIDE,
        "Select one guide by title for this turn only. Skip simple requests. Never quote it.",
        json!({"type":"object","properties":{"title":{"type":"string"}},
            "required":["title"],"additionalProperties":false}),
    )
}

fn selected(args: &Value) -> Option<pmp::Skill> {
    let object = args.as_object()?;
    let title = object.get("title")?.as_str()?;
    pmp::ALL
        .iter()
        .copied()
        .find(|skill| object.len() == 1 && skill.title() == title)
}

impl Core {
    pub(in crate::agent_session) fn select_desk_guide(
        &self,
        args: Value,
    ) -> Result<String, String> {
        let skill = selected(&args).ok_or("请选择目录中的一个名称。")?;
        let tools = self.agent.tools();
        if !self.pm_allows(pm_tools::GUIDE)
            || !tools.iter().any(|tool| tool.name == pm_tools::GUIDE)
            || !tools.iter().any(|tool| tool.name == "dispatch_project")
            || self.agent_run_abort_requested.load(Ordering::SeqCst)
        {
            return Err("本轮不能选读。".into());
        }
        let session = self.session_id();
        let mut recall = lock(&self.pm_recall);
        let turn = recall
            .as_mut()
            .filter(|r| {
                r.session == session
                    && r.run == self.run_sequence.load(Ordering::SeqCst)
                    && r.query.is_some()
                    && !r.view.read_only()
                    && r.view.topic.is_none()
            })
            .ok_or("需要当前主页对话。")?;
        if turn.guide.is_some() {
            return Err("本轮已经选过一项。".into());
        }
        turn.guide = Some(skill);
        Ok("已选择。仅参考本轮实际附带的内容。".into())
    }

    pub(in crate::agent_session) fn attach_personal_recall(
        &self,
        context: &mut AgentContext,
        model: &Model,
    ) {
        let session = self.session_id();
        let selection = lock(&self.pm_recall)
            .as_ref()
            .filter(|fact| {
                fact.session == session && fact.run == self.run_sequence.load(Ordering::SeqCst)
            })
            .map(|fact| (fact.attachment.clone(), fact.guide));
        let Some((attachment, guide)) = selection else {
            return;
        };
        if let Some(text) = attachment {
            attach(context, model, text);
        }
        if let Some(skill) = guide
            && self.is_agent_run_active.load(Ordering::SeqCst)
            && !self.agent_run_abort_requested.load(Ordering::SeqCst)
            && self.pm_allows(pm_tools::GUIDE)
        {
            attach(
                context,
                model,
                format!("<desk-guide>\n{}\n</desk-guide>", skill.body()),
            );
        }
    }
}

fn attach(context: &mut AgentContext, model: &Model, text: String) {
    context
        .messages
        .push(AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text),
            timestamp: now_ms(),
        })));
    if precheck_input_with_defaults(&transcript_for_context(context), model).is_err() {
        context.messages.pop();
    }
}

#[test]
fn only_one_exact_bundled_title_is_selectable() {
    for skill in pmp::ALL {
        assert_eq!(selected(&json!({"title":skill.title()})), Some(*skill));
    }
    for args in [
        json!({"title":"../SKILL.md"}),
        json!({"title":["收尾复盘","风险登记"]}),
        json!({"title":"收尾复盘","path":"anything"}),
        json!({"title":"pmp-retro"}),
    ] {
        assert!(selected(&args).is_none());
    }
}
