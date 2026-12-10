use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

use super::*;

async fn discover_for_file_on_path(
    path: &Path,
    workspace: &Path,
    search: &OsStr,
    policy: DiscoveryPolicy,
    excluded: impl Fn(&str) -> bool + Send,
) -> Vec<(&'static str, LspServerConfig)> {
    for_file::discover_for_file_on_path(
        path,
        workspace,
        search,
        policy,
        &LspConfig::default(),
        excluded,
    )
    .await
}

fn executable(path: &Path) {
    fs::write(path, "").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn finds_the_installed_python_fallback_and_ignores_workspace_paths() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let workspace_bin = workspace.join("bin");
    let system_bin = temp.path().join("bin");
    let bin_alias = temp.path().join("workspace-bin-link");
    let workspace_alias = temp.path().join("workspace-link");
    let forwarded_bin = temp.path().join("forwarded-bin");
    fs::create_dir_all(&workspace_bin).unwrap();
    fs::create_dir(&system_bin).unwrap();
    fs::create_dir(&forwarded_bin).unwrap();
    symlink(&workspace_bin, &bin_alias).unwrap();
    symlink(&workspace, &workspace_alias).unwrap();
    symlink(&forwarded_bin, workspace.join("forwarded-bin")).unwrap();
    executable(&workspace_bin.join("pyright-langserver"));
    executable(&forwarded_bin.join("pyright-langserver"));
    symlink(
        workspace_bin.join("pyright-langserver"),
        system_bin.join("pyright-langserver"),
    )
    .unwrap();
    let fallback = system_bin.join("basedpyright-langserver");
    executable(&fallback);
    let search = env::join_paths([
        Path::new("bin"),
        &workspace_bin,
        &bin_alias,
        &workspace_alias.join("forwarded-bin"),
        &system_bin,
    ])
    .unwrap();

    let source = Path::new("main.PYI");
    let options = DiscoveryPolicy::TrustedWorkspace;
    let (name, config) = discover_for_file_on_path(source, &workspace, &search, options, |_| false)
        .await
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(name, "basedpyright-langserver");
    assert_eq!(
        Path::new(&config.command).canonicalize().unwrap(),
        fallback.canonicalize().unwrap()
    );
    assert_eq!(config.args, ["--stdio"]);
    assert!(
        config
            .root_markers
            .iter()
            .any(|marker| marker == "pyproject.toml")
    );

    let primary = system_bin.join("pyright-langserver");
    fs::remove_file(&primary).unwrap();
    executable(&primary);
    assert_eq!(
        discover_for_file_on_path(source, &workspace, &search, options, |_| false).await[0].0,
        "pyright-langserver"
    );
    assert_eq!(
        discover_for_file_on_path(source, &workspace, &search, options, |name| name
            == "pyright-langserver")
        .await[0]
            .0,
        "basedpyright-langserver"
    );
    fs::set_permissions(primary, fs::Permissions::from_mode(0o644)).unwrap();
    fs::remove_file(fallback).unwrap();
    assert!(
        discover_for_file_on_path(source, &workspace, &search, options, |_| false)
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn finds_local_venvs_and_in_tree_npm_links_without_path() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().canonicalize().unwrap();
    let nested = workspace.join("packages/python");
    let npm = workspace.join("node_modules");
    fs::create_dir_all(nested.join(".venv/bin")).unwrap();
    fs::create_dir_all(workspace.join("venv/bin")).unwrap();
    fs::create_dir_all(npm.join(".bin")).unwrap();
    fs::create_dir_all(npm.join("typescript-language-server/lib")).unwrap();
    fs::write(nested.join("pyproject.toml"), "").unwrap();
    let basedpyright = nested.join(".venv/bin/basedpyright-langserver");
    let pyright = workspace.join("venv/bin/pyright-langserver");
    let cli = npm.join("typescript-language-server/lib/cli.mjs");
    executable(&basedpyright);
    executable(&pyright);
    executable(&cli);
    symlink(
        "../typescript-language-server/lib/cli.mjs",
        npm.join(".bin/typescript-language-server"),
    )
    .unwrap();

    for (source, expected) in [
        ("main.py", vec![pyright.clone()]),
        ("packages/python/main.py", vec![pyright, basedpyright]),
        ("main.ts", vec![cli]),
    ] {
        let found = discover_for_file_on_path(
            Path::new(source),
            &workspace,
            OsStr::new(""),
            DiscoveryPolicy::TrustedWorkspace,
            |_| false,
        )
        .await;
        let commands: Vec<_> = found
            .into_iter()
            .map(|(_, server)| PathBuf::from(server.command))
            .collect();
        assert_eq!(commands, expected, "{source}");
    }

    for source in ["main.py", "packages/python/main.py", "main.ts"] {
        assert!(
            discover_for_file_on_path(
                Path::new(source),
                &workspace,
                OsStr::new(""),
                DiscoveryPolicy::default(),
                |_| false,
            )
            .await
            .is_empty(),
            "{source}"
        );
    }
}

#[tokio::test]
async fn ignores_workspace_installations_with_escapes_or_world_writable_components() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let bin = workspace.join(".venv/bin");
    let candidate = bin.join("pyright-langserver");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir(&outside).unwrap();
    let other = outside.join("outside-server");
    executable(&other);
    let trusted = workspace.join("otherwise-trusted");
    executable(&trusted);

    let search = || {
        discover_for_file_on_path(
            Path::new("main.py"),
            &workspace,
            OsStr::new(""),
            DiscoveryPolicy::TrustedWorkspace,
            |_| false,
        )
    };
    symlink(&other, &candidate).unwrap();
    assert!(search().await.is_empty());
    fs::remove_file(&candidate).unwrap();

    // Even a symlink chain ending in the workspace must never traverse an outside directory.
    symlink(&trusted, outside.join("link-back")).unwrap();
    symlink("../../../outside/link-back", &candidate).unwrap();
    assert!(search().await.is_empty());
    fs::remove_file(&candidate).unwrap();

    executable(&candidate);
    for untrusted in [&candidate, &bin, &workspace] {
        fs::set_permissions(untrusted, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(search().await.is_empty(), "{}", untrusted.display());
        fs::set_permissions(untrusted, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let bad_dir = workspace.join("world-writable");
    fs::create_dir(&bad_dir).unwrap();
    fs::set_permissions(&bad_dir, fs::Permissions::from_mode(0o777)).unwrap();
    executable(&bad_dir.join("server"));
    fs::remove_file(&candidate).unwrap();
    symlink("../../world-writable/server", &candidate).unwrap();
    assert!(search().await.is_empty());

    fs::remove_dir_all(bin).unwrap();
    executable(&outside.join("pyright-langserver"));
    symlink(&outside, workspace.join(".venv/bin")).unwrap();
    assert!(search().await.is_empty());
}

#[tokio::test]
async fn finds_only_installed_language_presets_and_uses_the_right_arguments() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let binaries = temp.path().join("system-bin");
    fs::create_dir(&workspace).unwrap();
    fs::create_dir(&binaries).unwrap();
    let path = env::join_paths([&binaries]).unwrap();

    for (file, server, args) in [
        ("main.cpp", "clangd", &["--background-index"][..]),
        ("src/Main.java", "jdtls", &[]),
        ("Gemfile", "solargraph", &["stdio"]),
        ("app.cs", "csharp-ls", &[]),
        (
            "app.csx",
            "omnisharp",
            &["--languageserver", "--encoding", "utf-8"],
        ),
        ("build.zig", "zls", &[]),
        ("init.lua", "lua-language-server", &[]),
    ] {
        let discover = || {
            discover_for_file_on_path(
                Path::new(file),
                &workspace,
                &path,
                DiscoveryPolicy::TrustedWorkspace,
                |_| false,
            )
        };
        assert!(discover().await.is_empty());
        let binary = binaries.join(if server == "omnisharp" {
            "OmniSharp"
        } else {
            server
        });
        executable(&binary);
        let found = discover().await;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, server);
        assert_eq!(found[0].1.args, args);
        assert!(found[0].1.supports_path(Path::new(file)));
        fs::remove_file(binary).unwrap();
    }
}
