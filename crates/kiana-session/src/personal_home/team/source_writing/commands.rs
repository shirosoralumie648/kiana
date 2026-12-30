//! Owner actions for source-grounded writing plus the local `kiana work team source-*` commands.
use super::*;

fn locate(run: &Run, step: &str) -> Result<usize> {
    let i = run.index(step)?;
    ensure(enabled(&run.flow.steps[i]), "该步骤未启用资料写作。")?;
    ensure(
        run.source_writing.step == run.flow.steps[i].id,
        "该步骤没有资料要点记录。",
    )?;
    Ok(i)
}

impl Run {
    pub(super) fn source_choose(&mut self, step: &str, point: &str, chosen: bool) -> Result<()> {
        let i = locate(self, step)?;
        if let Some(p) = self
            .source_writing
            .points
            .iter_mut()
            .find(|p| p.id == point)
        {
            p.chosen = chosen;
        } else if let Some(p) = self
            .source_writing
            .user_points
            .iter_mut()
            .find(|p| p.id == point)
        {
            p.chosen = chosen;
        } else {
            return Err("未找到该要点。".into());
        }
        self.source_writing.confirmed = false;
        self.log(
            i,
            if chosen {
                format!("已勾选要点 {point}")
            } else {
                format!("已取消勾选要点 {point}")
            },
        );
        Ok(())
    }

    pub(super) fn source_rewrite(&mut self, step: &str, point: &str, body: &str) -> Result<()> {
        let i = locate(self, step)?;
        let body = body.trim();
        ensure(
            text(body, POINT_LIMIT) && !body.is_empty(),
            "要点须在 1 KiB 内。",
        )?;
        if let Some(p) = self
            .source_writing
            .points
            .iter_mut()
            .find(|p| p.id == point)
        {
            p.text = body.to_owned();
        } else if let Some(p) = self
            .source_writing
            .user_points
            .iter_mut()
            .find(|p| p.id == point)
        {
            p.text = body.to_owned();
        } else {
            return Err("未找到该要点。".into());
        }
        self.source_writing.confirmed = false;
        self.log(i, format!("已改写要点 {point}，需重新确认"));
        Ok(())
    }

    pub(super) fn source_delete(&mut self, step: &str, point: &str) -> Result<()> {
        let i = locate(self, step)?;
        let before = self.source_writing.points.len() + self.source_writing.user_points.len();
        self.source_writing.points.retain(|p| p.id != point);
        self.source_writing.user_points.retain(|p| p.id != point);
        ensure(
            self.source_writing.points.len() + self.source_writing.user_points.len() < before,
            "未找到该要点。",
        )?;
        self.source_writing.links.retain(|k| k.point != point);
        self.source_writing.confirmed = false;
        self.log(i, format!("已删除要点 {point}"));
        Ok(())
    }

    pub(super) fn source_add(&mut self, step: &str, body: &str) -> Result<String> {
        let i = locate(self, step)?;
        let body = body.trim();
        ensure(
            text(body, POINT_LIMIT) && !body.is_empty(),
            "要点须在 1 KiB 内。",
        )?;
        ensure(
            self.source_writing.points.len() + self.source_writing.user_points.len() < MAX_POINTS,
            "要点太多了。",
        )?;
        self.source_writing.seq += 1;
        let id = format!("u{}", self.source_writing.seq);
        self.source_writing.user_points.push(UserPoint {
            id: id.clone(),
            text: body.to_owned(),
            chosen: true,
        });
        self.source_writing.confirmed = false;
        self.log(i, format!("已新增无出处要点 {id}"));
        Ok(id)
    }

    pub(super) fn source_confirm(&mut self, step: &str) -> Result<()> {
        let i = locate(self, step)?;
        ensure(self.source_writing.extracted, "要点还没有提取完。")?;
        ensure(
            self.source_writing.points.iter().any(|p| p.chosen)
                || self.source_writing.user_points.iter().any(|p| p.chosen),
            "请先勾选至少一个要点。",
        )?;
        self.source_writing.confirmed = true;
        self.log(i, "已确认资料要点，可以开始起草");
        Ok(())
    }

    pub(super) fn source_recheck(&mut self, team: Option<&Team>, step: &str) -> Result<()> {
        let i = locate(self, step)?;
        let stale: Vec<bool> = self
            .source_writing
            .links
            .iter()
            .map(|k| current_sha(self, team, &k.source).as_deref() != Some(k.version.as_str()))
            .collect();
        for (k, stale) in self.source_writing.links.iter_mut().zip(stale) {
            k.stale = stale;
        }
        self.log(i, "已按当前资料版本重新核对段落链接");
        Ok(())
    }
}

pub(in crate::personal_home::team) fn apply_source(
    board: &mut Board,
    command: Action,
) -> Result<String> {
    use Action::*;
    match command {
        SourceChoose {
            run,
            step,
            point,
            chosen,
        } => {
            board.run_mut(&run)?.source_choose(&step, &point, chosen)?;
            Ok(run)
        }
        SourceRewrite {
            run,
            step,
            point,
            text,
        } => {
            board.run_mut(&run)?.source_rewrite(&step, &point, &text)?;
            Ok(run)
        }
        SourceDelete { run, step, point } => {
            board.run_mut(&run)?.source_delete(&step, &point)?;
            Ok(run)
        }
        SourceAdd { run, step, text } => {
            let id = board.run_mut(&run)?.source_add(&step, &text)?;
            Ok(id)
        }
        SourceConfirm { run, step } => {
            board.run_mut(&run)?.source_confirm(&step)?;
            Ok(run)
        }
        SourceRecheck { run, step } => {
            let team = board.team(&board.run(&run)?.team)?.clone();
            board.run_mut(&run)?.source_recheck(Some(&team), &step)?;
            Ok(run)
        }
        _ => Err("不是资料写作动作。".into()),
    }
}

pub(in crate::personal_home::team) fn local(root: &Path, parts: &[&str]) -> Result<String> {
    match parts {
        ["source-preview", run, step] | ["source-links", run, step] => {
            let board = Board::read(root)?;
            let r = board.run(run)?;
            let i = r.index(step)?;
            ensure(enabled(&r.flow.steps[i]), "该步骤未启用资料写作。")?;
            let view = view(r, board.team(&r.team).ok()).ok_or("该步骤没有资料要点记录。")?;
            Ok(kiana_json::stringify_native(&view))
        }
        ["source-choose", run, step, point, value] => {
            let chosen = matches!(*value, "on" | "true" | "1" | "yes");
            Board::update(root, None, |b| {
                b.apply(
                    root,
                    Action::SourceChoose {
                        run: run.to_string(),
                        step: step.to_string(),
                        point: point.to_string(),
                        chosen,
                    },
                )
            })?;
            Ok(format!("已记录要点 {point} 的勾选。"))
        }
        ["source-rewrite", run, step, point, rest @ ..] => {
            let body = rest.join(" ");
            Board::update(root, None, |b| {
                b.apply(
                    root,
                    Action::SourceRewrite {
                        run: run.to_string(),
                        step: step.to_string(),
                        point: point.to_string(),
                        text: body,
                    },
                )
            })?;
            Ok("已改写要点，需重新确认。".into())
        }
        ["source-delete", run, step, point] => {
            Board::update(root, None, |b| {
                b.apply(
                    root,
                    Action::SourceDelete {
                        run: run.to_string(),
                        step: step.to_string(),
                        point: point.to_string(),
                    },
                )
            })?;
            Ok("已删除要点。".into())
        }
        ["source-add", run, step, rest @ ..] => {
            let body = rest.join(" ");
            let id = Board::update(root, None, |b| {
                b.apply(
                    root,
                    Action::SourceAdd {
                        run: run.to_string(),
                        step: step.to_string(),
                        text: body,
                    },
                )
            })?;
            Ok(format!("已新增无出处要点 {id}。"))
        }
        ["source-confirm", run, step] => {
            Board::update(root, None, |b| {
                b.apply(
                    root,
                    Action::SourceConfirm {
                        run: run.to_string(),
                        step: step.to_string(),
                    },
                )
            })?;
            Ok("已确认资料要点。".into())
        }
        ["source-recheck", run, step] => {
            Board::update(root, None, |b| {
                b.apply(
                    root,
                    Action::SourceRecheck {
                        run: run.to_string(),
                        step: step.to_string(),
                    },
                )
            })?;
            Ok("已按当前资料版本重新核对段落链接。".into())
        }
        _ => Err("用法 team source-preview <任务> <步骤>、source-choose <任务> <步骤> <要点> on|off、source-rewrite <任务> <步骤> <要点> <文字>、source-delete <任务> <步骤> <要点>、source-add <任务> <步骤> <文字>、source-confirm <任务> <步骤>、source-links <任务> <步骤>、source-recheck <任务> <步骤>。".into()),
    }
}
