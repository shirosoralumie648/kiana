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
    pub(super) fn identity(&self) -> PathBuf {
        self.file.clone()
    }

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
        let mut board: Board = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if !matches!(board.schema, None | Some(1))
            || (board.schema.is_none()
                && board.versions.iter().any(|v| {
                    v.trial_started || v.retention.is_some() || !v.retention_runs.is_empty()
                }))
            || board.versions.len() > crate::work_pm_v2::skill_card::MAX_REPO_SKILL_CARDS
            || board.observations.len() > 200
        {
            return Err(INVALID.into());
        }
        for version in &mut board.versions {
            if version.retention.is_some()
                && version.status == Status::Approved
                && !super::attestation::verified(self, version)
            {
                version.status = Status::Review;
                version.review = Some("保留项证据不足：本进程无法核验原批次，请重建评测。".into());
            }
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
        // Migrate the legacy board when an evaluation starts or a retention batch is introduced.
        // Older binaries reject the new format instead of ignoring its gate.
        if board
            .versions
            .iter()
            .any(|v| v.trial_started || v.retention.is_some() || !v.retention_runs.is_empty())
        {
            board.schema = Some(1);
        }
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

/// Audit events live outside the bounded and mutable approval board. Each
/// attempt owns a fresh directory. Published records are never replaced.
pub(super) struct Journal {
    pub id: String,
    dir: PathBuf,
}
impl Repository {
    #[cfg(test)]
    pub(super) fn fixture(root: &Path) -> Self {
        let dir = root.join("work-skills");
        Self {
            file: dir.join("fixture.json"),
            dir,
        }
    }

    pub(super) fn begin_journal(&self) -> Result<Journal, String> {
        self.check()?;
        let parent = self.file.with_extension("trials");
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let mut builder = builder;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        if let Err(e) = builder.create(&parent)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(INVALID.into());
        }
        check_private(&parent, true)?;
        let id = uuid::Uuid::new_v4().to_string();
        let dir = parent.join(&id);
        builder.create(&dir).map_err(|_| INVALID)?;
        Ok(Journal { id, dir })
    }

    pub(super) fn journals(&self) -> Result<Vec<Journal>, String> {
        let parent = self.file.with_extension("trials");
        match parent.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            _ => {
                check_private(&self.dir, true)?;
                check_private(&parent, true)?;
            }
        }
        let mut journals = Vec::new();
        for item in fs::read_dir(&parent).map_err(|_| INVALID)? {
            let item = item.map_err(|_| INVALID)?;
            let id = item.file_name().into_string().map_err(|_| INVALID)?;
            if uuid::Uuid::parse_str(&id).is_err() {
                return Err(INVALID.into());
            }
            let dir = item.path();
            check_private(&dir, true)?;
            journals.push(Journal { id, dir });
        }
        Ok(journals)
    }
}

impl Journal {
    pub fn append(&self, sequence: usize, value: &serde_json::Value) -> Result<(), String> {
        check_private(&self.dir, true)?;
        let path = self.dir.join(format!("{sequence:04}.json"));
        let bytes = kiana_json::stringify_native(value);
        if bytes.len() as u64 > CAP || sequence >= 64 {
            return Err("技能复测记录无法追加。".into());
        }
        // Publish in one operation without replacing an existing sequence,
        // even if two writers reach the same slot between checks.
        let publish = || -> std::io::Result<()> {
            use std::io::Write;
            let mut staged = tempfile::NamedTempFile::new_in(&self.dir)?;
            staged.write_all(bytes.as_bytes())?;
            staged.as_file().sync_all()?;
            staged
                .persist_noclobber(&path)
                .map_err(|error| error.error)?;
            #[cfg(unix)]
            fs::File::open(&self.dir)?.sync_all()?;
            Ok(())
        };
        publish().map_err(|_| "技能复测记录无法保存。".into())
    }

    pub fn records(&self) -> Result<Vec<serde_json::Value>, String> {
        let mut paths = Vec::new();
        for item in fs::read_dir(&self.dir).map_err(|_| INVALID)? {
            let path = item.map_err(|_| INVALID)?.path();
            if path.extension().is_some_and(|s| s == "json") {
                paths.push(path);
            }
        }
        paths.sort();
        paths
            .into_iter()
            .enumerate()
            .map(|(i, path)| {
                if path != self.dir.join(format!("{i:04}.json")) || i >= 64 {
                    return Err("技能复测记录序号断开。".into());
                }
                check_private(&path, false)?;
                serde_json::from_slice(&fs::read(path).map_err(|_| INVALID)?)
                    .map_err(|_| INVALID.into())
            })
            .collect()
    }
}
