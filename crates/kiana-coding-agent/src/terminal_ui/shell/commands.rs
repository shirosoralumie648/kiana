//! The terminal registry owns descriptions and cross-view routing. Keep
//! dynamic skills, history and team-specific actions in their own scope.
use super::Tab;
use crate::terminal_ui::menu::Choice;

pub(crate) const AGENT: &[(&str, &str)] = &[
    ("model", "选择对话模型"),
    ("settings", "模型、权限、界面、提醒和匿名使用数据"),
    ("model info", "查看当前模型能力与请求记录"),
    ("model refresh", "刷新渠道列表与本地模型配置"),
    ("plan", "先做计划  ·  /plan off 退出"),
    ("goal", "长期目标  ·  /goal 目标"),
    ("plan edit", "编辑计划正文"),
    ("plan approve", "提交当前计划审批"),
    ("status", "查看当前会话"),
    ("flow", "运行项目里的流程  ·  预览、人工确认、继续"),
    ("init", "分析项目并预览 AGENTS.md 草稿"),
    ("trust", "更改信任并重载项目资源"),
    ("login", "登录模型渠道  ·  API 密钥"),
    ("logout", "退出模型渠道"),
    ("compact", "压缩当前对话，可附加保留要求"),
    ("undo", "撤销上一轮的代码和对话，可逐轮撤销"),
    ("redo", "撤回最近一次撤销"),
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
    ("usage", "查看本会话用量和缓存命中率"),
    ("cost", "查看本次会话费用"),
    ("todos", "查看计划步骤"),
    ("tasks", "检查后台任务"),
    ("ultra", "多方案比较  ·  /ultra 目标"),
    ("agents", "查看可用的子代理"),
    ("attach", "添加图片  ·  /attach 路径"),
    ("detach", "移除待发送的图片"),
    ("copy", "复制最近一次回复"),
    ("phone", "在手机上继续"),
    (
        "recover",
        "核对中断状态 · continue 继续 / restart 取回草稿 / discard 不用了",
    ),
    ("answer brief", "摘录完成的长答，可查看原文"),
    ("answer source", "展开最近完成答复的原文"),
    ("correct sources", "查找可保留的历史段落"),
    ("rename", "重命名会话  ·  /rename 名称"),
    ("config", "读取或写入配置  ·  get / set"),
    ("theme", "预览并保存主题"),
    ("hooks", "查看和启停钩子"),
    ("scoped-models", "选择本会话的模型范围"),
    ("reload", "重载设置、技能、MCP 和项目指令"),
    ("autocompact", "自动压缩  ·  on / off"),
    ("fast", "切换快速模型"),
    ("thinking", "调整推理强度  ·  /effort"),
    ("name", "重命名会话  ·  /rename"),
    ("session", "查看会话信息  ·  /status"),
    ("doctor", "运行环境诊断"),
    ("stats", "查看使用统计"),
    ("tree", "切换会话分支"),
    ("export", "导出本地会话到新文件"),
    ("memory", "检查其他记忆  ·  /memory status 查看状态"),
    ("memory preview start", "先在本地预览本轮会附加的记忆"),
    ("dream", "整理持久记忆"),
    ("worktree", "查看和管理 Git 工作树"),
    ("review", "审查项目改动"),
    ("security-review", "安全审查"),
    ("commit", "准备 Git 提交"),
    ("pr", "准备拉取请求"),
    ("ide", "查看编辑器连接"),
    ("bug", "在本地准备问题报告"),
    ("release-notes", "查看最近发布说明"),
    ("changelog", "查看更新记录"),
    ("hotkeys", "查看快捷键"),
    ("help", "快捷键与使用说明"),
    ("quit", "退出终端"),
];
// Agent-only spellings and minimum argument counts. The longer spellings
// stay out of the cross-view routing table, which operates on the first word.
pub(crate) const AGENT_SUBCOMMANDS: &[(&str, usize)] = &[
    ("model add", 0),
    ("model all", 0),
    ("model vision", 0),
    ("plan status", 0),
    ("permissions report", 0),
    ("skills check", 1),
    ("skills compare", 2),
    ("skills copies", 0),
    ("context check", 0),
    ("context history", 2),
    ("context peek", 0),
    ("context undo", 0),
    ("theme light", 0),
    ("theme dark", 0),
    ("theme system", 0),
    ("memory status", 0),
    ("memory check", 0),
    ("memory list", 0),
    ("memory show", 1),
    ("ide status", 0),
    ("ide connect", 0),
    ("diff staged", 0),
    ("tasks closeout", 0),
    ("tasks closeout finish", 0),
    ("tasks closeout continue", 1),
    ("tasks closeout stop", 0),
    ("tasks closeout cancel", 1),
];

pub(crate) const WORK: &[(&str, &str)] = &[
    ("next", "跳到等你处理的第一件事 · F9"),
    ("answer brief", "摘录最近完成的长答"),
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
        && name != "goal"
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
