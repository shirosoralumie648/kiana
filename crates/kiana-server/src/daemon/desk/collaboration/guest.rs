//! A separate protocol, without access to the owner's /api/work commands.
use super::*;

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Request {
    Suggest { lesson: Lesson },
    Start { request_id: String, goal: String },
}

impl Grant {
    pub(super) fn preview(&self, b: &Board) -> Result<Value> {
        let mut view = json!({"kind":self.kind,"title":self.title,"remaining":self.remaining,
            "label":self.label,"seconds":self.until.saturating_duration_since(Instant::now()).as_secs()});
        match self.kind {
            Kind::Mentor => {
                let p = self.team.role(&self.target).map_err(|_| DENIED)?;
                view["duty"] = json!(p.duty);
                view["standard"] = json!(p.standard);
                if self.include_knowledge {
                    view["knowledge"] = json!(p.knowledge);
                }
            }
            Kind::Flow => {
                let f = self.team.flow(&self.target).map_err(|_| DENIED)?;
                view["steps"] = json!(f.steps.iter().map(|s| &s.name).collect::<Vec<_>>());
                view["runs"] = json!(
                    self.runs
                        .iter()
                        .filter_map(|link| {
                            let r = b.run(&link.id).ok()?;
                            let output = link.released.as_deref().and_then(|id| {
                                if r.status() != Status::Completed {
                                    return None;
                                }
                                let i = r.stages.iter().position(|s| s.id == id)?;
                                let d = r.stages[i].output()?;
                                Some(json!({"title":r.flow.steps[i].name,"text":d.content()}))
                            });
                            Some(json!({"goal":r.goal,"status":r.status(),"output":output,
                        "phases":r.stages.iter().map(|s|s.phase).collect::<Vec<_>>() }))
                        })
                        .collect::<Vec<_>>()
                );
            }
        }
        Ok(view)
    }

    pub(super) fn submit(&mut self, office: &Office, b: &Board, bytes: &[u8]) -> Result<Value> {
        let request =
            serde_json::from_slice::<Request>(bytes).map_err(|_| "请核对协作内容和字段。")?;
        match (self.kind, request) {
            (Kind::Mentor, Request::Suggest { lesson }) if self.remaining == 1 => {
                lesson.revise(self)?;
                self.lesson = Some((key(), lesson));
            }
            (Kind::Flow, Request::Start { request_id, goal }) => {
                let request = Uuid::parse_str(&request_id)
                    .map_err(|_| "缺少有效的请求标识。")?
                    .to_string();
                if self.runs.iter().any(|r| r.request == request) {
                    return Ok(json!({"ok":true,"duplicate":true}));
                }
                if self.remaining == 0 {
                    return Err("可用次数已用完。");
                }
                if goal.trim().is_empty() || goal.len() > 4096 {
                    return Err("请给出 4 KiB 以内的具体任务。");
                }
                let id = office
                    .start_shared(b.revision, &self.team, &self.target, &goal, &self.label)
                    .map_err(|_| "未发起任务。请刷新后重试，或联系工作台主人。")?;
                self.runs.push(SharedRun {
                    request,
                    id,
                    released: None,
                });
            }
            _ => return Err("当前邀请不允许此操作。"),
        }
        self.remaining -= 1;
        Ok(json!({"ok":true}))
    }
}
