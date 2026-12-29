use std::fs::DirBuilder;

/// Create a directory builder with Unix permissions, where supported.
pub(super) fn with_mode(mode: u32) -> DirBuilder {
    let builder = DirBuilder::new();
    #[cfg(unix)]
    let mut builder = builder;
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    builder
}
