//! 为更新提示和命令入口生成独立版或包管理器操作。
//! 先按发布版本规则规范化输入，再根据安装方式返回程序和独立参数，
//! 无法识别时提供发布页。展示给用户的命令字符串由同一组参数生成。

use kiana_core::config::PACKAGE_NAME;

use crate::install_context::InstallMethod;

pub(crate) use kiana_core::updates::normalize_release_version as normalize_version;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateAction {
    Command {
        program: &'static str,
        args: Vec<String>,
    },
    Documentation(&'static str),
}

impl UpdateAction {
    pub fn from_install_context(
        method: InstallMethod,
        version: &str,
    ) -> Result<Self, &'static str> {
        let version = normalize_version(version)?;
        let spec = format!("{PACKAGE_NAME}@{version}");
        let (program, args): (_, Vec<&str>) = match method {
            InstallMethod::Standalone => ("kiana", vec!["update", "--self"]),
            InstallMethod::Npm => ("npm", vec!["install", "-g", &spec]),
            InstallMethod::Bun => ("bun", vec!["add", "-g", &spec]),
            InstallMethod::Pnpm => ("pnpm", vec!["add", "-g", &spec]),
            InstallMethod::VitePlus => ("vp", vec!["install", "-g", &spec]),
            InstallMethod::Brew => ("brew", vec!["upgrade", "kiana"]),
            InstallMethod::Other => {
                return Ok(Self::Documentation(
                    "https://github.com/shirosoralumie648/kiana/releases",
                ));
            }
        };
        Ok(Self::Command {
            program,
            args: args.into_iter().map(str::to_owned).collect(),
        })
    }

    pub fn command_args(&self) -> Option<(&str, &[String])> {
        match self {
            Self::Command { program, args } => Some((program, args)),
            Self::Documentation(_) => None,
        }
    }

    pub fn command_str(&self) -> String {
        match self {
            Self::Command { program, args } => format!("{program} {}", args.join(" ")),
            Self::Documentation(url) => (*url).to_owned(),
        }
    }
}
