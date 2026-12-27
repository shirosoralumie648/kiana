//! Stages multi-file replacements and rolls back committed edits if a later edit fails.

#[cfg(unix)]
use std::fs::File;
use std::fs::{self, OpenOptions, Permissions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use hyper::StatusCode;

use super::super::files::{DiskFile, conflict, etag, open_regular};
use super::super::paths::{Directory, resolve};
use super::IdeError;

pub(super) struct Edit {
    pub(super) relative: PathBuf,
    pub(super) target: PathBuf,
    pub(super) before: String,
    pub(super) after: String,
}

struct StagedEdit<'a> {
    original: Temp,
    replacement: Temp,
    edit: &'a Edit,
    anchored: PathBuf,
    #[cfg(unix)]
    parent: File,
    _directory: Directory,
}

struct Temp(PathBuf);

pub(super) fn apply(root: &Path, edits: &[Edit]) -> Result<(), IdeError> {
    let staged = edits
        .iter()
        .map(|edit| StagedEdit::new(root, edit))
        .collect::<Result<Vec<_>, _>>()?;
    for edit in &staged {
        edit.check(root, &edit.edit.before)?;
    }
    for (index, edit) in staged.iter().enumerate() {
        if let Err(error) = edit.apply(root) {
            rollback(root, &staged[..index])?;
            return Err(error);
        }
    }
    for edit in &staged {
        if let Err(error) = edit.sync() {
            rollback(root, &staged)?;
            return Err(error);
        }
    }
    Ok(())
}

fn rollback(root: &Path, staged: &[StagedEdit<'_>]) -> Result<(), IdeError> {
    let mut failed = false;
    for edit in staged.iter().rev() {
        failed |= edit.restore(root).is_err();
    }
    if failed {
        return Err(IdeError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "E_REPLACE_ROLLBACK_FAILED",
            "The workspace changed during replace and rollback could not restore every file",
        ));
    }
    Ok(())
}

impl<'a> StagedEdit<'a> {
    fn new(root: &Path, edit: &'a Edit) -> Result<Self, IdeError> {
        let target = resolve(root, &edit.relative, false)?;
        if target != edit.target {
            return Err(IdeError::outside());
        }
        let (directory, anchored) = Directory::entry(&target)?;
        let permissions = open_regular(&anchored)?.metadata()?.permissions();
        let original = Temp::new(directory.path(), &edit.before, permissions.clone())?;
        let replacement = Temp::new(directory.path(), &edit.after, permissions)?;
        Ok(Self {
            original,
            replacement,
            edit,
            anchored,
            #[cfg(unix)]
            parent: File::open(directory.path())?,
            _directory: directory,
        })
    }

    fn check(&self, root: &Path, expected: &str) -> Result<(), IdeError> {
        if resolve(root, &self.edit.relative, false)? != self.edit.target {
            return Err(IdeError::outside());
        }
        let disk = DiskFile::read(&self.anchored)?;
        if disk.etag != etag(expected.as_bytes()) {
            return Err(conflict(&disk));
        }
        Ok(())
    }

    fn apply(&self, root: &Path) -> Result<(), IdeError> {
        self.check(root, &self.edit.before)?;
        fs::rename(&self.replacement.0, &self.anchored)?;
        Ok(())
    }

    fn restore(&self, root: &Path) -> Result<(), IdeError> {
        self.check(root, &self.edit.after)?;
        fs::rename(&self.original.0, &self.anchored)?;
        self.sync()
    }

    fn sync(&self) -> Result<(), IdeError> {
        #[cfg(unix)]
        self.parent.sync_all()?;
        Ok(())
    }
}

impl Temp {
    fn new(parent: &Path, content: &str, permissions: Permissions) -> Result<Self, IdeError> {
        let path = parent.join(format!(".kiana-replace-{}", uuid::Uuid::new_v4()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        let temp = Self(path);
        let prepared = file
            .write_all(content.as_bytes())
            .and_then(|()| file.set_permissions(permissions))
            .and_then(|()| file.sync_all());
        drop(file);
        prepared?;
        Ok(temp)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::TempDir;
    use super::*;

    #[test]
    fn rollback_restores_an_applied_file_after_a_later_revision_conflict() {
        let temp = TempDir::new();
        let root = temp.scratch_dir();
        let edits = ["first", "second"].map(|name| {
            let target = root.join(name);
            fs::write(&target, "before").unwrap();
            Edit {
                target,
                relative: PathBuf::from(name),
                before: "before".into(),
                after: "after".into(),
            }
        });
        let staged = edits
            .iter()
            .map(|edit| StagedEdit::new(root, edit).unwrap())
            .collect::<Vec<_>>();
        staged[0].apply(root).unwrap();
        fs::write(&edits[1].target, "external").unwrap();
        assert_eq!(
            staged[1].apply(root).unwrap_err().status,
            StatusCode::CONFLICT
        );
        rollback(root, &staged[..1]).unwrap();
        drop(staged);
        assert_eq!(fs::read_to_string(&edits[0].target).unwrap(), "before");
        assert_eq!(fs::read_to_string(&edits[1].target).unwrap(), "external");
        assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    }
}
