use std::time::Duration;

use kiana_lsp::{LspClient, LspOperation, LspResponse, LspServerConfig};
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
            let client = LspClient::start(config, root).await.unwrap();
            let cancellation = CancellationToken::new();
            let uri = client.document_uri(&source).unwrap();
            let params = json!({
                "textDocument": { "uri": uri.as_str() },
                "position": { "line": 2, "character": 7 },
            });

            // rust-analyzer loads the Cargo workspace asynchronously after initialization.
            let location = tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    match client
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
                        Err(kiana_lsp::LspError::Rpc {
                            code: -32801 | -32802,
                            ..
                        }) => {}
                        result => return Err(result),
                    }
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            })
            .await;
            client.shutdown().await.unwrap();
            assert!(
                client
                    .try_wait()
                    .unwrap()
                    .expect("child was not reaped")
                    .success()
            );
            let location = location.unwrap().unwrap();
            let path = Url::parse(&location.uri).unwrap().to_file_path().unwrap();
            assert!(path.ends_with("src/main.rs"), "{path:?}");
            assert_eq!(location.range.start.line, 0);
            assert_eq!(location.range.start.character, 3);
        })
        .await;
}
