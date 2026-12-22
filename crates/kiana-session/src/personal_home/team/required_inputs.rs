//! Opt-in checked text artifacts. Declarations live in the frozen step
//! instructions, preserving portable Team v1 and existing public struct literals.
use super::*;

const PROVIDES: &str = "[team-provides]";
const REQUIRES: &str = "[team-requires]";

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Product {
    id: String,
    version: u32,
    fields: Vec<String>,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Timeout {
    #[default]
    Block,
    RequestDelivery,
    HumanReview,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Required {
    step: String,
    artifact: String,
    version: u32,
    fields: Vec<String>,
    #[serde(default)]
    timeout_seconds: Option<u32>,
    #[serde(default)]
    on_timeout: Timeout,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Delivered {
    artifact: String,
    version: u32,
    rows: Vec<BTreeMap<String, Value>>,
}

fn declarations<T: serde::de::DeserializeOwned>(step: &Step, marker: &str) -> Result<Vec<T>> {
    step.instruction
        .lines()
        .filter_map(|line| line.trim().strip_prefix(marker))
        .map(|body| {
            serde_json::from_str(body.trim())
                .map_err(|_| format!("步骤 {} 的 {marker} 声明格式无效。", step.id))
        })
        .collect()
}

fn valid_fields(fields: &[String]) -> bool {
    (1..=20).contains(&fields.len())
        && fields.iter().all(|field| label(field, 64))
        && fields.iter().collect::<BTreeSet<_>>().len() == fields.len()
}

fn products(step: &Step) -> Result<Vec<Product>> {
    let supplied: Vec<Product> = declarations(step, PROVIDES)?;
    ensure(
        supplied.len() <= 1,
        "每个文字步骤只支持声明一份结构化产物。",
    )?;
    for product in &supplied {
        ensure(
            step.project.is_empty()
                && definition::slug(&product.id)
                && product.version > 0
                && valid_fields(&product.fields),
            "产物声明需要文字步骤、有效编号、正整数版本和唯一字段。",
        )?;
    }
    Ok(supplied)
}

pub(super) fn validate(flow: &Flow) -> Result<()> {
    for step in &flow.steps {
        products(step)?;
        let required: Vec<Required> = declarations(step, REQUIRES)?;
        let mut bindings = BTreeSet::new();
        for input in required {
            ensure(
                step.project.is_empty()
                    && step.after.contains(&input.step)
                    && valid_fields(&input.fields)
                    && input
                        .timeout_seconds
                        .is_none_or(|seconds| (1..=604800).contains(&seconds))
                    && (matches!(input.on_timeout, Timeout::Block)
                        || input.timeout_seconds.is_some())
                    && bindings.insert(input.step.clone()),
                "必需输入须指向不重复的直接文字前置，包含有效字段和超时。",
            )?;
            let source = flow
                .steps
                .iter()
                .find(|s| s.id == input.step)
                .ok_or("找不到产物提供步骤。")?;
            let declared = products(source)?
                .into_iter()
                .next()
                .ok_or("前置步骤未声明产物。")?;
            ensure(
                input.artifact == declared.id
                    && input.version == declared.version
                    && input
                        .fields
                        .iter()
                        .all(|field| declared.fields.contains(field)),
                &format!(
                    "步骤 {} 的必需输入与前置 {} 声明的产物、版本或字段不一致。",
                    step.id, source.id
                ),
            )?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum InputState {
    Ready,
    MissingArtifact,
    VersionMismatch,
    CheckNotCovered,
    CheckFailed,
    NotFullySent,
    AwaitingOtherInputs,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Check {
    step: String,
    artifact: String,
    version: u32,
    observed_version: Option<u32>,
    delivery_attempt: Option<u32>,
    state: InputState,
    timeout: Option<Timeout>,
    fields: Vec<String>,
}

impl Run {
    pub(super) fn required_inputs_ready(&self, i: usize) -> bool {
        self.required_input_checks(i, now())
            .is_ok_and(|checks| checks.iter().all(|check| check.state == InputState::Ready))
    }

    pub(super) fn required_input_view(&self, i: usize, at: u64) -> Result<Value> {
        let checks = self.required_input_checks(i, at)?;
        Ok(json!(checks))
    }

    fn required_input_checks(&self, i: usize, at: u64) -> Result<Vec<Check>> {
        let step = &self.flow.steps[i];
        let required: Vec<Required> = declarations(step, REQUIRES)?;
        if required.is_empty() {
            return Ok(vec![]);
        }
        let projected = if self.flow.steps[i].after.iter().all(|id| {
            self.index(id)
                .ok()
                .and_then(|k| self.stages[k].output())
                .is_some()
        }) {
            if self.evidence_enabled(i) {
                self.evidence_inputs(i).map(|(inputs, _)| inputs)
            } else {
                self.inputs(i, evidence::INPUT_BYTES)
            }
        } else {
            Ok(Vec::new())
        };
        let started = step
            .after
            .iter()
            .filter_map(|id| self.index(id).ok())
            .filter_map(|k| self.stages[k].deliveries.first().map(|d| d.at))
            .min()
            .unwrap_or(self.created);
        let mut checks = Vec::new();
        for input in required {
            let source = self.index(&input.step)?;
            let output = self.stages[source]
                .output()
                .filter(|_| self.stages[source].phase == Phase::Done);
            let sent = projected.as_ref().ok().and_then(|inputs| {
                inputs
                    .iter()
                    .find(|material| material["id"].as_str() == Some(input.step.as_str()))
            });
            let (state, observed_version, fields) = inspect(
                &input,
                output,
                sent,
                projected.as_ref().is_ok_and(|inputs| inputs.is_empty()),
            );
            let timeout = input
                .timeout_seconds
                .filter(|seconds| {
                    state != InputState::Ready
                        && at.saturating_sub(started) >= u64::from(*seconds) * 1000
                })
                .map(|_| input.on_timeout);
            checks.push(Check {
                step: input.step,
                artifact: input.artifact,
                version: input.version,
                observed_version,
                delivery_attempt: output.map(|d| d.attempt),
                state,
                timeout,
                fields,
            });
        }
        Ok(checks)
    }
}

fn inspect(
    input: &Required,
    output: Option<&Delivery>,
    sent: Option<&Value>,
    awaiting: bool,
) -> (InputState, Option<u32>, Vec<String>) {
    let Some(output) = output else {
        return (InputState::MissingArtifact, None, vec![]);
    };
    let Ok(delivery) = serde_json::from_str::<Delivered>(output.content()) else {
        return (InputState::CheckNotCovered, None, vec![]);
    };
    let version = Some(delivery.version);
    if delivery.artifact != input.artifact {
        return (InputState::MissingArtifact, version, vec![]);
    }
    if delivery.version != input.version {
        return (InputState::VersionMismatch, version, vec![]);
    }
    let bad: Vec<_> = input
        .fields
        .iter()
        .filter(|field| {
            delivery.rows.is_empty()
                || delivery.rows.iter().any(|row| {
                    row.get(*field).is_none_or(|v| {
                        v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty())
                    })
                })
        })
        .cloned()
        .collect();
    if !bad.is_empty() {
        return (InputState::CheckFailed, version, bad);
    }
    if awaiting {
        return (InputState::AwaitingOtherInputs, version, vec![]);
    }
    if sent.is_none_or(|part| {
        part["truncated"] != false || part["text"].as_str() != Some(output.content())
    }) {
        return (InputState::NotFullySent, version, vec![]);
    }
    (InputState::Ready, version, vec![])
}

pub(super) fn producer_guidance(step: &Step) -> Result<Option<String>> {
    Ok(products(step)?.into_iter().next().map(|product|format!(
        "\nDeliver only one JSON object with keys artifact, version and rows. Artifact must be {:?}, version must be {}, and rows must contain actual source-backed values for every required field: {}. Do not invent missing material.",
        product.id,product.version,product.fields.join(", ")
    )))
}

impl Run {
    /// Replace an upstream artifact explicitly while all immediate consumers
    /// are still queued. Keep the previous version in the delivery history.
    pub(super) fn supply_required_input(
        &mut self,
        source: &str,
        expected: u32,
        body: String,
    ) -> Result<()> {
        let i = self.index(source)?;
        let current = &self.stages[i];
        let step = &self.flow.steps[i];
        let product = products(step)?
            .into_iter()
            .next()
            .ok_or("该步骤未声明可补交的产物。")?;
        ensure(
            current.phase == Phase::Done
                && current.attempt == expected
                && expected < MAX_ATTEMPTS
                && !self.paused
                && !self.cancelled
                && step.return_to.is_empty(),
            "产物版本已变化或当前步骤不能补交。",
        )?;
        let mut consumers = 0;
        for (index, consumer) in self
            .flow
            .steps
            .iter()
            .enumerate()
            .filter(|(_, step)| step.after.iter().any(|dep| dep == source))
        {
            ensure(
                self.stages[index].phase == Phase::Queued && self.stages[index].attempt == 0,
                "已有接手步骤启动，请从现有评审入口处理返工。",
            )?;
            let required: Vec<Required> = declarations(consumer, REQUIRES)?;
            consumers += usize::from(
                required
                    .iter()
                    .any(|row| row.step == source && row.artifact == product.id),
            );
        }
        ensure(consumers > 0, "没有等待此产物的必需输入。")?;
        let artifact: Delivered = serde_json::from_str(&body).map_err(|_| "补交格式无效。")?;
        ensure(
            text(&body, MAX_TEXT)
                && artifact.artifact == product.id
                && artifact.version == product.version
                && !artifact.rows.is_empty()
                && artifact.rows.iter().all(|row| {
                    product.fields.iter().all(|field| {
                        row.get(field).is_some_and(|value| {
                            !value.is_null()
                                && value.as_str().is_none_or(|text| !text.trim().is_empty())
                        })
                    })
                }),
            "补交产物的编号、版本或字段无效。",
        )?;
        let stage = &mut self.stages[i];
        for delivery in &mut stage.deliveries {
            delivery.superseded = true;
        }
        stage.phase = Phase::Queued;
        self.start(i)?;
        self.deliver(i, body, 0, "draft")?;
        self.log(i, "用户补交结构化产物，原版本已保留");
        Ok(())
    }
}

pub(super) fn local(root: &Path, parts: &[&str]) -> Result<String> {
    match parts {
        ["input-supply", raw] => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Supply {
                revision: u64,
                run: String,
                step: String,
                attempt: u32,
                artifact: Value,
            }
            let supplied: Supply =
                serde_json::from_str(raw).map_err(|_| "请输入完整的补交 JSON。")?;
            let body = kiana_json::stringify_native(&supplied.artifact);
            Board::update(root, Some(supplied.revision), |board| {
                board.run_mut(&supplied.run)?.supply_required_input(
                    &supplied.step,
                    supplied.attempt,
                    body,
                )
            })?;
            Ok("已补交，请查看接手步骤是否就绪。".into())
        }
        ["input-readiness", run, step] => {
            let board = Board::read(root)?;
            let run = board.run(run)?;
            let view = run.required_input_view(run.index(step)?, now())?;
            Ok(kiana_json::stringify_native(&view))
        }
        _ => Err("用法 team input-readiness <任务> <步骤> 或 input-supply '<JSON>'。".into()),
    }
}

pub(super) fn add_view(run: &Run, row: &mut serde_json::Map<String, Value>) {
    let at = now();
    let inputs = run
        .flow
        .steps
        .iter()
        .enumerate()
        .filter_map(|(i, step)| {
            let view = run.required_input_view(i, at).ok()?;
            view.as_array()
                .is_some_and(|rows| !rows.is_empty())
                .then_some((&step.id, view))
        })
        .collect::<BTreeMap<_, _>>();
    if !inputs.is_empty() {
        row.insert("requiredInputs".into(), json!(inputs));
    }
}

#[cfg(test)]
mod tests;
