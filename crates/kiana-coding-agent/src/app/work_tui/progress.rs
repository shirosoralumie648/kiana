//! Navigation joins project receipts with team runs, without assuming a
//! team run and an individual Work have the same acceptance semantics.
use super::*;

/// 顶部计数直接来自列表行，避免计数和列表各算一份。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Counts {
    pub(super) needs: usize,
    pub(super) working: usize,
    pub(super) delivered: usize,
}

pub(super) fn progress_counts(items: &[Item]) -> Counts {
    let mut counts = Counts::default();
    for item in items {
        match item.progress {
            Some(ListStatus::Working) => counts.working += 1,
            Some(ListStatus::Done) => counts.delivered += 1,
            Some(status) if status.needs_attention() => counts.needs += 1,
            _ => {}
        }
    }
    counts
}

pub(super) fn is_delivered(item: &Item) -> bool {
    item.progress == Some(ListStatus::Done)
}

// Status comes from the owning ticket or run, never from a generated caption.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ListStatus {
    Waiting,
    Review,
    Working,
    Blocked,
    Paused,
    Failed,
    Done,
    Unknown,
}

impl ListStatus {
    pub(super) fn needs_attention(self) -> bool {
        matches!(
            self,
            Self::Waiting | Self::Review | Self::Paused | Self::Failed
        )
    }

    fn row(
        self,
        key: impl Into<String>,
        title: impl Into<String>,
        detail: impl Into<String>,
    ) -> Item {
        let mut item = Item::new(key, title, detail, self.label());
        item.progress = Some(self);
        item
    }

    fn label(self) -> &'static str {
        match self {
            Self::Waiting => "! 等你 · 需要你",
            Self::Review => "? 待你看 · 需要你",
            Self::Working => "> 在做",
            Self::Blocked => "~ 卡住或排队",
            Self::Paused => "~ 已暂停 · 需要你",
            Self::Failed => "x 失败 · 需要你",
            Self::Done => "+ 完成",
            Self::Unknown => "- 状态未知",
        }
    }
}

fn project_status(ticket: Option<&Value>, actionable: bool) -> ListStatus {
    match ticket.and_then(|t| t["state"].as_str()) {
        Some("accepted" | "accepted_manual") => ListStatus::Done,
        Some("needs_review") if ticket.is_some_and(projects::has_question) => ListStatus::Waiting,
        Some("needs_review") => ListStatus::Review,
        Some("failed") => ListStatus::Failed,
        Some("running") => ListStatus::Working,
        Some("queued") if actionable => ListStatus::Waiting,
        Some("queued") => ListStatus::Blocked,
        _ => ListStatus::Unknown,
    }
}

fn run_status(run: Option<&Run>) -> ListStatus {
    let Some(run) = run else {
        return ListStatus::Unknown;
    };
    if run.status() == Status::Completed {
        ListStatus::Done
    } else if run.stages.iter().any(|s| s.phase == Phase::Review) {
        ListStatus::Review
    } else if run.stages.iter().any(|s| s.phase == Phase::Failed) {
        ListStatus::Failed
    } else if run.paused {
        ListStatus::Paused
    } else if run.stages.iter().any(|s| s.phase == Phase::Working) {
        ListStatus::Working
    } else {
        ListStatus::Blocked
    }
}

#[derive(Default)]
pub(super) struct ViewState {
    cache: SummaryCache,
    pub(super) show_completed: bool,
}

impl ViewState {
    pub(super) fn overview(
        &mut self,
        board: &Board,
        portfolio: &Value,
    ) -> kiana_session::personal_home::progress::Progress {
        let mut progress = kiana_session::personal_home::progress::overview(board, portfolio);
        self.cache
            .apply(&mut progress, board, portfolio, Instant::now());
        progress
    }
}

/// Keep a running row's displayed summary stable for at least 15 seconds.
#[derive(Default)]
pub(super) struct SummaryCache {
    rows: BTreeMap<(bool, String), (Instant, String)>,
}

impl SummaryCache {
    fn caption(&mut self, key: (bool, String), text: &str, now: Instant) -> String {
        let entry = self
            .rows
            .entry(key)
            .or_insert_with(|| (now, text.to_owned()));
        if entry.1 != text && now.saturating_duration_since(entry.0) >= Duration::from_secs(15) {
            *entry = (now, text.to_owned());
        }
        entry.1.clone()
    }

    pub(super) fn apply(
        &mut self,
        progress: &mut kiana_session::personal_home::progress::Progress,
        board: &Board,
        portfolio: &Value,
        now: Instant,
    ) {
        use kiana_session::personal_home::progress::Group;
        let mut active = std::collections::BTreeSet::new();
        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let tickets = ticket_index(portfolio);
        let runs = run_index(board);
        for row in &mut progress.items {
            let status = if row.project {
                let ticket = tickets.get(row.id.as_str()).copied();
                if ticket.is_some_and(projects::has_question) {
                    row.detail = "现场有问题 · 空格查看，R 答复".into();
                }
                project_status(ticket, row.group == Group::Action)
            } else {
                let run = runs.get(row.id.as_str()).copied();
                let status = run_status(run);
                if status == ListStatus::Working
                    && let Some(run) = run
                    && let Some((_, step)) = run
                        .stages
                        .iter()
                        .zip(&run.flow.steps)
                        .find(|(stage, _)| stage.phase == Phase::Working)
                {
                    row.detail = format!("正在做{} · {}", step.name, row.detail);
                }
                status
            };
            if status == ListStatus::Waiting && row.at > 0 && row.at <= now_ms {
                let minutes = (now_ms - row.at) / 60_000;
                let elapsed = if minutes == 0 {
                    "不到 1 分钟".to_owned()
                } else {
                    format!("{minutes} 分钟")
                };
                row.detail = format!("已等 {elapsed} · {}", row.detail);
            }
            if status == ListStatus::Working && row.group == Group::Working {
                let key = (row.project, row.id.clone());
                active.insert(key.clone());
                row.detail = self.caption(key, &row.detail, now);
            }
        }
        self.rows.retain(|key, _| active.contains(key));
    }
}

fn ticket_index(portfolio: &Value) -> BTreeMap<&str, &Value> {
    portfolio["tickets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| Some((t["id"].as_str()?, t)))
        .collect()
}

fn run_index(board: &Board) -> BTreeMap<&str, &Run> {
    board
        .runs
        .iter()
        .map(|run| (run.id.as_str(), run))
        .collect()
}

pub(super) fn progress_title(locale: crate::terminal_ui::locale::Locale, items: &[Item]) -> String {
    let counts = progress_counts(items);
    let needs_count = counts.needs.to_string();
    let active = counts.working.to_string();
    let delivered = counts.delivered.to_string();
    let needs = locale.format("native.needs", &[("count", &needs_count)]);
    let summary = locale.format(
        "native.work.progress_summary",
        &[("active", &active), ("delivered", &delivered)],
    );
    format!("{needs} · {summary}")
}

fn pending_card(has_dispatch: bool, has_private: bool) -> Option<Item> {
    let (title, detail) = if has_private {
        ("私密简报待核对", "使用 /dispatch 核对当前简报")
    } else if has_dispatch {
        ("派工卡待核对", "使用 /dispatch 核对当前派工卡")
    } else {
        return None;
    };
    Some(ListStatus::Waiting.row("pending-card", title, detail))
}

fn unknown_tickets(portfolio: &Value) -> Vec<Item> {
    portfolio["tickets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|ticket| {
            let state = ticket["state"].as_str().unwrap_or_default();
            if matches!(
                state,
                "cancelled"
                    | "reworked"
                    | "accepted"
                    | "accepted_manual"
                    | "needs_review"
                    | "failed"
                    | "queued"
                    | "running"
            ) {
                return None;
            }
            let id = ticket["id"].as_str()?;
            let project = ticket["project"].as_str().unwrap_or("项目");
            let objective = ticket["objective"].as_str().unwrap_or(id);
            Some(ListStatus::Unknown.row(
                format!("ticket/{id}"),
                format!("{project} · {objective}"),
                "工单状态未知，请核对详情",
            ))
        })
        .collect()
}

fn visible_progress(mut items: Vec<Item>, show_completed: bool) -> Vec<Item> {
    let count = items.iter().filter(|item| is_delivered(item)).count();
    if count > 3 {
        if !show_completed {
            items.retain(|item| !is_delivered(item));
        }
        let title = if show_completed {
            format!("已完成 · 收起 {count} 件")
        } else {
            format!("已完成 · 展开 {count} 件")
        };
        items.push(Item::new(
            "progress/completed-toggle",
            title,
            "Enter 切换",
            "",
        ));
    }
    items
}

impl Ui {
    pub(super) fn progress_items(&self) -> Vec<Item> {
        use kiana_session::personal_home::progress::Group;
        let mut rows: Vec<Item> = pending_card(
            self.session.has_dispatch_card(),
            self.session.has_private_brief(),
        )
        .into_iter()
        .collect();
        rows.extend(self.approvals.cards.iter().map(|card| {
            ListStatus::Waiting.row(
                format!("approval/{}", card.request_id),
                format!("{} · {} 需要审批", card.project, card.tool),
                &card.summary,
            )
        }));
        let tickets = ticket_index(&self.portfolio);
        let runs = run_index(&self.board);
        rows.extend(self.progress.items.iter().map(|row| {
            if row.project {
                let ticket = tickets.get(row.id.as_str()).copied();
                let status = project_status(ticket, row.group == Group::Action);
                let mut item = status.row(format!("ticket/{}", row.id), &row.title, &row.detail);
                if ticket.is_some_and(|t| t["state"] == "accepted_manual") {
                    item.tag = "+ 人工收下".into();
                }
                item
            } else {
                let run = runs.get(row.id.as_str()).copied();
                run_status(run).row(&row.id, &row.title, &row.detail)
            }
        }));
        rows.extend(unknown_tickets(&self.portfolio));
        rows.sort_by(|a, b| (a.progress, &a.key).cmp(&(b.progress, &b.key)));
        rows
    }

    pub(super) fn progress_visible_items(&self) -> Vec<Item> {
        visible_progress(self.progress_items(), self.progress_view.show_completed)
    }

    pub(super) async fn progress_action(&mut self, key: &str, action: &str) -> Result<()> {
        if key.is_empty() {
            return Ok(());
        }
        let preview = matches_key(action, "space");
        if key == "progress/completed-toggle" {
            if action == "open" {
                self.progress_view.show_completed = !self.progress_view.show_completed;
                self.sync_selection();
            }
        } else if action == "r" && self.progress_running().is_some() {
            self.edit_running_reply()?;
        } else if (preview || action == "r") && self.progress_question().is_some() {
            self.request_question(action == "r")?;
        } else if preview {
            self.go(Page::ProgressPreview(key.into()));
        } else if action == "open" {
            self.open_progress(key)?;
        } else if let Some(id) = key.strip_prefix("ticket/")
            && matches!(action, "r" | "s" | "d" | "l" | "v" | "a" | "x")
        {
            self.ticket_action(id, action).await?;
        }
        Ok(())
    }

    pub(super) fn open_progress(&mut self, key: &str) -> Result<()> {
        if key == "pending-card" {
            self.message = "请用 /dispatch 重新核对当前草稿。".into();
        } else if let Some(id) = key.strip_prefix("approval/") {
            self.approvals.open(id)?;
        } else if let Some(id) = key.strip_prefix("ticket/") {
            self.go(Page::Ticket(id.into()));
        } else {
            self.open_team_run(key)?;
        }
        Ok(())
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
            Some("queued") if ready(t) => "Enter 核对派工卡   L 记录   F6 项目   Esc 返回",
            Some("accepted") if handoff::feedback_target(t).is_some() => {
                "B 反馈使用问题   V 记录   A 收下   R 返工   T 细节   Esc 返回"
            }
            Some("accepted") => "V 记录   A 收下   R 返工   S 换人   T 细节   Esc 返回",
            Some("needs_review") if handoff::offers_confirmation(t) => {
                "D 核对并收下   V 记录   R 重试   S 换人   X 放弃   T 细节   Esc 返回"
            }
            Some("needs_review") | Some("failed") => {
                "V 记录   R 重试   S 换人   X 放弃   T 细节   Esc 返回"
            }
            _ => "V 记录   T 细节   F6 项目   Esc 返回",
        }
    }

    pub(super) async fn ticket_action(&mut self, id: &str, k: &str) -> Result<()> {
        let t = self.ticket(id).cloned().ok_or("工单已变化，请返回列表。")?;
        let state = t["state"].as_str().unwrap_or_default().to_owned();
        let state = state.as_str();
        let unresolved = matches!(state, "needs_review" | "failed");
        match k {
            "open" if state == "queued" && ready(&t) => self.open_card(Some(id), None)?,
            "a" if state == "accepted" => {
                self.acknowledge(id, state, "已标为已读，项目验收结论保持不变。")?
            }
            "x" if unresolved => {
                self.acknowledge(id, state, "已放弃并收下，项目验收结论保持不变。")?
            }
            "d" if handoff::offers_confirmation(&t) => self.review_desk_delivery(id).await?,
            "d" if unresolved => {
                return Err("需先核对全部要求，检查失败或证据不足时不能收下。".into());
            }
            "r" if unresolved || state == "accepted" => {
                if let Some(run) = t["assignment"]["run"].as_str() {
                    let step = t["assignment"]["step"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let team = self.board.run(run)?.team.clone();
                    let run = run.to_owned();
                    self.focus_step(team, run, step);
                    self.message =
                        "请在原团队分工中重试该步骤；会从原目标重新执行，已经做好的部分也会重做，不会只补没做的部分。"
                            .into();
                } else {
                    self.form = Some(Form::reissue(id, state == "failed", ""));
                }
            }
            "s" if unresolved || state == "accepted" => {
                if let Some(run) = t["assignment"]["run"].as_str() {
                    let step = t["assignment"]["step"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let team = self.board.run(run)?.team.clone();
                    let run = run.to_owned();
                    self.focus_step(team, run, step);
                    self.message =
                        "请在原团队分工中更换成员；会从原目标重新执行，已经做好的部分也会重做。"
                            .into();
                } else {
                    self.form = Some(Form::reassign(id, ""));
                }
            }
            "b" if handoff::feedback_target(&t).is_some() => {
                self.open_usage_feedback(id, &t).await?
            }
            "t" => {
                self.handoff.details = !self.handoff.details;
                self.ensure_handoff(id);
            }
            "v" | "l" => self.open_record(id).await?,
            _ => {}
        }
        Ok(())
    }

    fn acknowledge(&mut self, id: &str, state: &str, message: &str) -> Result<()> {
        self.session.acknowledge_delivery(id, state)?;
        self.refresh()?;
        if matches!(self.page, Page::Ticket(_)) {
            self.previous();
        } else {
            self.sync_selection();
        }
        self.message = message.into();
        Ok(())
    }

    async fn open_record(&mut self, id: &str) -> Result<()> {
        let t = self.ticket(id).cloned().ok_or("工单已变化，请返回列表。")?;
        let cached = self.handoff_extra(id).cloned();
        let extra = match cached {
            Some(extra) => extra,
            None => {
                let session = self.session.clone();
                let ticket = t.clone();
                let extra = tokio::time::timeout(
                    Duration::from_secs(5),
                    handoff::load(&session, id, &ticket),
                )
                .await
                .unwrap_or_else(|_| handoff::Extra {
                    files_error: true,
                    ..Default::default()
                });
                self.handoff
                    .cache
                    .insert(id.to_owned(), (ticket, extra.clone()));
                extra
            }
        };
        let raw = kiana_json::stringify_native_pretty(&t, 2);
        self.go(Page::Document(
            "工单记录".into(),
            handoff::record(&t, Some(&extra), &raw),
        ));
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
        Some("accepted_manual") => "人工收下记录",
        Some("needs_review") => "需要核对",
        Some("failed") => "派工失败",
        _ => "状态已更新",
    }
}

#[cfg(test)]
mod tests;
