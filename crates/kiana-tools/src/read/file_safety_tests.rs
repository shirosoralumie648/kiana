use super::*;

#[tokio::test]
async fn oversized_image_is_rejected_before_loading() {
    let file = tempfile::NamedTempFile::new().unwrap();
    file.as_file().set_len(MAX_IMAGE_BYTES + 1).unwrap();
    assert!(
        LocalReadOperations
            .read_file(file.path())
            .await
            .unwrap_err()
            .message
            .contains("exceeds maximum")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn final_symlink_is_never_truncated() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original");
    let alias = dir.path().join("alias");
    std::fs::write(&original, "old").unwrap();
    std::os::unix::fs::symlink(&original, &alias).unwrap();
    assert!(write_file_bytes(&alias, b"new").await.is_err());
    assert_eq!(std::fs::read(original).unwrap(), b"old");
}
