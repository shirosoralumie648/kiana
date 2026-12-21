//! Serialize host decisions in the local profile. The project cannot seed
//! a candidate by adding files to its skill search paths.
use super::*;
use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_core::file_lock::FileLock;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const INVALID: &str = "项目技能记录不可读，继续使用内置规则。";
const CAP: u64 = 2 * 1024 * 1024;

pub(super) struct Repository {
    dir: PathBuf,
    file: PathBuf,
}

impl Repository {
    pub fn for_core(core: &Core) -> Self {
        let workspace =
            std::fs::canonicalize(&core.cwd).unwrap_or_else(|_| PathBuf::from(&core.cwd));
        let dir = core.settings_manager.agent_dir().join("work-skills");
        let name = digest(&json!(workspace.to_string_lossy()));
        Self {
            file: dir.join(format!("{name}.json")),
            dir,
        }
    }
    pub fn exists(&self) -> bool {
        self.file.symlink_metadata().is_ok()
    }
    fn check(&self) -> Result<(), String> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&self.dir).map_err(|_| INVALID)?;
        check_private(&self.dir, true)
    }
    pub fn read(&self) -> Result<Board, String> {
        if !self.exists() {
            return Ok(Board::default());
        }
        check_private(&self.dir, true)?;
        check_private(&self.file, false)?;
        let bytes = fs::read(&self.file).map_err(|_| INVALID)?;
        let board: Board = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if board.versions.len() > crate::work_pm_v2::skill_card::MAX_REPO_SKILL_CARDS
            || board.observations.len() > 200
        {
            return Err(INVALID.into());
        }
        Ok(board)
    }

    pub fn update<T>(
        &self,
        change: impl FnOnce(&mut Board) -> Result<T, String>,
    ) -> Result<T, String> {
        self.check()?;
        let _guard = FileLock::acquire_with_timeout(
            self.file.with_extension("lock"),
            Duration::from_secs(3),
        )
        .map_err(|_| "技能记录正由另一个客户端更新。")?;
        let mut board = self.read()?;
        let result = change(&mut board)?;
        let encoded =
            kiana_json::stringify_native(&serde_json::to_value(&board).map_err(|_| INVALID)?);
        if encoded.len() as u64 > CAP {
            return Err("技能记录超过容量，未保存修改。".into());
        }
        write_atomic(&self.file, encoded.as_bytes(), AtomicWriteMode::Private)
            .map_err(|_| INVALID)?;
        Ok(result)
    }
}

fn check_private(path: &Path, dir: bool) -> Result<(), String> {
    let meta = path.symlink_metadata().map_err(|_| INVALID)?;
    if (dir && !meta.is_dir()) || (!dir && (!meta.is_file() || meta.len() > CAP)) {
        return Err(INVALID.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no arguments or caller preconditions.
        if meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o077 != 0
            || (!dir && meta.nlink() != 1)
        {
            return Err(INVALID.into());
        }
    }
    Ok(())
}
