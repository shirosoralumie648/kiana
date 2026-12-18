//! Editable starting points. No template grants tools, dispatches a project,
//! installs a schedule or contacts an external service.
use super::*;

pub(super) fn role(id: &str, name: &str, duty: &str, standard: &str) -> Role {
    Role {
        id: id.into(),
        name: name.into(),
        duty: duty.into(),
        standard: standard.into(),
        mentor: String::new(),
        tools: vec![],
        knowledge: vec![],
    }
}

pub(super) fn step(id: &str, name: &str, role: &str, instruction: &str, after: &[&str]) -> Step {
    Step {
        id: id.into(),
        name: name.into(),
        role: role.into(),
        instruction: instruction.into(),
        after: after.iter().map(|v| v.to_string()).collect(),
        review: false,
        project: String::new(),
        checks: vec![],
        return_to: String::new(),
    }
}

pub(super) fn flow(name: &str, goal: &str, mut steps: Vec<Step>) -> Flow {
    if let Some(step) = steps.last_mut() {
        step.review = true;
    }
    Flow {
        id: "main".into(),
        name: name.into(),
        goal: goal.into(),
        trigger: Trigger::Manual,
        steps,
    }
}

pub fn templates() -> Vec<Team> {
    vec![product(), editorial(), personal()]
}

fn product() -> Team {
    Team {
        id: "product".into(),
        name: "产品研发组".into(),
        brief: "将需求变成能交给项目现场、逐项验收的开发方案。".into(),
        projects: vec![],
        roles: vec![
            role(
                "product",
                "产品经理",
                "界定问题、用户和目标，排出交付顺序。",
                "明确范围、非目标、验收场景与未决问题。",
            ),
            role(
                "design",
                "交互设计师",
                "梳理关键路径和界面行为。",
                "包含正常、加载、空白和失败状态。",
            ),
            role(
                "eng",
                "技术负责人",
                "分析约束、模块边界、数据和测试。",
                "不假定已读仓库。将未知项列为待核对。",
            ),
            role(
                "qa",
                "质量工程师",
                "合并业务、设计和技术结论，提出可执行的验收计划。",
                "每项可复现，有明确预期与失败处理。",
            ),
        ],
        flows: vec![flow(
            "需求评审",
            "生成一份可以交给研发的方案",
            vec![
                step(
                    "scope",
                    "澄清需求",
                    "product",
                    "提炼用户场景、成功标准和不做的事。",
                    &[],
                ),
                step(
                    "journey",
                    "交互方案",
                    "design",
                    "设计主路径、关键操作、异常恢复。",
                    &["scope"],
                ),
                step(
                    "solution",
                    "技术方案",
                    "eng",
                    "指出实现范围、风险、验证与回滚方式。",
                    &["scope"],
                ),
                step(
                    "handoff",
                    "汇总与验收",
                    "qa",
                    "输出可交给项目的整合方案、验收条件和需要用户拍板的事项。",
                    &["scope", "journey", "solution"],
                ),
            ],
        )],
    }
}

fn editorial() -> Team {
    let mut check = step(
        "review",
        "审校定稿",
        "editor",
        "对照选题和初稿审校。重要证据不足时明确退回原因，通过时给出完整定稿。",
        &["brief", "draft"],
    );
    check.return_to = "draft".into();
    Team {
        id: "editorial".into(),
        name: "内容工作室".into(),
        brief: "从选题、初稿到核对，保留每次修改的依据。".into(),
        projects: vec![],
        roles: vec![
            role(
                "producer",
                "策划",
                "确定受众、切入点与结构。",
                "写明哪些关键信息还没有来源。",
            ),
            role(
                "writer",
                "撰稿人",
                "结合已有材料完成初稿或修改。",
                "用具体例子，区分推断和事实，不杜撰引文。",
            ),
            role(
                "editor",
                "责任编辑",
                "复核事实、逻辑和语气。",
                "提出具体可操作的修改或交付可直接使用的定稿。",
            ),
        ],
        flows: vec![flow(
            "选题到定稿",
            "围绕本次主题撰写一篇短文",
            vec![
                step(
                    "brief",
                    "选题提纲",
                    "producer",
                    "给出一句核心观点与三段式提纲。",
                    &[],
                ),
                step(
                    "draft",
                    "撰写初稿",
                    "writer",
                    "按提纲撰写一份完整初稿。",
                    &["brief"],
                ),
                check,
            ],
        )],
    }
}

fn personal() -> Team {
    Team {
        id: "personal".into(),
        name: "生活助理组".into(),
        brief: "把日常安排做成可选的方案，预订、付款、联络由本人决定。".into(),
        projects: vec![],
        roles: vec![
            role(
                "plan",
                "行程规划师",
                "根据时间、偏好和地点安排活动。",
                "只用提供的信息，不虚构时刻、价格和营业状态。",
            ),
            role(
                "budget",
                "预算助理",
                "列出费用范围和取舍。",
                "区分实际价格和待询价项目，注明假设。",
            ),
            role(
                "host",
                "生活助理",
                "整合选择，列出准备清单。",
                "兼顾个人偏好、时间余量和备选方案。",
            ),
        ],
        flows: vec![flow(
            "活动安排",
            "制定一份活动计划与备选方案",
            vec![
                step(
                    "plan",
                    "安排时间",
                    "plan",
                    "安排路线和时间，写清哪些环节有待确认。",
                    &[],
                ),
                step(
                    "cost",
                    "预估开销",
                    "budget",
                    "列出费用项，明确需要核价的事项。",
                    &[],
                ),
                step(
                    "list",
                    "整理清单",
                    "host",
                    "汇总为按时间排序的清单、备选方案和待确认的问题。",
                    &["plan", "cost"],
                ),
            ],
        )],
    }
}
