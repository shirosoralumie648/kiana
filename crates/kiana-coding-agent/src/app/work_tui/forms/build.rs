use super::*;

fn projects(t: &Team) -> Vec<(String, String)> {
    std::iter::once((String::new(), "仅交付文字".to_owned()))
        .chain(t.projects.iter().map(|p| (p.clone(), p.clone())))
        .collect()
}
fn roles(t: &Team) -> Result<Vec<(String, String)>> {
    if t.roles.is_empty() {
        return Err("请在 F5 添加第一位成员。".into());
    }
    Ok(t.roles
        .iter()
        .map(|p| (p.id.clone(), p.name.clone()))
        .collect())
}
impl Form {
    pub(in crate::app::work_tui) fn running_reply(ticket: projects::Ticket) -> Self {
        Self::new(
            "追加要求",
            "仅发给当前任务。按 Enter 核对后再发送，Esc 放弃。",
            vec![Field::text("留言", "")],
            Edit::RunningReply(Box::new(ticket)),
            None,
        )
    }

    pub fn follow_up(team: &Team, r: &Run, index: usize, d: &Delivery) -> Result<Self> {
        if d.superseded || r.status() != Status::Completed {
            return Err("请选择已完成任务的当前交付版本。".into());
        }
        let mut targets = roles(team)?
            .into_iter()
            .map(|(id, name)| (format!("role/{id}"), format!("成员 · {name}")))
            .collect::<Vec<_>>();
        targets.extend(
            team.flows
                .iter()
                .filter(|f| f.steps.iter().all(|s| s.project.is_empty()))
                .map(|f| (format!("flow/{}", f.id), format!("流程 · {}", f.name))),
        );
        let step = &r.flow.steps[index];
        Ok(Self::new(
            "用产物继续",
            format!(
                "将「{}」v{} 的交付稿复制给同团队的成员或流程起点。删除原任务不会删除副本。",
                step.name, d.attempt
            ),
            vec![
                Field::choices("交给", "", targets),
                Field::text("后续目标", ""),
            ],
            Edit::FollowUp(r.id.clone(), step.id.clone(), d.attempt),
            Some(team),
        ))
    }
    pub fn delivery(projects: Vec<(String, String)>) -> Self {
        Self::new(
            "创建项目交付团队",
            "先确认方案，再到项目接单与验收，最后核对报告。默认只读。命令行可修改文件。验收每行一项，如 file:README.md exists。保存不会开工。",
            vec![
                Field::choices("项目", "", projects),
                Field::text("团队名称", ""),
                Field::text("交付目标", ""),
                Field::text("验收条件", ""),
                Field::toggle("写入和编辑", false),
                Field::toggle("命令行", false),
            ],
            Edit::Project,
            None,
        )
    }
    pub fn team(t: Option<&Team>, registered: &str) -> Self {
        Self::new(
            if t.is_some() {
                "编辑团队"
            } else {
                "创建团队"
            },
            format!("关联项目用逗号分隔，可以留空。已登记的别名  {registered}"),
            vec![
                Field::text("团队名称", t.map(|x| x.name.as_str()).unwrap_or_default()),
                Field::text(
                    "背景与目标",
                    t.map(|x| x.brief.as_str()).unwrap_or_default(),
                ),
                Field::text(
                    "关联项目",
                    t.map(|x| x.projects.join(",")).unwrap_or_default(),
                ),
            ],
            Edit::Team(t.map(|x| x.id.clone()).unwrap_or_else(|| uid("t"))),
            t,
        )
    }
    pub fn member(t: &Team, p: Option<&Role>) -> Self {
        let val = |f: fn(&Role) -> &String| p.map(f).cloned().unwrap_or_default();
        Self::new(
            if p.is_some() {
                "编辑成员"
            } else {
                "创建成员"
            },
            "项目工具用逗号分隔，可选 read,ls,grep,find,write,edit,bash。留空仅写文字。带教人用于记录分工。",
            vec![
                Field::text("成员姓名", val(|p| &p.name)),
                Field::text("职责", val(|p| &p.duty)),
                Field::text("交付标准", val(|p| &p.standard)),
                Field::text("带教人", val(|p| &p.mentor)),
                Field::text("项目工具", p.map(|p| p.tools.join(",")).unwrap_or_default()),
            ],
            Edit::Member(p.map(|p| p.id.clone()).unwrap_or_else(|| uid("p"))),
            Some(t),
        )
    }
    pub fn knowledge(t: &Team, id: &str) -> Result<Self> {
        let p = t.role(id)?;
        Ok(Self::new(
            "给成员补充资料",
            format!(
                "只用于 {} 的文字任务与单聊。同名资料会被替换。现有资料  {}",
                p.name,
                p.knowledge
                    .iter()
                    .map(|d| d.name.as_str())
                    .collect::<Vec<_>>()
                    .join("、")
            ),
            vec![Field::text("资料名", ""), Field::text("文字内容", "")],
            Edit::Knowledge(id.into()),
            Some(t),
        ))
    }
    pub fn flow(t: &Team, f: Option<&Flow>) -> Result<Self> {
        roles(t)?;
        let schedule = match f.map(|f| &f.trigger) {
            Some(Trigger::Daily { at }) => at.clone(),
            Some(Trigger::Accepted { project }) => project.clone(),
            _ => String::new(),
        };
        Ok(Self::new(
            if f.is_some() {
                "编辑流程"
            } else {
                "新建流程 · 下一页添加起始步骤"
            },
            "触发留空为手动。输入本机 HH:MM 每日启动，或项目别名在该项目独立验收后启动。自动执行会使用模型额度。",
            vec![
                Field::text("流程名称", f.map(|f| f.name.as_str()).unwrap_or_default()),
                Field::text("默认目标", f.map(|f| f.goal.as_str()).unwrap_or_default()),
                Field::text("自动触发", schedule),
            ],
            Edit::Flow(f.map(|f| f.id.clone()).unwrap_or_else(|| uid("f"))),
            Some(t),
        ))
    }
    pub fn step(t: &Team, f: &Flow, s: Option<&Step>) -> Result<Self> {
        let val = |fun: fn(&Step) -> &String| s.map(fun).cloned().unwrap_or_default();
        let mut choices = vec![(String::new(), "不自动退回".to_owned())];
        let mut prior = vec![];
        let mut info = vec![];
        for (i, p) in f.steps.iter().enumerate() {
            if s.is_some_and(|s| s.id == p.id) {
                continue;
            }
            if s.is_some_and(|s| s.after.contains(&p.id)) {
                prior.push((i + 1).to_string());
            }
            let name = format!("{} {}", i + 1, p.name);
            choices.push((p.id.clone(), name.clone()));
            info.push(name);
        }
        Ok(Self::new(
            if s.is_some() {
                "编辑步骤"
            } else {
                "添加步骤"
            },
            format!(
                "前置序号用逗号分隔，留空可并行。项目需填验收条件，如 file:a.txt exists。可选步骤  {}",
                info.join("  ")
            ),
            vec![
                Field::text("步骤名称", val(|s| &s.name)),
                Field::choices("负责人", &val(|s| &s.role), roles(t)?),
                Field::text("交付要求", val(|s| &s.instruction)),
                Field::text("前置序号", prior.join(",")),
                Field::toggle("需我确认", s.is_some_and(|s| s.review)),
                Field::choices("执行项目", &val(|s| &s.project), projects(t)),
                Field::text(
                    "验收条件",
                    s.map(|s| s.checks.join("\n")).unwrap_or_default(),
                ),
                Field::choices("评审退回", &val(|s| &s.return_to), choices),
            ],
            Edit::Step(
                Box::new(f.clone()),
                s.map(|s| s.id.clone()).unwrap_or_else(|| uid("s")),
            ),
            Some(t),
        ))
    }
    pub fn assign(t: &Team, member: &str, goal: &str) -> Result<Self> {
        Ok(Self::new(
            "单次委派",
            "选择项目时需要验收条件，每行一项，如 file:result.md non-empty。项目仍需现场接单。",
            vec![
                Field::choices("交给", member, roles(t)?),
                Field::text("本次目标", goal),
                Field::toggle("需我确认", true),
                Field::choices("执行项目", "", projects(t)),
                Field::text("验收条件", ""),
            ],
            Edit::Assign,
            Some(t),
        ))
    }
    pub fn start(t: &Team, id: &str, goal: &str) -> Result<Self> {
        let f = t.flow(id)?;
        let steps = f
            .steps
            .iter()
            .map(|s| {
                if s.project.is_empty() {
                    s.name.clone()
                } else {
                    format!("{} → {}", s.name, s.project)
                }
            })
            .collect::<Vec<_>>();
        Ok(Self::new(
            "运行流程",
            format!(
                "{} · {} 步 · {}。文字步骤使用当前模型，项目需另行接单。",
                f.name,
                steps.len(),
                steps.join("、")
            ),
            vec![Field::text(
                "本次目标",
                if goal.is_empty() { &f.goal } else { goal },
            )],
            Edit::Start(id.into()),
            Some(t),
        ))
    }
    pub fn review(r: &Run, i: usize, edit: bool) -> Result<Self> {
        let s = &r.stages[i];
        if s.phase != Phase::Review {
            return Err("当前步骤无需人工确认。".into());
        }
        let d = s.output().ok_or("没有可复核的产物。")?;
        let fields = if edit {
            if d.ticket.is_some() {
                return Err("项目回执不可修改。".into());
            }
            vec![Field::text(
                "确认稿",
                if d.decision == "revise" {
                    ""
                } else {
                    d.content()
                },
            )]
        } else {
            let mut choices = vec![(s.id.clone(), "当前步骤".into())];
            let mut ids = r.flow.steps[i].after.clone();
            for _ in 0..r.flow.steps.len() {
                for p in &r.flow.steps {
                    if ids.contains(&p.id) && !choices.iter().any(|v| v.0 == p.id) {
                        choices.push((p.id.clone(), p.name.clone()));
                        ids.extend(p.after.iter().cloned());
                    }
                }
            }
            vec![
                Field::choices(
                    "退回给",
                    if r.flow.steps[i].return_to.is_empty() {
                        &s.id
                    } else {
                        &r.flow.steps[i].return_to
                    },
                    choices,
                ),
                Field::text(
                    "修改意见",
                    if d.decision == "revise" { &d.text } else { "" },
                ),
            ]
        };
        Ok(Self::new(
            if edit {
                "编辑后确认"
            } else {
                "退回修改"
            },
            if edit {
                "保留原稿，将这份确认稿交给下游。"
            } else {
                "所选步骤与依赖它的下游将重新运行，历史交付保留。"
            },
            fields,
            Edit::Review {
                run: r.id.clone(),
                step: s.id.clone(),
                attempt: s.attempt,
                edit,
            },
            None,
        ))
    }
    pub fn retry(r: &Run, i: usize) -> Result<Self> {
        let s = &r.stages[i];
        if s.phase != Phase::Failed {
            return Err("只有失败的步骤可重试。".into());
        }
        Ok(Self::new(
            "重试步骤",
            "项目步骤将发出新工单，请先核对原有工作。补充说明可以留空。",
            vec![Field::text("补充说明", "")],
            Edit::Retry(r.id.clone(), s.id.clone()),
            None,
        ))
    }
}
