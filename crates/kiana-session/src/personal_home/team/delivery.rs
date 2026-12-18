//! A project-backed starting point. Permissions are chosen explicitly, and
//! the normal project handoff remains the only way to execute the middle step.
use super::*;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectSetup {
    pub project: String,
    #[serde(default)]
    pub name: String,
    pub goal: String,
    pub checks: Vec<String>,
    #[serde(default)]
    pub write: bool,
    #[serde(default)]
    pub shell: bool,
}

impl ProjectSetup {
    pub(super) fn definition(self) -> Result<Team> {
        ensure(
            self.shell
                || self
                    .checks
                    .iter()
                    .all(|x| !x.trim().to_ascii_lowercase().starts_with("tests_passed:")),
            "运行测试需要命令行工具。请核对权限或改用文件验收。",
        )?;
        let project = self.project;
        let name = if self.name.trim().is_empty() {
            format!("{project} 交付组")
        } else {
            self.name
        };
        let mut tools = vec!["read", "ls", "find", "grep"];
        if self.write {
            tools.extend(["edit", "write"]);
        }
        if self.shell {
            tools.push("bash");
        }
        let mut owner = templates::step(
            "plan",
            "拆解与确认",
            "lead",
            "列出最小交付范围、项目现场要核实的问题、验证和回滚步骤。等用户确认方案。",
            &[],
        );
        owner.review = true;
        let mut site = templates::step(
            "execute",
            "项目执行与验收",
            "engineer",
            "按已确认的方案在项目现场执行，遵守项目约定和工具权限。无法通过验收时，说明哪项检查未通过和具体原因。",
            &["plan"],
        );
        site.project = project.clone();
        site.checks = self.checks;
        let mut engineer = templates::role(
            "engineer",
            "研发工程师",
            "在登记目录内完成已确认的工作，保留用户已有修改。",
            "核对现场与目标，提交可独立检查的结果。",
        );
        engineer.tools = tools.into_iter().map(str::to_owned).collect();
        let summary = templates::step(
            "report",
            "交付报告",
            "reviewer",
            "按已确认范围对照独立回执，列出实际通过的检查、证据版本与仍未核实的内容。不可推断代码已合并或上线。",
            &["plan", "execute"],
        );
        let mut flow = templates::flow("项目交付", "", vec![owner, site, summary]);
        flow.goal = self.goal;
        let t = Team {
            id: new_id("t"),
            name,
            brief: format!(
                "围绕 {project} 管理项目。先确认方案，在项目端执行，再向你报告验收依据。"
            ),
            projects: vec![project],
            roles: vec![
                templates::role(
                    "lead",
                    "项目经理",
                    "澄清范围与验收依据，识别需要用户拍板的事项。",
                    "为现场给出可验证的交付方案，标注未知项。",
                ),
                engineer,
                templates::role(
                    "reviewer",
                    "交付负责人",
                    "根据现场验收记录对照原方案。",
                    "区分已验证范围、未验证内容和下一步决策。",
                ),
            ],
            flows: vec![flow],
        };
        t.validate()?;
        Ok(t)
    }

    pub(super) fn parse(project: &str, goal: &str, options: &[&str]) -> Result<Self> {
        let mut config = Self {
            project: project.into(),
            name: String::new(),
            goal: goal.into(),
            checks: vec![],
            write: false,
            shell: false,
        };
        let mut rest = options;
        const USAGE: &str = concat!(
            "用法 team delivery <项目别名> <目标> --accept <条件> ",
            "[--name <团队名称>] [--write] [--bash]"
        );
        while let Some((arg, tail)) = rest.split_first() {
            match (*arg, tail) {
                ("--accept", [criterion, more @ ..]) => {
                    config.checks.push((*criterion).into());
                    rest = more;
                }
                ("--name", [name, more @ ..]) if config.name.is_empty() => {
                    config.name = (*name).into();
                    rest = more;
                }
                ("--write", _) if !config.write => {
                    config.write = true;
                    rest = tail;
                }
                ("--bash", _) if !config.shell => {
                    config.shell = true;
                    rest = tail;
                }
                _ => return Err(USAGE.into()),
            }
        }
        Ok(config)
    }
}
