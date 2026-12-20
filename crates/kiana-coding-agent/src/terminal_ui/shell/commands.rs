//! The terminal registry owns descriptions and cross-view routing. Keep
//! dynamic skills, history and team-specific actions in their own scope.
use super::Tab;
use crate::terminal_ui::menu::Choice;

pub(crate) const AGENT: &[(&str, &str)] = &[
    ("model", "选择对话模型"),
    ("settings", "使用数据偏好  ·  telemetry.product"),
    ("model info", "查看当前模型能力与请求记录"),
    ("model refresh", "刷新渠道列表与本地模型配置"),
    ("plan", "先做计划  ·  /plan off 退出"),
    ("plan edit", "编辑计划正文"),
    ("plan approve", "提交当前计划审批"),
    ("status", "查看当前会话"),
    ("init", "分析项目并预览 AGENTS.md 草稿"),
    ("trust", "更改信任并重载项目资源"),
    ("login", "登录模型渠道  ·  API 密钥"),
    ("logout", "退出模型渠道"),
    ("compact", "压缩当前对话，可附加保留要求"),
    ("undo", "撤销上一轮的代码和对话"),
    ("rewind", "选择回退点和范围  ·  双按 Esc"),
    ("effort", "调整推理强度"),
    ("skills", "选择、安装和管理技能"),
    ("mcp", "管理服务器、工具与授权"),
    ("history", "查找输入历史  ·  Ctrl+R"),
    ("permissions", "查看或切换权限"),
    ("approvals", "处理正在执行的派工审批"),
    ("tools", "展开或折叠工具输出  ·  Ctrl+O"),
    ("context", "估算下次请求的上下文占用"),
    ("runtime", "检查渠道、模型和遥测"),
    ("usage", "查看用量"),
    ("cost", "查看本次会话费用"),
    ("todos", "查看计划步骤"),
    ("tasks", "检查后台任务"),
    ("ultra", "多方案比较  ·  /ultra 目标"),
    ("agents", "查看可用的子代理"),
    ("attach", "添加图片  ·  /attach 路径"),
    ("detach", "移除待发送的图片"),
    ("copy", "复制最近一次回复"),
    ("rename", "重命名会话  ·  /rename 名称"),
    ("help", "快捷键与使用说明"),
    ("quit", "退出终端"),
];
pub(crate) const WORK: &[(&str, &str)] = &[
    ("next", "定位优先事项  ·  Ctrl+G"),
    ("pmp", "按交付组队  ·  主 PM"),
    ("flat", "手动分工，无需模型"),
    ("owners", "分工与阻塞"),
    ("home", "私人管家  ·  F1"),
    ("progress", "进行中  ·  F2"),
    ("dispatch", "核对当前派工卡"),
    ("files", "产物空间  ·  F3"),
    ("flows", "工作流程  ·  F4"),
    ("people", "团队成员  ·  F5"),
    ("projects", "项目进展  ·  F6"),
    ("teams", "我的团队和模板  ·  F7"),
    ("new", "设计新团队  ·  Ctrl+N"),
    ("design", "完善团队和流程"),
    ("work agenda", "个人待办"),
    ("work personal", "个人记忆"),
    ("work portfolio", "项目概览"),
    ("pmp skills", "查看管理技能"),
    ("ask", "与成员单聊  ·  /ask 成员名"),
    ("teach", "成员带教  ·  /teach 成员名"),
    ("web", "本机网页和私人链接"),
];
pub(crate) const TABS: &[(&str, &str)] = &[("agent", "切换到 Agent"), ("work", "切换到私人管家")];
pub(crate) const HELP: &str = "Ctrl+Tab、F12 或 Ctrl+6 切换标签    /agent    /work\nCtrl+P 命令    /model 选择模型    /effort 推理强度    /permissions 权限\nWork 中按 Ctrl+X 切换管家、进行中、团队    /dispatch 派工卡    /ultra 多方案比较";

fn common(id: &str) -> bool {
    matches!(
        id,
        "approvals"
            | "context"
            | "cost"
            | "effort"
            | "help"
            | "model"
            | "model info"
            | "model refresh"
            | "permissions"
            | "quit"
            | "runtime"
            | "settings"
            | "status"
            | "tasks"
            | "ultra"
            | "usage"
    )
}
fn contains(list: &[(&str, &str)], name: &str) -> bool {
    list.iter().any(|(id, _)| *id == name)
}
pub(crate) fn work_command(name: &str) -> bool {
    !contains(AGENT, name)
        && name != "new"
        && name != "files"
        && (contains(WORK, name)
            || matches!(name, "board" | "artifacts" | "members" | "team" | "pm"))
}
pub(crate) fn agent_command(name: &str) -> bool {
    !common(name)
        && !contains(WORK, name)
        && name != "history"
        && (contains(AGENT, name) || matches!(name, "resume" | "fork" | "diff"))
}
pub(crate) fn add(items: &mut Vec<Choice>, view: Tab, connected: bool) {
    let mut add = |id: &str, hint: &str| {
        if !items.iter().any(|item| item.id == id) {
            items.push(Choice::new(id, &format!("/{id}"), hint));
        }
    };
    if view == Tab::Work {
        for &(id, hint) in WORK {
            add(id, hint)
        }
        for &(id, hint) in AGENT {
            if common(id) || connected && agent_command(id) {
                add(id, hint)
            }
        }
    } else if connected {
        for &(id, hint) in WORK {
            if work_command(id) {
                add(id, hint)
            }
        }
    }
    if connected {
        for &(id, hint) in TABS {
            add(id, hint)
        }
    }
}
