use std::sync::LazyLock;

use kiana_core::config::PACKAGE_NAME;
use regex::Regex;

use crate::install_context::InstallMethod;

static RELEASE_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?\z")
        .expect("release version pattern is valid")
});

pub(crate) fn normalize_version(version: &str) -> Result<&str, &'static str> {
    let trimmed = kiana_json::js_trim(version);
    let version = trimmed.strip_prefix('v').unwrap_or(trimmed);
    if RELEASE_VERSION.is_match(version) {
        Ok(version)
    } else {
        Err("invalid release version")
    }
}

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
