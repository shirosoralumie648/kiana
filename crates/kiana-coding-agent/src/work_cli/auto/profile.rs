//! A throwaway personal profile for one unattended run. The user's own
//! profile (home, agent dir, session dir) is only read for model settings;
//! every child process points at directories under the state dir instead.

use super::*;
use std::process::Stdio;

const KEEP_ENV: [&str; 4] = [
    "KIANA_PACKAGE_DIR",
    "KIANA_OFFLINE",
    "KIANA_SANDBOX",
    "KIANA_SKIP_VERSION_CHECK",
];

pub(super) struct Profile {
    pub home: PathBuf,
    pub agent: PathBuf,
    pub sessions: PathBuf,
    pub continuity: PathBuf,
    pub plans: PathBuf,
    pub root: PathBuf,
}

impl Profile {
    pub(super) fn root(state_dir: &Path) -> PathBuf {
        let profile = state_dir.join("profile");
        kiana_session::workspace_home::root(&profile.join("agent"), Some(&profile.join("sessions")))
    }

    pub(super) fn create(state_dir: &Path) -> Result<Profile, String> {
        let base = state_dir.join("profile");
        let home = base.join("home");
        let agent = base.join("agent");
        let sessions = base.join("sessions");
        let continuity = base.join("continuity");
        let plans = base.join("plans");
        for dir in [&home, &agent, &sessions, &continuity, &plans] {
            std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        }
        for sub in ["config", "data", "cache", "state"] {
            std::fs::create_dir_all(home.join(sub)).map_err(|error| error.to_string())?;
        }
        seed_models(&agent)?;
        seed_settings(&agent)?;
        let root = Self::root(state_dir);
        Ok(Profile {
            home,
            agent,
            sessions,
            continuity,
            plans,
            root,
        })
    }

    pub(super) fn apply_env(&self, command: &mut tokio::process::Command) {
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if name.starts_with("KIANA_") && !KEEP_ENV.contains(&name.as_ref()) {
                command.env_remove(name.as_ref());
            }
        }
        command.env("HOME", &self.home);
        command.env("USERPROFILE", &self.home);
        command.env("KIANA_CODING_AGENT_DIR", &self.agent);
        command.env("KIANA_CODING_AGENT_SESSION_DIR", &self.sessions);
        command.env("KIANA_CONTINUITY_DIR", &self.continuity);
        command.env("KIANA_PLANS_DIR", &self.plans);
        command.env("XDG_CONFIG_HOME", self.home.join("config"));
        command.env("XDG_DATA_HOME", self.home.join("data"));
        command.env("XDG_CACHE_HOME", self.home.join("cache"));
        command.env("XDG_STATE_HOME", self.home.join("state"));
        command.env("KIANA_SKIP_VERSION_CHECK", "1");
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "临时个人档案的隔离子进程入口，需先建 Command 再覆写 HOME/XDG 与 KIANA_* 环境"
    )]
    pub(super) fn command(
        &self,
        exe: &Path,
        cwd: &Path,
        offline: bool,
        no_config: bool,
    ) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(exe);
        command.current_dir(cwd);
        command.stdin(Stdio::null());
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());
        command.kill_on_drop(true);
        self.apply_env(&mut command);
        if no_config {
            command.arg("--no-config");
        }
        if offline || kiana_core::config::offline_override_enabled() {
            command.arg("--offline");
        }
        command
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "把模型配置和凭据复制进临时个人档案的隔离目录"
)]
fn seed_models(agent: &Path) -> Result<(), String> {
    let source = kiana_core::config::get_agent_dir();
    for name in ["models.json", "auth.json"] {
        let from = source.join(name);
        let bytes = match std::fs::read(&from) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("{}: {error}", from.display())),
        };
        let to = agent.join(name);
        std::fs::write(&to, bytes).map_err(|error| error.to_string())?;
        if name == "auth.json" {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o600))
                    .map_err(|error| error.to_string())?;
            }
        }
    }
    Ok(())
}

#[expect(
    clippy::disallowed_methods,
    reason = "把默认渠道和模型写进临时个人档案设置"
)]
fn seed_settings(agent: &Path) -> Result<(), String> {
    let source = kiana_core::config::get_agent_dir().join("settings.json");
    let Ok(text) = std::fs::read_to_string(&source) else {
        return Ok(());
    };
    let Ok(value) = kiana_json::parse(&text) else {
        return Ok(());
    };
    let mut settings = serde_json::Map::new();
    for key in ["defaultProvider", "defaultModel"] {
        if let Some(field) = value.get(key) {
            settings.insert(key.to_owned(), field.clone());
        }
    }
    if settings.is_empty() {
        return Ok(());
    }
    let value = serde_json::Value::Object(settings);
    let text = kiana_json::js_object::stringify_pretty(&value, 2);
    std::fs::write(agent.join("settings.json"), text).map_err(|error| error.to_string())
}
