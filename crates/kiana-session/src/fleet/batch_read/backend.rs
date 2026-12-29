//! Authorized local reads with a source-byte observation for batch provenance.

use std::path::Path;
use std::sync::Arc;

use kiana_tools::read::{ReadOperations, ToolOperationError};

use super::evidence::ReadEvidence;

pub(crate) struct BatchReadOperations {
    pub evidence: Arc<ReadEvidence>,
}

impl BatchReadOperations {
    fn check(&self, path: &Path) -> Result<(), ToolOperationError> {
        if self.evidence.allows(path) {
            Ok(())
        } else {
            Err(ToolOperationError::with_code(
                "EACCES",
                "batch read is limited to its source",
            ))
        }
    }
}

#[async_trait::async_trait]
impl ReadOperations for BatchReadOperations {
    fn allow_directory_listing(&self) -> bool {
        false
    }

    fn allow_direct_pdf_read(&self) -> bool {
        false
    }

    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, ToolOperationError> {
        self.check(path)?;
        let bytes = super::safe_open::read(path, 50 * 1024 * 1024, false).await?;
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        {
            self.evidence.mark_unverified();
        }
        self.evidence.current_source_bytes(path, &bytes);
        Ok(bytes)
    }

    async fn read_text_file(
        &self,
        path: &Path,
        max_bytes: u64,
    ) -> Result<Vec<u8>, ToolOperationError> {
        self.check(path)?;
        let bytes = super::safe_open::read(path, max_bytes, false).await?;
        self.evidence.current_source_bytes(path, &bytes);
        Ok(bytes)
    }

    async fn access(&self, path: &Path) -> Result<(), ToolOperationError> {
        self.check(path)?;
        super::safe_open::read(path, 0, true)
            .await
            .map(|_| ())
            .or_else(|error| {
                if error.code.as_deref() == Some("file_too_large") {
                    Ok(())
                } else {
                    Err(error)
                }
            })
    }

    async fn detect_image_mime_type(
        &self,
        path: &Path,
    ) -> Result<Option<String>, ToolOperationError> {
        self.check(path)?;
        let prefix = super::safe_open::read(path, 4100, true).await?;
        Ok(kiana_core::mime::detect_supported_image_mime_type(&prefix))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn denies_other_paths_and_directory_listing() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("a.txt");
        let other = dir.path().join("other.txt");
        std::fs::write(&source, "A").unwrap();
        std::fs::write(&other, "private").unwrap();
        let backend = BatchReadOperations {
            evidence: Arc::new(ReadEvidence::new(source.clone())),
        };
        assert!(!backend.allow_directory_listing());
        assert!(!backend.allow_direct_pdf_read());
        assert!(backend.access(&source).await.is_ok());
        assert!(backend.read_file(&other).await.is_err());
        assert!(backend.access(&other).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn denies_replaced_file_and_parent_symlinks() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("source_dir");
        let outside = dir.path().join("outside");
        std::fs::create_dir(&parent).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("source.txt"), "private").unwrap();
        let source = parent.join("source.txt");
        symlink(outside.join("source.txt"), &source).unwrap();
        let backend = BatchReadOperations {
            evidence: Arc::new(ReadEvidence::new(source.clone())),
        };
        assert!(backend.read_file(&source).await.is_err());
        std::fs::remove_file(&source).unwrap();
        std::fs::remove_dir(&parent).unwrap();
        symlink(&outside, &parent).unwrap();
        assert!(backend.read_file(&source).await.is_err());
    }
}
