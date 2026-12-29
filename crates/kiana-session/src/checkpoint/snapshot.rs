//! Initialization and durable publication of the private Git repository.

use super::*;

impl ProjectPaths {
    #[expect(clippy::disallowed_methods, reason = "初始化私有 checkpoint 仓库")]
    pub(super) fn initialize_repository(&self) -> Result<(), CheckpointError> {
        fs::create_dir_all(self.git_dir.join("refs").join("kiana").join("checkpoints"))?;
        fs::create_dir_all(self.git_dir.join("objects"))?;
        if !self.git_dir.join("HEAD").exists() {
            let mut command = Command::new("git");
            command
                .arg("init")
                .arg("--bare")
                .arg("--quiet")
                .arg(&self.git_dir)
                .env("GIT_CONFIG_GLOBAL", null_config())
                .env("GIT_CONFIG_SYSTEM", null_config())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_TERMINAL_PROMPT", "0")
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .env_remove("GIT_OBJECT_DIRECTORY")
                .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
                .env_remove("GIT_COMMON_DIR")
                .env_remove("GIT_NAMESPACE")
                .env_remove("GIT_CEILING_DIRECTORIES")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let output = command.output()?;
            if !output.status.success() {
                return Err(CheckpointError::Git {
                    args: "init --bare".to_string(),
                    status: output.status.code(),
                    stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                });
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
impl ProjectPaths {
    pub(super) fn sync_snapshot_storage(&self, state_dir: &Path) -> std::io::Result<()> {
        for name in ["HEAD", "config"] {
            fs::File::open(self.git_dir.join(name))?.sync_all()?;
        }
        let objects = self.git_dir.join("objects");
        // Older Git versions fsync loose object contents but not the directory entries.
        for entry in fs::read_dir(&objects)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                fs::File::open(entry.path())?.sync_all()?;
            }
        }
        fs::File::open(objects)?.sync_all()?;

        let reference = self.git_dir.join(&self.ref_name);
        fs::File::open(&reference)?.sync_all()?;
        for directory in reference.ancestors().skip(1) {
            fs::File::open(directory)?.sync_all()?;
            if Some(directory) == state_dir.parent() {
                break;
            }
        }
        Ok(())
    }
}
