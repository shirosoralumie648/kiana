//! Local owner commands. Headless chat accepts the summary only.
use super::*;

pub(crate) async fn command(session: &AgentSession, args: &str) -> Result<String> {
    let office = session.work_office()?;
    let tail = args.trim().strip_prefix("team").unwrap_or_default().trim();
    if let Some(payload) = tail.strip_prefix("input-supply ") {
        return local_command(&office.root, &["input-supply", payload.trim()]);
    }
    if let Some((op, raw)) = tail.split_once(char::is_whitespace)
        && matches!(
            op,
            "agree-rework" | "agreement-rework" | "agree-waive" | "agreement-waive"
        )
    {
        return local_command(&office.root, &[op, raw.trim()]);
    }
    if let Some((op, raw)) = tail.split_once(char::is_whitespace)
        && (matches!(op, "apply" | "import" | "advise")
            || (op == "flat" && raw.trim_start().starts_with('{')))
    {
        return local_command(&office.root, &[op, raw.trim()]);
    }
    local_command(&office.root, &tail.split_whitespace().collect::<Vec<_>>())
}

fn create(root: &Path, t: Team) -> Result<String> {
    t.validate()?;
    super::super::prepare(root).map_err(error)?;
    let id = Board::update(root, None, |b| b.apply(root, Action::SaveTeam { team: t }))?;
    Ok(format!("团队已创建 · {id}"))
}

const USAGE: &str = concat!(
    "用法 kiana work team [list | show <id> | --json | templates | new <模板> [名称] | ",
    "advise '<建议 JSON>' | skills [名称] | input-readiness <任务> <步骤> | input-supply '<JSON>' | agree-check <任务> <步骤> | agree-rework '<JSON>' | agree-waive '<JSON>' | evidence-preview <任务> <步骤> | evidence-recheck <任务> <步骤> <交付版本> <对象> <对象版本> <范围> <核实值> | evidence <任务> <步骤> [交付版本 | 交付版本 输入 输入版本 起始 结束] | source-preview <任务> <步骤> | source-choose <任务> <步骤> <要点> on|off | source-rewrite <任务> <步骤> <要点> <文字> | source-delete <任务> <步骤> <要点> | source-add <任务> <步骤> <文字> | source-confirm <任务> <步骤> | source-links <任务> <步骤> | source-recheck <任务> <步骤> | brief [团队或任务 [步骤]] | flat <名称> <目标> --member <负责人> <交付物> <验收标准> [--member ...] [--lead <汇总人>] | flat '<分工 JSON>' | ",
    "delivery <项目> <目标> --accept <条件> [--name <名称>] [--write] [--bash] | ",
    "export <id> | import '<模板 JSON>' [名称] | run <团队> <流程> [目标] | apply '<JSON>']"
);

fn list_board(root: &Path) -> Result<Board> {
    if load(root).map_err(error)?.is_none()
        && std::fs::symlink_metadata(directory(root).join("teams.json"))
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        return Ok(Board::empty(String::new()));
    }
    Board::read(root)
}

fn flat_plan(parts: &[&str]) -> Result<FlatTeam> {
    if let [body] = parts {
        return serde_json::from_str(body)
            .map_err(|_| "请提供含 name、goal、lead 和 packages 的完整分工 JSON。".into());
    }
    let [name, goal, tail @ ..] = parts else {
        return Err(USAGE.into());
    };
    let mut options = tail;
    let mut lead = None;
    let mut packages = Vec::new();
    while !options.is_empty() {
        match options {
            ["--lead", who, rest @ ..] if lead.is_none() => {
                lead = Some(who.to_string());
                options = rest;
            }
            ["--member", owner, output, check, rest @ ..] => {
                packages.push(Package {
                    owner: owner.to_string(),
                    output: output.to_string(),
                    check: check.to_string(),
                    brief: String::new(),
                });
                options = rest;
            }
            _ => return Err(USAGE.into()),
        }
    }
    let lead = lead
        .or_else(|| packages.first().map(|p| p.owner.clone()))
        .ok_or("至少需要一项 --member 交付分工。")?;
    Ok(FlatTeam {
        name: name.to_string(),
        goal: goal.to_string(),
        lead,
        packages,
    })
}

pub fn local_command(root: &Path, parts: &[&str]) -> Result<String> {
    if matches!(parts.first(), Some(&("input-supply" | "input-readiness"))) {
        return required_inputs::local(root, parts);
    }
    if matches!(
        parts.first(),
        Some(
            &("agree-check"
                | "agreement-check"
                | "agree-rework"
                | "agreement-rework"
                | "agree-waive"
                | "agreement-waive")
        )
    ) {
        return agreement::local(root, parts);
    }
    if matches!(
        parts.first(),
        Some(&("evidence" | "evidence-preview" | "evidence-recheck"))
    ) {
        return evidence_command(root, parts);
    }
    if parts.first().is_some_and(|p| p.starts_with("source-")) {
        return source_writing::local(root, parts);
    }
    match parts {
        [] | ["list"] => Ok(list_board(root)?.summary(None)),
        ["show", run] => {
            let b = Board::read(root)?;
            b.run(run)?;
            Ok(b.summary(Some(run)))
        }
        ["--json"] => Ok(kiana_json::stringify_native(&list_board(root)?.view())),
        ["advise", raw] => scheduling_advice::command(root, raw),
        ["skills"] => Ok(pmp_guide()),
        ["skills", name] => kiana_resources::system_prompt::pmp::ALL
            .iter()
            .find(|s| s.name() == *name || s.title() == *name)
            .map(|s| s.source().to_owned())
            .ok_or_else(|| "请从 kiana work team skills 中选择技能。".into()),
        ["brief", run, step] => Board::read(root)?.run(run)?.checkpoint(step),
        ["brief"] | ["brief", _] => list_board(root)?.brief(parts.get(1).copied().unwrap_or("")),
        ["flat", spec @ ..] => create(root, flat_plan(spec)?.definition()?),
        ["templates"] => Ok(kiana_json::stringify_native(&json!(templates()))),
        ["delivery", project, goal, options @ ..] => {
            let t = ProjectSetup::parse(project, goal, options)?.definition()?;
            portfolio::team_pin(root, project)?;
            create(root, t)
        }
        ["export", team] => {
            let b = Board::read(root)?;
            Ok(kiana_json::stringify_native(&json!(b.team(team)?.export())))
        }
        ["import", raw] | ["import", raw, _] => {
            let template: Portable =
                serde_json::from_str(raw).map_err(|_| "请提供完整的团队模板 JSON。")?;
            let mut team = template.preview()?;
            if let Some(name) = parts.get(2) {
                team.name = (*name).into();
            }
            create(root, team)
        }
        ["apply", body] => {
            let change: Change = serde_json::from_str(body)
                .map_err(|_| "请提供 revision 和 command 的完整 JSON。")?;
            super::super::prepare(root).map_err(error)?;
            let id = Board::update(root, Some(change.revision), |b| {
                b.apply(root, change.command)
            })?;
            Ok(format!("已记录 {id}。在 kiana work 运行期间处理。"))
        }
        ["new", template] | ["new", template, _] => {
            let mut t = templates()
                .into_iter()
                .find(|t| &t.id == template)
                .ok_or("可用模板 product、editorial、personal。")?;
            if let Some(name) = parts.get(2) {
                t.name = (*name).to_owned();
            }
            t.id = new_id("t");
            create(root, t)
        }
        ["run", team, flow, tail @ ..] => {
            let id = Board::update(root, None, |b| {
                b.apply(
                    root,
                    Action::Start {
                        team: team.to_string(),
                        flow: flow.to_string(),
                        goal: tail.join(" "),
                    },
                )
            })?;
            Ok(format!(
                "任务已入队 · {id}。请保持 kiana work 或 kiana work --web 运行。"
            ))
        }
        ["--help"] | ["-h"] | ["help"] => Ok(USAGE.into()),
        _ => Err(USAGE.into()),
    }
}

fn evidence_command(root: &Path, parts: &[&str]) -> Result<String> {
    match parts {
        ["evidence-preview", run, step] => {
            let view = Board::read(root)?.run(run)?.evidence_preview(step)?;
            Ok(kiana_json::stringify_native(&view))
        }
        [
            "evidence-recheck",
            run,
            step,
            attempt,
            object,
            version,
            scope,
            verified,
        ] => {
            let view = Board::read(root)?.run(run)?.evidence_recheck(
                step,
                attempt.parse().map_err(|_| "请输入有效的交付版本。")?,
                [object, version, scope],
                verified,
            )?;
            Ok(kiana_json::stringify_native(&view))
        }
        ["evidence", run, step, attempt, input, version, start, end] => {
            let number = "请输入有效的版本或字节位置。";
            Board::read(root)?.run(run)?.evidence_quote(
                step,
                attempt.parse().map_err(|_| number)?,
                input,
                version.parse().map_err(|_| number)?,
                start.parse().map_err(|_| number)?,
                end.parse().map_err(|_| number)?,
            )
        }
        ["evidence", run, step] | ["evidence", run, step, _] => {
            let attempt = parts
                .get(3)
                .map(|v| v.parse())
                .transpose()
                .map_err(|_| "请输入有效的交付版本。")?;
            let view = Board::read(root)?.run(run)?.evidence_view(step, attempt)?;
            Ok(kiana_json::stringify_native(&view))
        }
        _ => Err(USAGE.into()),
    }
}

impl Board {
    fn summary(&self, only: Option<&str>) -> String {
        let mut lines = vec!["Kiana Work · 团队".to_owned()];
        if only.is_none() {
            for t in &self.teams {
                lines.push(format!("{}  {} · {} 位成员", t.name, t.id, t.roles.len()));
                for f in &t.flows {
                    lines.push(format!("  {}  {} · {} 步", f.name, f.id, f.steps.len()));
                }
            }
            if self.teams.is_empty() {
                lines.push("使用 kiana work team new product 或在 Work 首页创建团队。".into());
            }
        }
        for r in self
            .runs
            .iter()
            .rev()
            .filter(|r| only.is_none_or(|key| key == r.id))
        {
            lines.push(format!(
                "{} · {} · {:?}  {}\n{}",
                r.team_name,
                r.flow.name,
                r.status(),
                r.id,
                short(&r.goal, 384)
            ));
            if only.is_some() {
                for (j, stage) in r.stages.iter().enumerate() {
                    lines.push(format!(
                        "  {}  {:?}  {}",
                        r.flow.steps[j].name, stage.phase, stage.problem
                    ));
                    if let Some(d) = stage.output() {
                        lines.push(d.content().to_owned());
                    }
                }
            }
        }
        lines.join("\n")
    }
}
