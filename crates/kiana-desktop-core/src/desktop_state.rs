use std::{fs, io, path::Path};

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_json::js_object::stringify;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutMode {
    #[default]
    Simple,
    Work,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopStateV1 {
    pub version: u32,
    pub window_bounds: Option<WindowBounds>,
    pub recent_works: Vec<String>,
    pub last_focus_work_uid: Option<String>,
    pub locale: String,
    pub layout_mode: LayoutMode,
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopStateError {
    #[error("Desktop state I/O failed")]
    Io(#[from] io::Error),
    #[error("Invalid desktop state JSON")]
    Json(#[from] serde_json::Error),
    #[error("Unsupported desktop state version")]
    UnsupportedVersion,
}

impl Default for DesktopStateV1 {
    fn default() -> Self {
        Self {
            version: 1,
            window_bounds: None,
            recent_works: vec![],
            last_focus_work_uid: None,
            locale: "zh-CN".into(),
            layout_mode: LayoutMode::Simple,
        }
    }
}

impl DesktopStateV1 {
    pub fn load(path: &Path) -> Result<Self, DesktopStateError> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error.into()),
        };
        #[derive(Deserialize)]
        struct Version {
            #[serde(default)]
            version: u32,
        }
        if serde_json::from_slice::<Version>(&bytes)?.version > 1 {
            return Err(DesktopStateError::UnsupportedVersion);
        }
        let mut state: Self = serde_json::from_slice(&bytes)?;
        state.version = 1;
        Ok(state)
    }

    pub fn save(&self, path: &Path) -> Result<(), DesktopStateError> {
        if self.version != 1 {
            return Err(DesktopStateError::UnsupportedVersion);
        }
        // 在兼容性检查通过后才发布桌面首选项。
        Self::load(path)?;
        write_atomic(
            path,
            stringify(&serde_json::to_value(self)?).as_bytes(),
            AtomicWriteMode::Private,
        )?;
        Ok(())
    }
}
