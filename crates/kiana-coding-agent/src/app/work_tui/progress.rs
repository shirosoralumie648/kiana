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
        match item.tag.as_str() {
            "需要你" => counts.needs += 1,
            "在做" => counts.working += 1,
            "已交付" => counts.delivered += 1,
            _ => {}
        }
    }
    counts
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
mod tests {
    use super::*;

    fn row(tag: &str, index: usize) -> Item {
        Item::new(
            format!("ticket/{index}"),
            format!("任务 {index}"),
            "细节",
            tag,
        )
    }

    #[test]
    fn progress_title_counts_the_same_rows_as_the_list() {
        let items = vec![row("需要你", 1)];
        let title = progress_title(crate::terminal_ui::locale::Locale::default(), &items);
        assert_eq!(title, "需要你 1 · 进行中 / 在做 0 · 近 7 天已交付 0");
        assert_eq!(
            progress_counts(&items),
            Counts {
                needs: 1,
                working: 0,
                delivered: 0
            }
        );
    }

    #[test]
    fn progress_counts_match_the_list_in_twenty_random_states() {
        let tags = ["需要你", "在做", "已交付", "其他"];
        let mut seed: u64 = 0x9e3779b97f4a7c15;
        for case in 0..20 {
            let mut items = Vec::new();
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let len = (seed >> 33) as usize % 12;
            for index in 0..len {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let tag = tags[(seed >> 33) as usize % tags.len()];
                items.push(row(tag, case * 100 + index));
            }
            let expected = Counts {
                needs: items.iter().filter(|item| item.tag == "需要你").count(),
                working: items.iter().filter(|item| item.tag == "在做").count(),
                delivered: items.iter().filter(|item| item.tag == "已交付").count(),
            };
            let counts = progress_counts(&items);
            assert_eq!(counts, expected, "第 {case} 组状态不一致");
            let title = progress_title(crate::terminal_ui::locale::Locale::default(), &items);
            assert!(title.contains(&format!("需要你 {}", expected.needs)));
            assert!(title.contains(&format!("在做 {}", expected.working)));
            assert!(title.contains(&format!("近 7 天已交付 {}", expected.delivered)));
            assert!(expected.needs + expected.working + expected.delivered <= items.len());
        }
    }
}
