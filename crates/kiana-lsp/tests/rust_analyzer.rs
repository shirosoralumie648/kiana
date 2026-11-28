use std::time::Duration;

use kiana_lsp::{
    LspConfig, LspError, LspOperation, LspResponse, LspServerConfig, LspServerManager,
};
use serde_json::json;
use tokio::task::LocalSet;
use tokio_util::sync::CancellationToken;
use url::Url;

#[tokio::test]
#[ignore = "requires rust-analyzer and KIANA_LSP_E2E=1"]
async fn rust_analyzer_go_to_definition() {
    if std::env::var("KIANA_LSP_E2E").as_deref() != Ok("1") {
        return;
    }
    LocalSet::new()
        .run_until(async {
            let workspace = tempfile::tempdir().unwrap();
            let root = workspace.path();
            std::fs::write(
                root.join("Cargo.toml"),
                "[package]\nname = \"kiana-lsp-e2e\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            )
            .unwrap();
            std::fs::create_dir(root.join("src")).unwrap();
            let source = root.join("src/main.rs");
            std::fs::write(
                &source,
                "fn destination() {}\nfn main() {\n    destination();\n}\n",
            )
            .unwrap();

            let mut config = LspServerConfig::new("rust-analyzer");
            config.file_extensions.push("rs".to_owned());
            config.env.insert(
                "CARGO_TARGET_DIR".to_owned(),
                root.join("target").to_string_lossy().into_owned(),
            );
            let manager = LspServerManager::new(
                LspConfig {
                    servers: [("rust-analyzer".to_owned(), config)].into_iter().collect(),
                },
                root,
            );
            let cancellation = CancellationToken::new();
            let client = manager
                .client_for_file(&source, &cancellation)
                .await
                .unwrap();
            let uri = client.document_uri(&source).unwrap();
            let params = json!({
                "textDocument": { "uri": uri.as_str() },
                "position": { "line": 2, "character": 7 },
            });

            // rust-analyzer loads the Cargo workspace asynchronously after initialization.
            let location = tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    match manager
                        .request_operation(
                            &source,
                            LspOperation::GoToDefinition,
                            params.clone(),
                            &cancellation,
                        )
                        .await
                    {
                        Ok(LspResponse::Locations(locations)) => {
                            if let Some(location) = locations.into_iter().next() {
                                return Ok(location);
                            }
                        }
                        Err(LspError::Rpc {
                            code: -32801 | -32802,
                            ..
                        }) => {}
                        result => return Err(result),
                    }
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            })
            .await;
            let shutdown = manager.shutdown_all().await;
            let status = client.try_wait().unwrap().expect("child was not reaped");
            let location = location
                .expect("definition timed out")
                .expect("definition failed");
            let path = Url::parse(&location.uri).unwrap().to_file_path().unwrap();
            assert!(path.ends_with("src/main.rs"), "{path:?}");
            assert_eq!(location.range.start.line, 0);
            assert_eq!(location.range.start.character, 3);

            // Some rust-analyzer versions wait for stdin EOF during exit.
            // The manager's timeout path still reaps the process.
            match shutdown {
                Ok(()) => assert!(status.success(), "{status}"),
                Err(LspError::Timeout { method, .. }) if method == "shutdown" => {}
                Err(error) => panic!("could not shut down rust-analyzer: {error}"),
            }
        })
        .await;
}
