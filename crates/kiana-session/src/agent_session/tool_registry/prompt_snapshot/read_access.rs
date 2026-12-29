//! Re-check trust and read policy before revisiting instruction files.
use super::*;
use kiana_resources::loader::instructions::InstructionOrigin;
use std::io::Read;
use std::path::PathBuf;

use crate::confined_fs::{PeekError, WorkspaceRoot};

pub(super) enum InstructionRead {
    Allowed(String),
    AllowedMissing,
    Unavailable,
}

impl Core {
    pub(super) fn prompt_note_paths_current(&self, candidate: &PendingPromptNote) -> bool {
        let files = self
            .resource_loader_id
            .and_then(lookup_loader)
            .map(|_| self.instruction_snapshot().files)
            .unwrap_or_default();
        candidate.paths.iter().all(|path| {
            let origin = files
                .iter()
                .find(|file| file.path == *path)
                .map(|file| file.origin);
            let expected = candidate
                .snapshot
                .pending_instructions
                .iter()
                .find(|item| item.path == *path)
                .map(|item| item.target.as_deref())
                .unwrap_or_else(|| {
                    candidate
                        .snapshot
                        .instructions
                        .iter()
                        .find(|item| item.path == *path)
                        .map(|item| item.content.as_str())
                });
            match self.read_instruction(path, origin) {
                InstructionRead::Allowed(content) => expected == Some(content.as_str()),
                InstructionRead::AllowedMissing => expected.is_none(),
                InstructionRead::Unavailable => false,
            }
        })
    }

    pub(super) fn read_instruction(
        &self,
        path: &str,
        origin: Option<InstructionOrigin>,
    ) -> InstructionRead {
        if !self.settings_manager.is_project_trusted()
            && !matches!(
                origin,
                Some(
                    InstructionOrigin::Managed
                        | InstructionOrigin::User
                        | InstructionOrigin::UserRule
                )
            )
        {
            return InstructionRead::Unavailable;
        }
        let input = Path::new(path);
        let resolved = if input.is_absolute() {
            input.to_path_buf()
        } else {
            Path::new(&self.cwd).join(input)
        };
        let Some(parent) = resolved
            .parent()
            .and_then(|parent| parent.canonicalize().ok())
        else {
            return InstructionRead::Unavailable;
        };
        let Some(name) = resolved.file_name() else {
            return InstructionRead::Unavailable;
        };
        let lexical_target = parent.join(name);
        let target = match resolved.canonicalize() {
            Ok(target) => target,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => lexical_target.clone(),
            Err(_) => return InstructionRead::Unavailable,
        };
        let cwd = Path::new(&self.cwd);
        if origin.is_none() || resolved.starts_with(cwd) {
            let Ok(canonical_cwd) = cwd.canonicalize() else {
                return InstructionRead::Unavailable;
            };
            if !target.starts_with(canonical_cwd) {
                return InstructionRead::Unavailable;
            }
        }
        let allowed = self.instruction_path_filter(origin.is_none());
        if !allowed(&resolved)
            || !allowed(&target)
            || (target != lexical_target && !(self.instruction_path_filter(true))(&target))
        {
            return InstructionRead::Unavailable;
        }
        read_authorized_path(&target)
    }
}

/// Walk from a filesystem root with no-follow handles; the last lookup and
/// the read share the same handle. A missing parent is not a deleted file.
fn read_authorized_path(target: &Path) -> InstructionRead {
    let Some(parent) = target.parent() else {
        return InstructionRead::Unavailable;
    };
    let Some(name) = target.file_name() else {
        return InstructionRead::Unavailable;
    };
    let Some(root_path) = parent.ancestors().last() else {
        return InstructionRead::Unavailable;
    };
    let Ok(root) = WorkspaceRoot::open(root_path) else {
        return InstructionRead::Unavailable;
    };
    let Ok(relative_parent) = parent.strip_prefix(root_path) else {
        return InstructionRead::Unavailable;
    };
    let directory = if relative_parent.as_os_str().is_empty() {
        root
    } else {
        match root.open_directory(relative_parent) {
            Ok(directory) => directory,
            Err(_) => return InstructionRead::Unavailable,
        }
    };
    let mut file = match directory.open_file(&PathBuf::from(name)) {
        Ok((_, file)) => file,
        Err(PeekError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return InstructionRead::AllowedMissing;
        }
        Err(_) => return InstructionRead::Unavailable,
    };
    let mut content = String::new();
    match file.read_to_string(&mut content) {
        Ok(_) => InstructionRead::Allowed(content),
        Err(_) => InstructionRead::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reads_content_and_distinguishes_missing_parent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("AGENTS.md");
        fs::write(&path, "current").expect("write");
        assert!(
            matches!(read_authorized_path(&path), InstructionRead::Allowed(content) if content == "current")
        );
        fs::remove_file(&path).expect("remove");
        assert!(matches!(
            read_authorized_path(&path),
            InstructionRead::AllowedMissing
        ));
        assert!(matches!(
            read_authorized_path(&dir.path().join("missing/AGENTS.md")),
            InstructionRead::Unavailable
        ));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_replaced_parent_and_final_symlinks() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("outside");
        fs::write(outside.path().join("AGENTS.md"), "secret").expect("write");
        symlink(outside.path(), dir.path().join("parent")).expect("parent link");
        assert!(matches!(
            read_authorized_path(&dir.path().join("parent/AGENTS.md")),
            InstructionRead::Unavailable
        ));
        symlink(
            outside.path().join("AGENTS.md"),
            dir.path().join("AGENTS.md"),
        )
        .expect("file link");
        assert!(matches!(
            read_authorized_path(&dir.path().join("AGENTS.md")),
            InstructionRead::Unavailable
        ));
    }
}
