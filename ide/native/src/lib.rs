//! The extension host is the only consumer. The renderer never imports
//! this module and never receives the loopback bearer or endpoint.
use kiana_desktop_core::{ForegroundStateEngine, HttpSidecarSupervisor, SidecarConfig};
use napi::{Error, Result};
use napi_derive::napi;
use std::path::PathBuf;
use tokio::sync::Mutex;

#[napi]
#[derive(Default)]
pub struct DesktopHost {
    supervisor: Mutex<Option<HttpSidecarSupervisor>>,
}

fn failure(message: &str) -> Error {
    Error::from_reason(message.to_owned())
}

#[napi]
impl DesktopHost {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Called once on the Node-API runtime after workspace trust is granted.
    #[napi]
    pub async fn start(&self, binary: String, root: String) -> Result<()> {
        let mut slot = self.supervisor.lock().await;
        if slot.is_some() {
            return Err(failure("Host already started"));
        }
        let mut config = SidecarConfig::new(PathBuf::from(binary));
        config.terminal_approvals = cfg!(target_os = "linux");
        config.project_environment = true;
        config.cwd = Some(PathBuf::from(root));
        *slot = Some(HttpSidecarSupervisor::start(
            &tokio::runtime::Handle::current(),
            config,
        ));
        Ok(())
    }

    /// Wait without holding the guard. Shutdown can interrupt startup.
    #[napi]
    pub async fn endpoint(&self) -> Result<String> {
        let pending = self
            .supervisor
            .lock()
            .await
            .as_ref()
            .ok_or_else(|| failure("Host stopped"))?
            .endpoint();
        let value = pending
            .await
            .map_err(|e| failure(&format!("Host unavailable ({e:?})")))?;
        Ok(kiana_json::stringify_native(&serde_json::json!(value)))
    }

    #[napi]
    pub async fn stop(&self) {
        let current = self.supervisor.lock().await.take();
        if let Some(host) = current {
            host.stop().await;
        }
    }
}

/// Reuse the same snapshot validation and gap detection as other native
/// clients. An invalid frame asks the JS client to fetch a fresh snapshot.
#[napi]
#[derive(Default)]
pub struct Foreground {
    state: ForegroundStateEngine,
}

#[napi]
impl Foreground {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn install(&mut self, snapshot: String) -> Result<()> {
        let next =
            serde_json::from_str(&snapshot).map_err(|_| failure("Invalid foreground snapshot"))?;
        self.state
            .install_snapshot(next)
            .map_err(|_| failure("Foreground resync required"))
    }

    #[napi]
    pub fn receive(&mut self, line: String, at_ms: i64) -> Result<()> {
        self.state
            .receive_line(line.as_bytes(), at_ms.max(0) as u64)
            .map_err(|_| failure("Foreground resync required"))?;
        Ok(())
    }

    #[napi]
    pub fn snapshot(&self) -> Result<String> {
        Ok(kiana_json::stringify_native(&serde_json::json!(
            self.state.snapshot()
        )))
    }
}

/// Return a routing category only. Credentials and custom origins never
/// leave the existing CLI account client.
#[napi]
pub fn pm_location() -> Result<String> {
    match kiana_config::cloud::pm::location() {
        Ok(location) if location == "local" || location == "cloud" => Ok(location),
        Ok(_) => Ok("selfhost".into()),
        Err(_) => Err(failure("请检查个人设置中的 pm.location。")),
    }
}

/// The extension calls this only after native confirmation and while idle.
#[napi]
pub fn save_default(root: String, key: String, value: String, expected: i64) -> Result<()> {
    use kiana_config::settings::{SettingsManager, editor};
    let change = serde_json::from_str(&value).map_err(|_| failure("不支持的设置值。"))?;
    let version = u64::try_from(expected).map_err(|_| failure("设置版本无效。"))?;
    editor::save_default(
        &SettingsManager::create_default(&root),
        &key,
        change,
        version,
    )
    .map_err(failure)
}
