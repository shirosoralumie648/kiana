//! Model declarations and strict runtime schemas for plan tools.
use super::*;

/// Enrich only the built-in executor's schema on the provider request. Runtime
/// validation keeps raw values for the plan parser instead of coercing them.
pub(in crate::agent_session) fn describe_steps(tool: &mut kiana_ai::types::Tool) {
    let plan_tool = match tool.name.as_str() {
        UPDATE_PLAN_NAME => PlanTool::UpdatePlan,
        TODO_WRITE_NAME => PlanTool::TodoWrite,
        _ => return,
    };
    if tool.parameters == plan_tool.schema(false) {
        tool.parameters = plan_tool.schema(true);
    }
}

impl PlanTool {
    pub(super) fn schema(self, provider: bool) -> Value {
        // 通用工具校验器会强制转换类型并先于执行器报错。参数描述交给模型，严格校验
        // 由执行器完成，确保不会隐式转换输入，并保留计划工具的固定错误文案。
        let mut schema = match self {
            Self::UpdatePlan => json!({
                "type": "object",
                "required": ["plan"],
                "properties": {
                    "plan": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "description": "One ordered plan step.",
                            "required": ["step", "status"],
                            "properties": {
                                "step": {"type": "string", "minLength": 1, "description": "Short nonempty description of the plan step."},
                                "status": {"type": "string", "enum": ["pending", "in_progress", "completed", "blocked"], "description": "Current status: pending, in_progress, completed, or blocked."},
                                "activeForm": {"type": "string", "description": "Present-continuous label shown while the item is in progress, for example \"Reviewing the requirements\". Optional for update_plan steps."}
                            }
                        },
                        "description": "Required array of steps, in order. Each item has a nonempty step string, a status (pending, in_progress, completed, or blocked), and optionally an activeForm string. Use [] to clear the plan.",
                        "examples": [[{"step": "Review the requirements", "status": "in_progress"}]]
                    },
                    "explanation": {"type": "string", "description": "Optional string explaining the plan update."}
                }
            }),
            Self::TodoWrite => json!({
                "type": "object",
                "required": ["todos"],
                "properties": {
                    "todos": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "description": "One ordered todo item.",
                            "required": ["content", "status", "activeForm"],
                            "properties": {
                                "content": {"type": "string", "minLength": 1, "description": "Short nonempty description of the todo item."},
                                "status": {"type": "string", "enum": ["pending", "in_progress", "completed"], "description": "Current status: pending, in_progress, or completed."},
                                "activeForm": {"type": "string", "description": "Present-continuous label shown while the item is in progress, for example \"Reviewing the requirements\". Required for TodoWrite items."}
                            }
                        },
                        "description": "Required array of todos, in order. Each item has nonempty content and activeForm strings and a status (pending, in_progress, or completed). Use [] to clear the list.",
                        "examples": [[{"content": "Review the requirements", "activeForm": "Reviewing the requirements", "status": "in_progress"}]]
                    }
                }
            }),
            Self::Enter | Self::Exit => json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        };
        if !provider && matches!(self, Self::UpdatePlan | Self::TodoWrite) {
            let properties = schema["properties"]
                .as_object_mut()
                .expect("plan schema properties");
            let list = if matches!(self, Self::UpdatePlan) {
                "plan"
            } else {
                "todos"
            };
            let field = properties
                .get_mut(list)
                .and_then(Value::as_object_mut)
                .expect("plan list schema");
            field.remove("type");
            field.remove("items");
            if let Some(explanation) = properties
                .get_mut("explanation")
                .and_then(Value::as_object_mut)
            {
                explanation.remove("type");
            }
        }
        schema
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_plan_schema_is_descriptive_without_coercing_runtime_arguments() {
        for (tool, list, label) in [
            (PlanTool::UpdatePlan, "plan", "step"),
            (PlanTool::TodoWrite, "todos", "content"),
        ] {
            let runtime = tool.schema(false);
            let provider = tool.schema(true);
            assert!(runtime["properties"][list].get("type").is_none());
            assert_eq!(provider["properties"][list]["type"], "array");
            let item = &provider["properties"][list]["items"];
            assert_eq!(item["properties"][label]["type"], "string");
            for name in [label, "status", "activeForm"] {
                assert!(
                    item["properties"][name]["description"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty())
                );
            }
        }
    }
}
