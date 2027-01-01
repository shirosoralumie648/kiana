//! The controller holds its lease throughout capture. This small index is
//! never consulted by a worker and cannot authorize or repeat a launch.
use super::*;
use crate::sessions_cli::headers::open_regular;
use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::Component;
use uuid::Uuid;

const INDEX: &str = "receipt-index.json";
const INVALID: &str = "无法核对自动派工回执索引，请检查原状态目录。";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Index {
    version: u32,
    created_at_ms: u64,
    pub run_id: String,
    pub launch: Option<Launch>,
    pub published: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Launch {
    pub ticket: String,
    pub attempt: u32,
    pub started_at_ms: u64,
}

fn optional_meta(path: &Path) -> Result<Option<fs::Metadata>, String> {
    match path.symlink_metadata() {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(INVALID.into()),
    }
}

pub(in crate::work_cli::auto) fn check_directory(dir: &Path) -> Result<(), String> {
    if dir.as_os_str().is_empty() || dir.components().any(|c| c == Component::ParentDir) {
        return Err(INVALID.into());
    }
    let root = profile::Profile::root(dir);
    for component in root.ancestors() {
        if !component.as_os_str().is_empty()
            && optional_meta(component)?.is_some_and(|meta| !meta.is_dir())
        {
            return Err(INVALID.into());
        }
    }
    Ok(())
}

fn runs(dir: &Path) -> PathBuf {
    kiana_session::personal_home::directory(&profile::Profile::root(dir)).join("work-runs")
}

pub(super) fn archive_exists(dir: &Path, run_id: &str) -> Result<bool, String> {
    check_directory(dir)?;
    let runs = runs(dir);
    let archive = runs.join(run_id);
    for component in [
        runs.parent().ok_or(INVALID)?,
        runs.as_path(),
        archive.as_path(),
    ] {
        if let Some(meta) = optional_meta(component)? {
            if !meta.is_dir() {
                return Err(INVALID.into());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                // SAFETY: geteuid has no caller preconditions.
                if meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
                    return Err(INVALID.into());
                }
            }
        }
    }
    Ok(optional_meta(&archive.join("work-run.json"))?.is_some())
}

impl Index {
    pub(super) fn load(dir: &Path) -> Result<Option<Self>, String> {
        check_directory(dir)?;
        let path = dir.join(INDEX);
        if optional_meta(&path)?.is_none() {
            return Ok(None);
        }
        let file = open_regular(&path).map_err(|_| INVALID)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = file.metadata().map_err(|_| INVALID)?;
            // SAFETY: geteuid reads the effective uid without caller preconditions.
            if meta.mode() & 0o077 != 0
                || meta.nlink() != 1
                || meta.uid() != unsafe { libc::geteuid() }
            {
                return Err(INVALID.into());
            }
        }
        let mut raw = String::new();
        file.take(4097)
            .read_to_string(&mut raw)
            .map_err(|_| INVALID)?;
        if raw.len() > 4096 {
            return Err(INVALID.into());
        }
        let value = kiana_json::parse(&raw).map_err(|_| INVALID)?;
        let index: Self = serde_json::from_value(value).map_err(|_| INVALID)?;
        if index.version != 1 || !is_uuid(&index.run_id) {
            return Err(INVALID.into());
        }
        Ok(Some(index))
    }

    pub(super) fn for_state(dir: &Path, state: &state::AutoState) -> Result<Self, String> {
        match Self::load(dir)? {
            Some(index) if index.created_at_ms == state.created_at_ms => Ok(index),
            Some(_) => Err(INVALID.into()),
            None => {
                // Never silently give a partially deleted run a new identity.
                if optional_meta(&runs(dir))?.is_some() {
                    return Err(INVALID.into());
                }
                let index = Self {
                    version: 1,
                    created_at_ms: state.created_at_ms,
                    run_id: Uuid::new_v4().to_string(),
                    launch: None,
                    published: false,
                };
                index.save(dir)?;
                Ok(index)
            }
        }
    }

    pub(super) fn save(&self, dir: &Path) -> Result<(), String> {
        let value = serde_json::to_value(self).map_err(|_| INVALID)?;
        write_atomic(
            &dir.join(INDEX),
            kiana_json::stringify(&value).as_bytes(),
            AtomicWriteMode::Private,
        )
        .map_err(|_| INVALID.into())
    }
}

pub(super) fn is_uuid(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id)
}
