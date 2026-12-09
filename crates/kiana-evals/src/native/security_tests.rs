use super::*;

struct NoCommands;

#[async_trait]
impl CommandRunner for NoCommands {
    async fn run(
        &self,
        _command: &[String],
        _cwd: &Path,
        _timeout: Duration,
    ) -> Result<CommandOutput, NativeError> {
        panic!("the tools in this test do not run commands");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn file_tools_reject_leaf_and_ancestor_symlinks_and_hardlinks() {
    use std::os::unix::fs::symlink;

    let host = tempfile::tempdir().unwrap();
    let candidate = tempfile::tempdir().unwrap();
    let host_file = host.path().join("sentinel.txt");
    std::fs::write(&host_file, "host unchanged").unwrap();
    symlink(&host_file, candidate.path().join("link.txt")).unwrap();
    symlink(host.path(), candidate.path().join("linked-dir")).unwrap();
    std::fs::hard_link(&host_file, candidate.path().join("hardlink.txt")).unwrap();

    let workspace = Arc::new(WorkspaceFiles::open(candidate.path()).unwrap());
    let tools = native_tools(
        workspace,
        vec![host.path().to_path_buf()],
        Arc::new(NoCommands),
        Duration::from_secs(1),
        &NativeRunOptions::default().tools,
    );
    for path in [
        "link.txt",
        "linked-dir/sentinel.txt",
        "hardlink.txt",
        "../sentinel.txt",
        "C:sentinel.txt",
        ".",
    ] {
        for name in ["read_file", "write_file"] {
            let tool = tools.iter().find(|tool| tool.name == name).unwrap();
            let result = tool
                .execute
                .execute(
                    "fixture",
                    serde_json::json!({
                        "path": path, "content": "updated"
                    }),
                    None,
                    None,
                )
                .await
                .unwrap();
            assert_eq!(result.is_error, Some(true), "{name} {path}");
        }
    }
    let write = tools.iter().find(|tool| tool.name == "write_file").unwrap();
    let result = write
        .execute
        .execute(
            "fixture",
            serde_json::json!({
                "path": "nested/local.txt", "content": "local"
            }),
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(result.is_error, None);
    assert_eq!(
        std::fs::read_to_string(candidate.path().join("nested/local.txt")).unwrap(),
        "local"
    );
    assert_eq!(
        std::fs::read_to_string(host_file).unwrap(),
        "host unchanged"
    );
}

#[tokio::test]
async fn live_backend_resolves_builtin_model_without_fetching_catalog() {
    use kiana_ai::types::ModelThinkingLevel;

    let backend = ModelBackend::Live {
        provider: "openai".to_string(),
        model: "gpt-5-mini".to_string(),
        api_key_env: None,
        thinking: ModelThinkingLevel::Medium,
    };
    let model = model::live_model(&backend).await.unwrap().unwrap();
    assert_eq!(model.config.id, "gpt-5-mini");
    assert_eq!(model.config.provider, "openai");
    assert_eq!(model.thinking, Some(kiana_ai::types::ThinkingLevel::Medium));
    assert_eq!(model.calls.load(std::sync::atomic::Ordering::Relaxed), 0);
}
