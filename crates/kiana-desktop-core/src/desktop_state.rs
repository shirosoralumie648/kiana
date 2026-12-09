//! Versioned desktop preferences with disk loading and atomic replacement.

use std::{fs, io, path::Path};

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_json::js_object::stringify;
use serde::{Deserialize, Serialize};

/// Desktop window coordinates and dimensions saved in the user's preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Desktop presentation modes stored with the window state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutMode {
    #[default]
    Simple,
    Work,
}

/// Version-one preferences persisted by the desktop shell.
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

/// Read, format, or version failures while loading or saving desktop preferences.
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
    /// Loads desktop preferences, returning defaults if the file is absent and rejecting future versions.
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

    /// Atomically saves version-one preferences after checking that the destination can be read by this version.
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
