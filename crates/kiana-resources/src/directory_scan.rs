use std::collections::HashSet;
use std::fs::{self, FileType};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::diagnostics::{DiagnosticKind, ResourceDiagnostic};

pub(crate) const MAX_SCAN_DEPTH: usize = 32;

#[derive(Default)]
pub(crate) struct DirectoryScan<'a> {
    visited_dirs: HashSet<PathBuf>,
    boundary: Option<&'a Path>,
    pub(crate) diagnostics: Vec<ResourceDiagnostic>,
}

impl<'a> DirectoryScan<'a> {
    pub(crate) fn new(boundary: Option<&'a Path>) -> Self {
        Self {
            boundary,
            ..Self::default()
        }
    }

    pub(crate) fn enter(&mut self, dir: &Path, depth: usize) -> bool {
        if !self.within_depth(dir, depth) {
            return false;
        }
        let Some(real_dir) = self.canonical_path(dir) else {
            return false;
        };
        if !self.visited_dirs.insert(real_dir) {
            self.warn(
                dir,
                "Directory cycle or repeated symbolic link target".into(),
            );
            return false;
        }
        true
    }

    pub(crate) fn within_depth(&mut self, path: &Path, depth: usize) -> bool {
        if depth > MAX_SCAN_DEPTH {
            self.warn(
                path,
                format!("Maximum scan depth ({MAX_SCAN_DEPTH}) exceeded"),
            );
            return false;
        }
        true
    }

    pub(crate) fn canonical_path(&mut self, path: &Path) -> Option<PathBuf> {
        let real_path = match fs::canonicalize(path) {
            Ok(real_path) => real_path,
            Err(error) => {
                if !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) {
                    self.warn(
                        path,
                        format!(
                            "Unable to resolve scan path (possible symbolic link cycle): {error}"
                        ),
                    );
                }
                return None;
            }
        };
        let boundary = self.boundary;
        match boundary {
            Some(root) if !self.check_boundary(&real_path, path, root) => None,
            _ => Some(real_path),
        }
    }

    pub(crate) fn check_boundary(&mut self, real_path: &Path, path: &Path, root: &Path) -> bool {
        if !real_path.starts_with(root) {
            self.warn(path, "Resource path is outside the package root".into());
            return false;
        }
        true
    }

    pub(crate) fn entry_kind(&mut self, path: &Path, file_type: FileType) -> Option<FileType> {
        if file_type.is_symlink() {
            let real_path = self.canonical_path(path)?;
            Some(fs::metadata(real_path).ok()?.file_type())
        } else {
            Some(file_type)
        }
    }

    pub(crate) fn report_package_diagnostics(self) {
        for diag in self.diagnostics {
            tracing::warn!(path = diag.path.as_deref(), kind = ?diag.kind, "{}", diag.message);
        }
    }

    fn warn(&mut self, path: &Path, message: String) {
        self.diagnostics.push(ResourceDiagnostic {
            kind: DiagnosticKind::Warning,
            message,
            path: Some(path.to_string_lossy().into_owned()),
            collision: None,
        });
    }
}
