use super::*;
use std::cmp::Ordering;

impl Run {
    pub(super) fn rework_agreement(
        &mut self,
        root: &Path,
        step: &str,
        upstream: &str,
        object: &str,
        scope: &str,
        feedback: &str,
    ) -> Result<()> {
        let d = self.index(step)?;
        let checks = self.agreement_checks(d)?;
        let mut candidates: Vec<&CheckView> = checks
            .iter()
            .filter(|check| {
                check.state == State::Mismatch
                    && (object.is_empty() || check.object == object)
                    && (scope.is_empty() || check.scope == scope)
            })
            .collect();
        let check = match candidates.len() {
            0 => return Err("当前没有可返工的版本不符。".into()),
            1 => candidates.remove(0),
            _ => return Err("此步骤有多个版本不符条件，请指定对象和范围。".into()),
        };
        let max_version = check
            .versions
            .iter()
            .map(|v| v.version.clone())
            .max_by(|a, b| natural_cmp(a.as_str(), b.as_str()))
            .unwrap_or_default();
        let mut by_step: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for version in &check.versions {
            by_step
                .entry(version.step.clone())
                .or_default()
                .push(version.version.clone());
        }
        let lagging: Vec<String> = by_step
            .iter()
            .filter(|(_, versions)| {
                versions.iter().any(|version| {
                    natural_cmp(version.as_str(), max_version.as_str()) == Ordering::Less
                })
            })
            .map(|(step, _)| step.clone())
            .collect();
        let target = if upstream.is_empty() {
            ensure(
                lagging.len() == 1,
                if lagging.is_empty() {
                    "没有落后的支路可退回。"
                } else {
                    "有多条落后支路，请指定要退回的上游步骤。"
                },
            )?;
            lagging[0].clone()
        } else {
            ensure(
                lagging.iter().any(|step| step.as_str() == upstream),
                "只能退回落后的上游支路。",
            )?;
            upstream.to_owned()
        };
        ensure(
            self.flow.steps[d].after.iter().any(|id| id == &target),
            "只能退回直接上游。",
        )?;
        ensure(
            self.stages[d].phase == Phase::Queued && self.stages[d].attempt == 0,
            "接手步骤已启动，请从现有评审入口处理返工。",
        )?;
        let u = self.index(&target)?;
        let default_feedback = format!(
            "共同资料版本不一致：{}。请按最新版本重新交付。",
            version_summary(&check.versions)
        );
        let feedback = if feedback.trim().is_empty() {
            default_feedback
        } else {
            feedback.trim().to_owned()
        };
        ensure(text(&feedback, 4096), "返工说明须在 4 KiB 内。")?;
        self.rework(Some(root), u, d, &feedback)?;
        self.log(u, format!("已退回落后支路 {target}，旧交付保留为历史"));
        Ok(())
    }
}

pub(in crate::personal_home::team) fn local(root: &Path, parts: &[&str]) -> Result<String> {
    match parts {
        ["agree-check", run, step] | ["agreement-check", run, step] => {
            let board = Board::read(root)?;
            let run = board.run(run)?;
            let view = run.agreement_view(run.index(step)?)?;
            Ok(kiana_json::stringify_native(&view))
        }
        ["agree-rework", raw] | ["agreement-rework", raw] => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Rework {
                revision: u64,
                run: String,
                step: String,
                #[serde(default)]
                upstream: String,
                #[serde(default)]
                object: String,
                #[serde(default)]
                scope: String,
                #[serde(default)]
                feedback: String,
            }
            let request: Rework =
                serde_json::from_str(raw).map_err(|_| "请输入完整的共同资料返工 JSON。")?;
            Board::update(root, Some(request.revision), |board| {
                board.run_mut(&request.run)?.rework_agreement(
                    root,
                    &request.step,
                    &request.upstream,
                    &request.object,
                    &request.scope,
                    &request.feedback,
                )
            })?;
            Ok("已退回落后的上游支路，旧交付保留，等待重新交付。".into())
        }
        ["agree-waive", raw] | ["agreement-waive", raw] => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Waive {
                revision: u64,
                run: String,
                step: String,
                #[serde(default)]
                object: String,
                #[serde(default)]
                scope: String,
                #[serde(default)]
                operator: String,
            }
            let request: Waive =
                serde_json::from_str(raw).map_err(|_| "请输入完整的共同资料放行 JSON。")?;
            Board::update(root, Some(request.revision), |board| {
                board.run_mut(&request.run)?.waive_agreement(
                    &request.step,
                    &request.object,
                    &request.scope,
                    &request.operator,
                )
            })?;
            Ok("已记录对照两版继续。".into())
        }
        _ => Err(
            "用法 team agree-check <任务> <步骤>、agree-rework '<JSON>' 或 agree-waive '<JSON>'。"
                .into(),
        ),
    }
}
