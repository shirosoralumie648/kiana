//! Navigation joins project receipts with team runs, without assuming a
//! team run and an individual Work have the same acceptance semantics.
use super::*;
use kiana_session::personal_home::progress as desk;

impl Ui {
    pub(super) fn progress_items(&self) -> Vec<Item> {
        self.approvals
            .cards
            .iter()
            .map(|card| {
                Item::new(
                    format!("approval/{}", card.request_id),
                    format!("{} · {} 需要审批", card.project, card.tool),
                    &card.summary,
                    "需要你",
                )
            })
            .chain(self.progress.items.iter().map(|row| {
                let key = if row.project {
                    format!("ticket/{}", row.id)
                } else {
                    row.id.clone()
                };
                Item::new(key, &row.title, &row.detail, row.group.label())
            }))
            .collect()
    }

    pub(super) fn open_team_run(&mut self, id: &str) -> Result<()> {
        let run = self.board.run(id)?;
        if self.board.team(&run.team).is_ok() {
            self.team = run.team.clone();
        }
        // An actionable review may coexist with an earlier running step.
        // Jump to the review first without issuing a decision.
        let step = run
            .stages
            .iter()
            .find(|s| matches!(s.phase, Phase::Review | Phase::Failed))
            .or_else(|| {
                run.stages
                    .iter()
                    .find(|s| matches!(s.phase, Phase::Project | Phase::Working))
            })
            .map(|s| s.id.clone());
        self.go(Page::Run(id.to_owned()));
        if let Some(step) = step {
            self.selected = step;
        }
        Ok(())
    }

    pub(super) fn ticket(&self, id: &str) -> Option<&Value> {
        self.portfolio["tickets"]
            .as_array()?
            .iter()
            .find(|t| t["id"] == id)
    }

    pub(super) fn ticket_hints(&self, id: &str) -> &'static str {
        let Some(t) = self.ticket(id) else {
            return "Esc 返回";
        };
        match t["state"].as_str() {
            Some("queued") if ready(t) => "Enter 核对派工卡   F6 项目   Esc 返回",
            Some("accepted") => "V 查看改动   A 收下   R 返工   Esc 返回",
            Some("needs_review") => "V 查看原因   R 返工   X 放弃   Esc 返回",
            Some("failed") => "V 查看日志   R 重试   X 放弃   Esc 返回",
            _ => "V 查看记录   F6 项目   Esc 返回",
        }
    }

    pub(super) fn ticket_action(&mut self, id: &str, k: &str) -> Result<()> {
        let t = self.ticket(id).ok_or("工单已变化，请返回列表。")?;
        let state = t["state"].as_str().unwrap_or_default().to_owned();
        let state = state.as_str();
        let unresolved = matches!(state, "needs_review" | "failed");
        match k {
            "open" if state == "queued" && ready(t) => self.open_card(Some(id), None)?,
            "a" if state == "accepted" => self.dismiss(id, "accepted")?,
            "x" if unresolved => self.dismiss(id, state)?,
            "r" if unresolved || state == "accepted" => {
                if let Some(run) = t["assignment"]["run"].as_str() {
                    let step = t["assignment"]["step"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let team = self.board.run(run)?.team.clone();
                    let run = run.to_owned();
                    self.focus_step(team, run, step);
                    self.message = "请在原团队分工中处理，保留成员工具限制。".into();
                } else {
                    self.form = Some(Form::reissue(id, state == "failed", ""));
                }
            }
            "v" => {
                let body = ticket_text(t, true);
                self.go(Page::Document("项目记录与改动".into(), body));
            }
            _ => {}
        }
        Ok(())
    }

    fn dismiss(&mut self, id: &str, state: &str) -> Result<()> {
        self.session.acknowledge_delivery(id, state)?;
        self.refresh()?;
        self.previous();
        self.message = "已标为已读，项目验收结论保持不变。".into();
        Ok(())
    }

    pub(super) fn reports(&self) -> Vec<(&Value, &Value)> {
        let mut items: Vec<_> = self.portfolio["tickets"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|row| {
                row["activity"]["reports"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|report| report["read"] != true)
                    .map(move |report| (row, report))
            })
            .collect();
        items.sort_by_key(|(_, report)| report["atMs"].as_u64());
        items
    }
}

fn ready(t: &Value) -> bool {
    t["outdated"] == false && t["waitingFor"].as_array().is_some_and(|v| v.is_empty())
}

pub(super) fn status(state: &Value) -> &'static str {
    match state.as_str() {
        Some("accepted") => "已通过验收",
        Some("needs_review") => "需要核对",
        Some("failed") => "派工失败",
        _ => "状态已更新",
    }
}

pub(super) fn ticket_text(t: &Value, log: bool) -> String {
    let value = |v: &Value| v.as_str().unwrap_or("暂无记录").to_owned();
    let receipt = &t["receipt"];
    let p = &receipt["progress"];
    let mut rows = vec![
        format!("{} · {}", value(&t["project"]), value(&t["delivery"])),
        value(&t["objective"]),
        format!("工单  {}", value(&t["id"])),
    ];
    if let Some(parent) = t["activity"]["parent"].as_str() {
        rows.push(format!("关联原工单  {parent}"));
    }
    rows.push(format!("验收要求  {}", dispatch::strings(&t["checks"])));
    if t["waitingFor"]
        .as_array()
        .is_some_and(|ids| !ids.is_empty())
    {
        rows.push(format!("等待前置  {}", dispatch::strings(&t["waitingFor"])));
    }
    rows.push(String::new());
    if let Some(at) = t["createdAtMs"].as_u64() {
        rows.push(format!("{}  已入队", desk::time(at)));
    }
    if let Some(at) = t["activity"]["startedAtMs"].as_u64() {
        rows.push(format!("{}  项目已接单", desk::time(at)));
    }
    for r in t["activity"]["reports"].as_array().into_iter().flatten() {
        rows.push(format!(
            "{}  {}",
            desk::time(r["atMs"].as_u64().unwrap_or_default()),
            status(&r["state"])
        ));
    }
    if let Some(progress) = desk::tool_progress_caption(&t["toolProgress"]) {
        rows.push(progress);
    }
    if let Some(o) = p.get("operations") {
        rows.push(format!(
            "改动摘要 · 内置工具成功写入 {} 次、编辑 {} 次、运行命令 {} 次",
            o["writes"], o["edits"], o["commands"]
        ));
        if o["failed"].as_u64().is_some_and(|n| n > 0) {
            rows.push(format!("工具失败、中断或超时 {} 次", o["failed"]));
        }
    }
    for (i, check) in p["checkResults"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        rows.push(format!(
            "验收 {}  {}  {}",
            i + 1,
            value(&check["family"]),
            value(&check["status"])
        ));
    }
    if t["coverage"].is_array() {
        rows.push("要求与检查".to_string());
        rows.push(dispatch::coverage_text(t));
    }
    if let Some(usage) = desk::usage(t) {
        rows.push(format!("已用  {usage} token"));
    }
    if let Some(work) = receipt["workId"].as_u64() {
        rows.push(format!(
            "Work {work} · 证据 {} 条 · 检查 {}",
            receipt["evidence"],
            value(&p["checks"])
        ));
        rows.push(format!("候选版本  {}", value(&p["workspaceRevision"])));
    }
    // 失败原因只显示固定中文文案，不显示上游原始报错或项目内容。
    let reason = t["reason"].as_str().map(str::to_owned).or_else(|| {
        [
            t["reasonCode"].as_str(),
            receipt["reasonCode"].as_str(),
            p["reasonCode"].as_str(),
        ]
        .into_iter()
        .flatten()
        .find_map(kiana_pm_core::reasons::label)
        .map(str::to_owned)
    });
    if let Some(reason) = &reason {
        rows.push(format!("原因  {reason}"));
    }
    if t["state"] == "needs_review" || t["state"] == "failed" {
        rows.push("请检查项目记录中的拒绝、澄清或故障原因。重试会创建新的派工卡。".into());
    }
    if let Some(hint) = t["takeHint"].as_str() {
        rows.push(hint.into());
    }
    if log {
        rows.push(String::new());
        rows.push(if receipt.is_null() {
            "项目尚未提供执行记录。".to_owned()
        } else {
            kiana_json::stringify_native_pretty(receipt, 2)
        });
    }
    rows.join("\n")
}
