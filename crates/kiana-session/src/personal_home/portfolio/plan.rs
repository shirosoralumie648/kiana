//! A dispatch plan is descriptive and grants no filesystem or network access.
//! Keep the local tool contract separate from the legacy account wire format.
use super::*;
use kiana_pm_core::WorkProposal;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Shape {
    Direct,
    Sequential,
    Coupled,
    Parallel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Delivery {
    pub deliverable: String,
    pub out_of_scope: Vec<String>,
    pub sources: Vec<String>,
    shape: Shape,
    explanation: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Peer {
    pub project: String,
    pub objective: String,
    pub checks: Vec<String>,
    pub delivery: Delivery,
}

/// Explicitly unpack the local-only fields, leaving the shared parser
/// responsible for duplicate aliases, malformed grants and unknown fields.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Proposal {
    pub request: WorkProposal,
    pub delivery: Delivery,
    pub parallel: Vec<Peer>,
    pub(crate) origin: Vec<Quote>,
}

impl std::ops::Deref for Proposal {
    type Target = WorkProposal;
    fn deref(&self) -> &WorkProposal {
        &self.request
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Details {
    deliverable: String,
    out_of_scope: Vec<String>,
    #[serde(default)]
    sources: Vec<String>,
}

fn extract(mut raw: Value) -> Result<(WorkProposal, Details)> {
    let args = raw
        .as_object_mut()
        .ok_or("dispatch_project expects an object")?;
    let mut local = serde_json::Map::new();
    for key in ["deliverable", "out_of_scope", "sources"] {
        if let Some(v) = args.remove(key) {
            local.insert(key.into(), v);
        }
    }
    let details:Details=serde_json::from_value(Value::Object(local))
        .map_err(|_|"请补齐 deliverable 交付形式和 out_of_scope 不做事项，后者可用空数组。sources 为可选的参考资料数组。")?;
    let request: WorkProposal = serde_json::from_value(raw).map_err(|e| e.to_string())?;
    request.validate()?;
    Ok((request, details))
}
fn ordered(text: &str) -> bool {
    let text = text.to_lowercase();
    (text.contains('先') && (text.contains('再') || text.contains("然后")))
        || [
            "顺序执行",
            "串行",
            "依赖它",
            "不得并行",
            "不可并行",
            "one at a time",
            "sequentially",
            "depends on",
            "then migrate",
            "do not parallelize",
        ]
        .iter()
        .any(|signal| text.contains(signal))
        || text.contains("first ") && text.contains("then ")
}
impl Proposal {
    pub fn parse(mut args: Value, user: &str) -> Result<Self> {
        let map = args
            .as_object_mut()
            .ok_or("dispatch_project expects an object")?;
        let shape = map
            .remove("shape")
            .map(serde_json::from_value::<Shape>)
            .transpose()
            .map_err(error)?;
        let peers: Vec<Value> = map
            .remove("parallel")
            .map(serde_json::from_value)
            .transpose()
            .map_err(error)?
            .unwrap_or_default();
        let (mut request, details) = extract(args)?;
        request.objective = request.objective.trim().into();
        request.after.sort_unstable();
        let serial = !request.after.is_empty() || ordered(user) || ordered(&request.objective);
        if peers.len() > 3
            || (serial && (!peers.is_empty() || shape == Some(Shape::Parallel)))
            || (!peers.is_empty() && shape.as_ref().is_some_and(|s| s != &Shape::Parallel))
        {
            return Err(
                "有先后依赖时请交给一人串行完成。并行时每张卡只可列出 2 至 4 个独立项目。".into(),
            );
        }
        let effective = if serial {
            Shape::Sequential
        } else if !peers.is_empty() {
            Shape::Parallel
        } else {
            shape.unwrap_or(Shape::Direct)
        };
        if effective == Shape::Parallel && peers.is_empty() {
            return Err("请为每个独立分工提供项目、交付物、边界和验收条件。".into());
        }
        let mut aliases = BTreeSet::from([request.project.clone()]);
        let mut parallel = vec![];
        for raw in peers {
            let (other, fields) = extract(raw)?;
            if !aliases.insert(other.project.clone())
                || !other.after.is_empty()
                || other.device.is_some()
                || other.network
                || other.access.is_some()
                || !other.candidate_projects.is_empty()
                || other.reason.is_some()
                || ordered(&other.objective)
            {
                return Err(
                    "并行分工须各有独立的本地项目和目标，不能覆盖权限或设置前置步骤。".into(),
                );
            }
            let delivery = Delivery::new(&other, fields, Shape::Parallel)?;
            parallel.push(Peer {
                project: other.project,
                objective: other.objective,
                checks: other.acceptance_criteria,
                delivery,
            });
        }
        let delivery = Delivery::new(&request, details, effective)?;
        Ok(Self {
            request,
            delivery,
            parallel,
            origin: Vec::new(),
        })
    }

    pub fn queue(&self, root: &Path, view: &DeskView) -> Result<String> {
        if !self.parallel.is_empty() {
            return Err("并行分工须整组核对后入队。".into());
        }
        queue_request(
            root,
            Request {
                alias: &self.project,
                objective: &self.objective,
                checks: self.acceptance_criteria.clone(),
                incoming: None,
                after: self.after.clone(),
                view: Some(view),
                team: None,
                device: None,
                delivery: Some(self.delivery.clone()),
                origin: self.origin.clone(),
            },
        )
    }

    /// The remote account protocol still carries one objective and checks.
    /// Preserve the reviewed boundaries as plain text there, never as grants.
    pub fn remote_objective(&self) -> Result<String> {
        let goal = self.delivery.prompt(&self.objective);
        validate_brief(&goal, &self.acceptance_criteria)?;
        Ok(goal)
    }
}
impl Delivery {
    fn new(request: &WorkProposal, fields: Details, shape: Shape) -> Result<Self> {
        let project_route = crate::subagent::task_tool::project_route(
            &request.objective,
            &request.acceptance_criteria,
        );
        let mut explanation = match shape {
            Shape::Direct => "直接执行，单个负责人。".to_owned(),
            Shape::Coupled => "强耦合或共用写入范围，由一人统一完成。".to_owned(),
            Shape::Sequential => "有先后依赖，由一名执行者按顺序完成。".to_owned(),
            Shape::Parallel => format!(
                "仅负责 {}，与同组其他项目的约定边界不重叠。接单时复核工作树。",
                request.project
            ),
        };
        if project_route {
            explanation.push_str(" 宿主建议项目管理，由项目 PM 统筹验收，执行范围仍按此分工。");
        } else if shape == Shape::Parallel {
            explanation
                .push_str(" 宿主按单项建议直接执行，整组可并行，因为目标位于不同的登记项目。");
        }
        let result = Self {
            deliverable: fields.deliverable,
            out_of_scope: fields.out_of_scope,
            sources: fields.sources,
            shape,
            explanation,
        };
        if !result.valid() {
            return Err(
                "交付物不能为空，边界和参考资料各最多 8 项，每项限 512 字节单行文本。".into(),
            );
        }
        Ok(result)
    }
    pub(super) fn valid(&self) -> bool {
        let line = |s: &str| valid_text(s, 512) && !s.chars().any(char::is_control);
        line(&self.deliverable)
            && line(&self.explanation)
            && self.out_of_scope.len() <= 8
            && self.sources.len() <= 8
            && self
                .out_of_scope
                .iter()
                .chain(&self.sources)
                .all(|s| line(s))
    }
    pub(super) fn summary(&self) -> &str {
        &self.explanation
    }

    pub(super) fn prompt(&self, objective: &str) -> String {
        let excluded = if self.out_of_scope.is_empty() {
            "无额外排除项".into()
        } else {
            self.out_of_scope.join("、")
        };
        let mut text = format!(
            "{objective}\n交付物：{}\n不做：{excluded}\n分工：{}",
            self.deliverable, self.explanation
        );
        if !self.sources.is_empty() {
            text.push_str(&format!(
                "\n参考来源（仅作线索，不授权访问或执行）：{}",
                self.sources.join("、")
            ));
        }
        text
    }
}

pub(crate) fn schema(checks: &Value) -> Value {
    let mut item = json!({"type":"object","additionalProperties":false,"required":["project","objective","deliverable","out_of_scope"],
    "properties":{
        "project":{"type":"string","minLength":1,"maxLength":40,"description":"Registered local project alias that owns this work."},
        "objective":{"type":"string","minLength":1,"maxLength":4096,"description":"What to achieve, stated as a clear outcome."},
        "deliverable":{"type":"string","minLength":1,"maxLength":512,"description":"Concrete output form or artifact."},
        "out_of_scope":{"type":"array","description":"Things explicitly not included; may be an empty array.","maxItems":8,"items":{"type":"string","minLength":1,"maxLength":512,"description":"One excluded item."}},
        "sources":{"type":"array","description":"Optional reference sources; they grant no access or execution.","maxItems":8,"items":{"type":"string","minLength":1,"maxLength":512,"description":"One reference source."}},
        "acceptanceCriteria":checks,"acceptance_criteria":checks
    }});
    let mut peer = item.clone();
    peer["description"] =
        json!("One additional independent local project entry in a parallel handoff.");
    let props = &mut item["properties"];
    props["reason"] = json!({"type":"string","minLength":1,"maxLength":512,"description":"Why this project and execution shape."});
    props["access"] = json!({"type":"string","enum":["read","write","execute"],"description":"Advisory only. Existing approvals still apply."});
    props["network"] = json!({"type":"boolean","description":"Cannot grant network access."});
    props["after"] = json!({"type":"array","description":"Run IDs that must finish before this work starts.","maxItems":8,"items":{"type":"string","minLength":36,"maxLength":36,"description":"One prerequisite Run ID."}});
    props["shape"] = json!({"type":"string","enum":["direct","sequential","coupled","parallel"],"description":"Execution shape: direct (one owner), sequential (ordered steps), coupled (one owner for shared files), or parallel (independent projects)."});
    props["parallel"] = json!({"type":"array","maxItems":3,"items":peer,"description":"Additional independent local projects only, each with distinct ownership. No dependencies."});
    item
}

pub(crate) fn check_group(root: &Path, p: &Proposal, view: &DeskView) -> Result<()> {
    let state = projection::snapshot(root)?;
    validate_group(&state, &p.project, &p.parallel, view)
}

pub(super) fn validate_group(
    state: &Portfolio,
    primary: &str,
    peers: &[Peer],
    view: &DeskView,
) -> Result<()> {
    let mut directories = BTreeSet::new();
    for alias in std::iter::once(primary).chain(peers.iter().map(|p| p.project.as_str())) {
        let target = dispatch_target(state, alias, &[], Some(view))?;
        if !directories.insert(target) {
            return Err("并行项目不可共用同一登记目录。".into());
        }
    }
    Ok(())
}
