use super::*;

#[tokio::test]
async fn loads_config_and_matches_extensions_in_order() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(".lsp.json");
    tokio::fs::write(
        &path,
        br#"{
            "first": { "command": "first-server", "fileExtensions": [".RS"],
                "args": ["--stdio"], "env": {"MODE": "test"},
                "requestTimeout": 100, "extensionToLanguage": {".h": "cpp"},
                "maxRestarts": 0, "rootMarkers": ["Cargo.toml"],
                "initializationOptions": {"checkOnSave": true},
                "settings": {"foo": {"bar": 1}}, "startup_timeout": 200 },
            "second": { "command": "second-server", "fileExtensions": ["rs", "ts"] }
        }"#,
    )
    .await
    .unwrap();
    let config = LspConfig::load(&path).await.unwrap();
    let (name, first) = config.server_for_file(Path::new("src/main.Rs")).unwrap();
    assert_eq!(name, "first");
    assert_eq!(first.command, "first-server");
    assert!(!first.disabled);
    assert_eq!(first.args, ["--stdio"]);
    assert_eq!(first.env["MODE"], "test");
    assert_eq!(first.request_timeout, Duration::from_millis(100));
    assert_eq!(first.startup_timeout, Duration::from_millis(200));
    assert_eq!(first.shutdown_timeout, Duration::from_secs(5));
    assert_eq!(first.max_restarts, 0);
    assert_eq!(first.root_markers, ["Cargo.toml"]);
    assert_eq!(
        first.initialization_options.as_ref().unwrap()["checkOnSave"],
        true
    );
    assert_eq!(first.settings.as_ref().unwrap()["foo"]["bar"], 1);
    let (name, second) = config.server_for_file(Path::new("src/main.ts")).unwrap();
    assert_eq!(name, "second");
    assert_eq!(second.startup_timeout, Duration::from_secs(30));
    assert_eq!(second.request_timeout, Duration::from_secs(30));
    assert_eq!(second.max_restarts, 3);
    assert!(second.initialization_options.is_none());
    assert!(second.settings.is_none());
    assert_eq!(first.language_id(Path::new("src/main.H")), "cpp");
    assert!(config.server_for_file(Path::new("src/main.h")).is_some());
    assert!(config.server_for_file(Path::new("README")).is_none());
}

#[test]
fn disabled_entries_are_skipped_and_can_omit_the_command() {
    let config = LspConfig::from_json(
        br#"{
            "rust-analyzer": { "disabled": true },
            "disabled-custom": { "disabled": true, "fileExtensions": ["rs", "yaml"] },
            "rust-fallback": { "command": "rust-fallback", "fileExtensions": ["rs"] }
        }"#,
    )
    .unwrap();
    assert!(config.servers["rust-analyzer"].disabled);
    assert!(config.server_for_file(Path::new("project.yaml")).is_none());
    assert_eq!(
        config.server_for_file(Path::new("src/main.rs")).unwrap().0,
        "rust-fallback"
    );
    assert!(matches!(
        LspConfig::from_json(br#"{"enabled": {"fileExtensions": ["rs"]}}"#),
        Err(LspConfigError::EmptyCommand { name }) if name == "enabled"
    ));
}

#[test]
fn builtin_override_can_inherit_its_command_during_discovery() {
    let config =
        LspConfig::from_json(br#"{"rust-analyzer":{"env":{"RA_LOG":"rust_analyzer=debug"}}}"#)
            .unwrap();
    let override_config = &config.servers["rust-analyzer"];
    assert!(override_config.command.is_empty());
    assert_eq!(override_config.env["RA_LOG"], "rust_analyzer=debug");
    assert!(override_config.supports_path(Path::new("main.rs")));
    assert!(config.server_for_file(Path::new("main.rs")).is_none());
}

#[test]
fn validates_custom_file_types_and_uses_builtin_defaults() {
    assert!(matches!(
        LspConfig::from_json(br#"{"custom": {"command": "custom-server"}}"#),
        Err(LspConfigError::MissingFileExtensions { name }) if name == "custom"
    ));
    let config = LspConfig::from_json(
        br#"{
            "clangd": {"command": "/usr/bin/clangd"},
            "custom": {"command": "custom-server", "extensionToLanguage": {"h": "c"}}
        }"#,
    )
    .unwrap();
    let matches: Vec<_> = config
        .servers_for_file(Path::new("include/main.h"))
        .map(|(name, _)| name)
        .collect();
    assert_eq!(matches, ["clangd", "custom"]);
}

#[test]
fn matches_basenames_and_prefers_exact_language_overrides() {
    let mut server = LspServerConfig::new("custom-server");
    server.file_extensions = vec!["Dockerfile".to_owned(), "Cargo.toml".to_owned()];
    server.extension_to_language = IndexMap::from([
        ("txt".to_owned(), "plain-text-override".to_owned()),
        ("CMakeLists.txt".to_owned(), "cmake-override".to_owned()),
        ("Makefile".to_owned(), "makefile-override".to_owned()),
    ]);
    for (path, language) in [
        ("build/DOCKERFILE", "dockerfile"),
        ("pkg/Cargo.toml", "toml"),
        ("pkg/README.txt", "plain-text-override"),
        ("pkg/CMakeLists.txt", "cmake-override"),
        ("pkg/Makefile", "makefile-override"),
    ] {
        let path = Path::new(path);
        assert!(server.supports_path(path), "{}", path.display());
        assert_eq!(server.language_id(path), language, "{}", path.display());
    }
    for path in ["pkg/Cargo.toml.bak", "pkg/other.toml", "pkg/Dockerfile.bak"] {
        assert!(!server.supports_path(Path::new(path)), "{path}");
    }
}

#[test]
fn recognizes_common_language_ids_with_or_without_extensions() {
    let server = LspServerConfig::new("custom-server");
    for (path, language) in [
        ("Dockerfile", "dockerfile"),
        ("Makefile", "makefile"),
        ("CMakeLists.txt", "cmake"),
        ("Cargo.toml", "toml"),
        (".zshrc", "shellscript"),
        ("config.TOML", "toml"),
        ("config.yaml", "yaml"),
        ("query.sql", "sql"),
        ("build.sh", "shellscript"),
        ("build.zsh", "shellscript"),
        ("index.tsx", "typescriptreact"),
        ("index.jsx", "javascriptreact"),
        ("header.h", "cpp"),
        ("build.kts", "kotlin"),
        ("main.tfvars", "terraform"),
        ("app.exs", "elixir"),
        ("main.fsx", "fsharp"),
        ("Main.hs", "haskell"),
        ("lib.mli", "ocaml"),
        ("README", "plaintext"),
        ("file.custom", "custom"),
    ] {
        assert_eq!(server.language_id(Path::new(path)), language, "{path}");
    }
}

#[tokio::test]
async fn resolves_the_nearest_marker_within_the_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let project = workspace.join("packages/one");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(temp.path().join("outer"), "").unwrap();
    std::fs::write(workspace.join("Cargo.toml"), "").unwrap();
    std::fs::write(project.join("Cargo.toml"), "").unwrap();

    let mut config = LspServerConfig::new("test-server");
    config.root_markers = vec!["Cargo.toml".to_owned()];
    let path = Path::new("packages/one/src/main.rs");
    assert_eq!(config.resolve_project_root(path, &workspace).await, project);

    config.root_markers = vec!["outer".to_owned(), "../../../outer".to_owned()];
    assert_eq!(
        config.resolve_project_root(path, &workspace).await,
        workspace
    );
}
