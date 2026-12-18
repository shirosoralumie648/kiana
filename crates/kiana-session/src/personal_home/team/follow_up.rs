//! An explicit handoff between completed tasks. The server chooses the text
//! from a pinned version. No client-supplied document, transcript, mentor
//! resource or project permission travels with it.
use super::*;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Source {
    pub run: String,
    pub step: String,
    pub attempt: u32,
    pub title: String,
    pub author: String,
    pub text: String,
}

impl Source {
    /// Removing an old run keeps the previously disclosed copy. While the
    /// original is available we can verify that both versions still agree.
    pub(super) fn verify(&self, board: &Board, next: &Run) -> Result<()> {
        let Ok(parent) = board.run(&self.run) else {
            return Ok(());
        };
        let i = parent.index(&self.step)?;
        let d = parent.stages.get(i).and_then(Stage::output);
        ensure(
            parent.team == next.team
                && parent.status() == Status::Completed
                && parent
                    .flow
                    .steps
                    .get(i)
                    .is_some_and(|s| s.name == self.title)
                && d.is_some_and(|d| {
                    d.attempt == self.attempt && d.author == self.author && d.content() == self.text
                }),
            "引用与原任务的交付版本不匹配。",
        )
    }
    pub(super) fn validate(&self, run: &Run) -> Result<()> {
        ensure(
            definition::slug(&self.run)
                && self.run != run.id
                && definition::slug(&self.step)
                && (1..=MAX_ATTEMPTS).contains(&self.attempt)
                && label(&self.title, 128)
                && label(&self.author, 96)
                && text(&self.text, MAX_TEXT)
                && run.flow.steps.iter().all(|s| s.project.is_empty()),
            "产物引用或后续流程无效。",
        )
    }
}

impl Board {
    pub(super) fn follow_up(
        &mut self,
        root: &Path,
        run: String,
        step: String,
        attempt: u32,
        target: (String, String),
        goal: String,
    ) -> Result<String> {
        let from = self.run(&run)?;
        let index = from.index(&step)?;
        let delivered = from.stages[index]
            .output()
            .filter(|d| d.attempt == attempt && from.status() == Status::Completed)
            .ok_or("请使用已完成任务的当前交付版本。")?;
        let source = Source {
            run,
            step,
            attempt,
            title: from.flow.steps[index].name.clone(),
            author: delivered.author.clone(),
            text: delivered.content().to_owned(),
        };
        let id = from.team.clone();
        let team = self.team(&id)?;
        let (role, flow) = target;
        ensure(text(&goal, 8192), "请写明后续任务目标。")?;
        let spec = match (role.is_empty(), flow.is_empty()) {
            (true, false) => {
                let spec = team.flow(&flow)?;
                ensure(
                    spec.steps.iter().all(|s| s.project.is_empty()),
                    "只能把产物交给本团队的文字流程。",
                )?;
                spec.clone()
            }
            (false, true) => team.direct(role, &goal, true, String::new(), vec![])?,
            _ => return Err("请选择一位成员或一个文字流程。".into()),
        };
        let id = self.launch(root, &id, spec, &goal)?;
        let next = self.run_mut(&id)?;
        next.origin = format!("沿用「{}」v{}", source.title, attempt);
        next.source = Some(source);
        Ok(id)
    }
}
