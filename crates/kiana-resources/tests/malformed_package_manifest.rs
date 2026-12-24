//! `packages/coding-agent/test/suite/regressions/7187-malformed-package-manifest.test.ts`
//! 的 Rust 移植：`package.json#kiana` 里的非法字段被忽略，但同文件里的合法字段仍然生效。

#![cfg(unix)]
#![allow(clippy::await_holding_lock)] // TestEnv 在 await 期间持有环境锁以串行化进程环境。

use crate::common;

use std::path::Path;

use common::TestEnv;
use kiana_config::settings::schema::{PackageSource, Settings};
use kiana_resources::package::{PackageManager, ResolveExtensionSourcesOptions};

#[tokio::test]
async fn ignores_invalid_resource_fields_without_dropping_valid_fields() {
    let env = TestEnv::new();
    let package_dir = Path::new(&env.agent_dir).join("npm/node_modules/bad-package");
    let skill_path = package_dir.join("skills/bad/SKILL.md");
    let prompt_path = package_dir.join("prompts/valid.md");
    env.write(
        &skill_path,
        "---\nname: bad\ndescription: Must not load\n---\n",
    );
    env.write(&prompt_path, "Valid prompt\n");
    env.write(
        package_dir.join("package.json"),
        "{\"name\":\"bad-package\",\"version\":\"1.0.0\",\"kiana\":{\"skills\":\"./skills\",\"prompts\":[\"./prompts\"]}}",
    );
    let settings_manager = env.settings_manager(Settings {
        packages: Some(vec![PackageSource::Text("npm:bad-package".to_string())]),
        ..Settings::default()
    });
    let package_manager = env.manager(&settings_manager);

    let resources = package_manager.resolve(None).await.expect("resolve");
    assert!(
        !resources
            .skills
            .iter()
            .any(|resource| resource.path == skill_path.to_string_lossy())
    );
    assert!(
        resources
            .prompts
            .iter()
            .any(|resource| resource.path == prompt_path.to_string_lossy())
    );
}

#[tokio::test]
async fn rejects_manifest_paths_and_directory_links_outside_the_package() {
    use std::os::unix::fs::symlink;

    let env = TestEnv::new();
    let base = env.root();
    let root = Path::new(&base);
    let package = root.join("local/package");
    let outside = root.join("etc");
    env.write(outside.join("passwd"), "synthetic fixture");
    env.write(outside.join("outer.md"), "outside the package");
    env.write(outside.join("outer.ts"), "// outside the package");
    env.write(package.join("prompts/valid.md"), "valid");
    env.write(package.join("valid.ts"), "// valid");
    env.write(package.join("nested/index.js"), "// valid fallback");
    env.write(
        package.join("package.json"),
        r#"{"kiana":{"prompts":["../../etc/passwd","../../etc/*.md","./prompts/external/*.md","./prompts"],"extensions":["./nested","../../etc/passwd","./valid.ts"]}}"#,
    );
    env.write(
        package.join("nested/package.json"),
        r#"{"kiana":{"extensions":["../../../etc/outer.ts","./alias.ts"]}}"#,
    );
    symlink(&outside, package.join("prompts/external")).expect("directory link");
    symlink(
        outside.join("outer.md"),
        package.join("prompts/external.md"),
    )
    .expect("file link");
    symlink(outside.join("outer.ts"), package.join("nested/alias.ts")).expect("extension link");
    symlink(outside.join("outer.ts"), package.join("nested/index.ts")).expect("fallback link");

    let settings_manager = env.settings_manager(Settings::default());
    let manager = env.manager(&settings_manager);
    let resources = manager
        .resolve_extension_sources(
            &[package.to_string_lossy().into_owned()],
            ResolveExtensionSourcesOptions::default(),
        )
        .await
        .expect("resolve package");

    assert_eq!(resources.prompts.len(), 1);
    assert_eq!(
        resources.prompts[0].path,
        package.join("prompts/valid.md").to_string_lossy()
    );
    let extension_paths: Vec<_> = resources
        .extensions
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    assert_eq!(
        extension_paths,
        [
            package.join("nested/index.js").to_string_lossy(),
            package.join("valid.ts").to_string_lossy(),
        ]
    );
}

#[tokio::test]
async fn confines_absolute_manifest_globs_and_limits_recursive_depth() {
    let env = TestEnv::new();
    let base = env.root();
    let root = Path::new(&base);
    let package = root.join("package");
    let glob_root = package.join("glob-root");
    let limit = (0..31).fold(glob_root, |path, _| path.join("nested"));
    let included = limit.join("included.md");
    let absolute = package.join("absolute/kept.md");
    env.write(&included, "depth 32");
    env.write(limit.join("nested/excluded.md"), "depth 33");
    env.write(&absolute, "inside absolute path");
    env.write(root.join("outside/unrelated.md"), "outside absolute path");
    let manifest = serde_json::json!({
        "kiana": {"prompts": [
            "./glob-root/**/*.md".to_owned(),
            format!("{}/absolute/*.md", package.display()),
            format!("{}/outside/*.md", root.display()),
        ]},
    });
    env.write(package.join("package.json"), &manifest.to_string());
    let settings_manager = env.settings_manager(Settings::default());
    let manager = env.manager(&settings_manager);
    let resources = manager
        .resolve_extension_sources(
            &[package.to_string_lossy().into_owned()],
            ResolveExtensionSourcesOptions::default(),
        )
        .await
        .expect("resolve package");
    let prompt_paths: Vec<_> = resources
        .prompts
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    assert_eq!(
        prompt_paths,
        [included.to_string_lossy(), absolute.to_string_lossy()]
    );
}
