//! Fixed notifications for long or background Agent turns.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use kiana_config::settings::schema::NotifyMode;
use kiana_session::AgentSession;

const THRESHOLD: Duration = Duration::from_secs(10);
const MAX_CONFIG_BYTES: u64 = 128 * 1024;

pub(super) struct Notifier {
    started: Option<Instant>,
    focused: bool,
    approval_sent: bool,
}

impl Default for Notifier {
    fn default() -> Self {
        Self {
            started: None,
            focused: true,
            approval_sent: false,
        }
    }
}

fn eligible(elapsed: Duration, focused: bool) -> bool {
    !focused || elapsed >= THRESHOLD
}

impl Notifier {
    pub(super) fn start(&mut self) {
        self.started = Some(Instant::now());
        self.approval_sent = false;
    }

    pub(super) fn focus(&mut self, focused: bool) {
        self.focused = focused;
    }

    pub(super) fn approval(&mut self, session: &AgentSession) {
        if !self.approval_sent
            && self
                .started
                .is_some_and(|t| eligible(t.elapsed(), self.focused))
        {
            self.approval_sent = true;
            send(session, "Kiana：需要审批");
        }
    }

    pub(super) fn finish(&mut self, session: &AgentSession, failed: bool) {
        let Some(started) = self.started.take() else {
            return;
        };
        if eligible(started.elapsed(), self.focused) {
            send(
                session,
                if failed {
                    "Kiana：任务已停止"
                } else {
                    "Kiana：任务已完成"
                },
            );
        }
    }
}

/// 流程停在人工确认时提醒用户（复用 `ui.notify` / `ui.notifyCommand`）。
pub(super) fn flow_gate(session: &AgentSession) {
    send(session, "Kiana：流程停在人工确认");
}

// A command may come only from an explicit user-level command declaration.
// Project/local overrides can change the selected mode but never command argv.
fn command_from_user(effective: NotifyMode, user: &serde_json::Value) -> Option<Vec<String>> {
    let ui = user.get("ui")?.as_object()?;
    if effective != NotifyMode::Command || ui.get("notify")?.as_str()? != "command" {
        return None;
    }
    let argv: Vec<String> = ui
        .get("notifyCommand")?
        .as_array()?
        .iter()
        .map(|arg| arg.as_str().map(str::to_owned))
        .collect::<Option<_>>()?;
    if argv.is_empty()
        || argv.len() > 32
        || argv
            .iter()
            .any(|s| s.is_empty() || s.len() > 4096 || s.contains('\0'))
    {
        return None;
    }
    Some(argv)
}

fn outside(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().all(|root| !path.starts_with(root))
}

// Read the user's own settings file, not the merged project setting. An
// injected alternate user layer cannot supply the command by itself.
fn user_config(agent_dir: &Path, roots: &[PathBuf]) -> Option<serde_json::Value> {
    let directory = agent_dir.canonicalize().ok()?;
    if !outside(&directory, roots) {
        return None;
    }
    let path = directory.join("settings.json");
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_CONFIG_BYTES {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions and does not change process state.
        if meta.uid() != unsafe { libc::geteuid() } {
            return None;
        }
    }
    let canonical = path.canonicalize().ok()?;
    if !canonical.starts_with(&directory) || !outside(&canonical, roots) {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // Open a reparse point itself.
    }
    let file = options.open(canonical).ok()?;
    let opened = file.metadata().ok()?;
    if !opened.is_file() || opened.len() > MAX_CONFIG_BYTES {
        return None;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if opened.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        if opened.uid() != unsafe { libc::geteuid() } {
            return None;
        }
    }
    let mut file = file.take(MAX_CONFIG_BYTES + 1);
    let mut data = Vec::new();
    file.read_to_end(&mut data).ok()?;
    if data.len() as u64 > MAX_CONFIG_BYTES {
        return None;
    }
    kiana_json::parse_native(std::str::from_utf8(&data).ok()?).ok()
}

// Resolve before spawning, reject relative PATH components and all project
// executables. The resulting argv is passed directly, never through a shell.
fn executable(program: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let path = Path::new(program);
    #[cfg(windows)]
    if path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        return None;
    }
    let candidates: Vec<PathBuf> = if path.is_absolute() {
        vec![path.to_path_buf()]
    } else if path.components().count() == 1 {
        std::env::split_paths(&std::env::var_os("PATH")?)
            .filter(|p| p.is_absolute())
            .map(|p| p.join(path))
            .collect()
    } else {
        return None;
    };
    candidates
        .into_iter()
        .filter_map(|p| p.canonicalize().ok())
        .find(|p| outside(p, roots) && p.is_file())
}

#[expect(
    clippy::disallowed_methods,
    reason = "桌面通知程序按平台与用户配置选择，需保留 detach、忽略失败与参数语义"
)]
fn send(session: &AgentSession, text: &'static str) {
    let settings = session.settings_manager();
    let effective = settings
        .get_settings()
        .ui
        .and_then(|ui| ui.notify)
        .unwrap_or_default();
    match effective {
        NotifyMode::Off => {}
        NotifyMode::Bell => {
            let _ = std::io::stderr().write_all(b"\x07");
        }
        NotifyMode::Osc9 => {
            let _ = write!(std::io::stderr(), "\x1b]9;{text}\x07");
        }
        NotifyMode::Command => {
            let Some(roots) = [
                PathBuf::from(session.session_cwd()),
                std::env::current_dir().unwrap_or_default(),
            ]
            .iter()
            .map(|p| p.canonicalize().ok())
            .collect::<Option<Vec<_>>>() else {
                return;
            };
            let Some(user) = user_config(&settings.agent_dir(), &roots) else {
                return;
            };
            let Some(argv) = command_from_user(effective, &user) else {
                return;
            };
            let Some(program) = executable(&argv[0], &roots) else {
                return;
            };
            let Ok(workdir) = settings.agent_dir().canonicalize() else {
                return;
            };
            let safe_path = std::env::var_os("PATH")
                .and_then(|path| {
                    std::env::join_paths(std::env::split_paths(&path).filter_map(|entry| {
                        if !entry.is_absolute() {
                            return None;
                        }
                        let entry = entry.canonicalize().ok()?;
                        outside(&entry, &roots).then_some(entry)
                    }))
                    .ok()
                })
                .unwrap_or_default();
            let Ok(runtime) = tokio::runtime::Handle::try_current() else {
                return;
            };
            runtime.spawn(async move {
                let mut cmd = tokio::process::Command::new(program);
                cmd.args(&argv[1..])
                    .current_dir(workdir)
                    .env("PATH", safe_path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true);
                if let Ok(mut child) = cmd.spawn()
                    && tokio::time::timeout(Duration::from_secs(5), child.wait())
                        .await
                        .is_err()
                {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn threshold_and_focus() {
        assert!(!eligible(Duration::from_millis(9999), true));
        assert!(eligible(Duration::from_secs(10), true));
        assert!(eligible(Duration::ZERO, false));
        let mut notifier = Notifier::default();
        assert!(notifier.focused && notifier.started.is_none());
        notifier.focus(false);
        notifier.start();
        assert!(!notifier.focused && !notifier.approval_sent);
    }

    #[test]
    fn command_requires_explicit_user_mode_and_literal_argv() {
        let user = json!({"ui":{"notify":"command","notifyCommand":["/bin/echo", "literal"]}});
        assert_eq!(
            command_from_user(NotifyMode::Command, &user).unwrap(),
            ["/bin/echo", "literal"]
        );
        assert!(command_from_user(NotifyMode::Bell, &user).is_none());
        assert!(
            command_from_user(
                NotifyMode::Command,
                &json!({"ui":{"notifyCommand":["/bin/echo"]}})
            )
            .is_none()
        );
        assert!(
            command_from_user(
                NotifyMode::Command,
                &json!({"ui":{"notify":"command","notifyCommand":"echo hi"}})
            )
            .is_none()
        );
        assert!(
            command_from_user(
                NotifyMode::Command,
                &json!({"ui":{"notify":"command","notifyCommand":[]}})
            )
            .is_none()
        );
    }

    #[test]
    fn user_config_is_bounded_and_separate_from_project() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        let agent = tmp.path().join("agent");
        std::fs::create_dir(&project).unwrap();
        std::fs::create_dir(&agent).unwrap();
        let settings = agent.join("settings.json");
        std::fs::write(
            &settings,
            r#"{"ui":{"notify":"command","notifyCommand":["/bin/echo","ok"]}}"#,
        )
        .unwrap();
        let roots = [project.canonicalize().unwrap()];
        let value = user_config(&agent, &roots).unwrap();
        assert!(command_from_user(NotifyMode::Command, &value).is_some());
        std::fs::write(&settings, vec![b'x'; MAX_CONFIG_BYTES as usize + 1]).unwrap();
        assert!(user_config(&agent, &roots).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_user_settings_are_rejected() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        let agent = tmp.path().join("agent");
        std::fs::create_dir(&project).unwrap();
        std::fs::create_dir(&agent).unwrap();
        let source = project.join("settings.json");
        std::fs::write(&source, "{}").unwrap();
        symlink(source, agent.join("settings.json")).unwrap();
        assert!(user_config(&agent, &[project.canonicalize().unwrap()]).is_none());
    }

    #[test]
    fn relative_and_workspace_executables_are_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let file = root.join("notify");
        std::fs::write(&file, "not a command").unwrap();
        assert!(executable(file.to_str().unwrap(), std::slice::from_ref(&root)).is_none());
        assert!(executable("./notify", std::slice::from_ref(&root)).is_none());
        assert!(user_config(&root, std::slice::from_ref(&root)).is_none());
    }
}
