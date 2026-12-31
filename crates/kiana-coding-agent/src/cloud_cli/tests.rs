use super::*;

use std::path::Path;

struct FakeHost {
    sums: Vec<u8>,
    archive: Vec<u8>,
    packaged_version: String,
    confirm_answer: bool,
    deploy_origin: Option<String>,
    deploy_error: Option<String>,
    login_code: i32,
    events: Vec<String>,
    saved: Vec<String>,
    confirms: Vec<String>,
    watch: Option<Output>,
    confirm_stderr: Vec<String>,
}

impl FakeHost {
    fn for_version(version: &str) -> Self {
        let archive = b"archive-bytes".to_vec();
        let digest = crate::sha256_hex(&archive);
        let sums = format!("{digest}  kiana-cloud-{version}.tar.gz\n").into_bytes();
        Self {
            sums,
            archive,
            packaged_version: version.to_owned(),
            confirm_answer: false,
            deploy_origin: Some("https://account.example.com".into()),
            deploy_error: None,
            login_code: 0,
            events: Vec::new(),
            saved: Vec::new(),
            confirms: Vec::new(),
            watch: None,
            confirm_stderr: Vec::new(),
        }
    }
}

fn write_tree(destination: &Path, top: &str, version_file: &str) -> Result<(), String> {
    let package = destination.join(top);
    std::fs::create_dir_all(package.join("web")).map_err(|error| error.to_string())?;
    std::fs::create_dir_all(package.join("migrations")).map_err(|error| error.to_string())?;
    std::fs::create_dir_all(package.join("scripts")).map_err(|error| error.to_string())?;
    std::fs::create_dir_all(package.join("build")).map_err(|error| error.to_string())?;
    for name in REQUIRED_FILES {
        let content = if *name == "VERSION" {
            version_file
        } else {
            "x"
        };
        std::fs::write(package.join(name), content).map_err(|error| error.to_string())?;
    }
    std::fs::write(package.join("web/index.html"), "<html></html>")
        .map_err(|error| error.to_string())?;
    std::fs::write(package.join("migrations/0001_init.sql"), "select 1;")
        .map_err(|error| error.to_string())?;
    Ok(())
}

impl CloudDeployHost for FakeHost {
    async fn fetch(&mut self, url: &str, _max_bytes: usize) -> Result<Vec<u8>, String> {
        self.events.push(format!("fetch {url}"));
        if url.ends_with("SHA256SUMS") {
            Ok(self.sums.clone())
        } else {
            Ok(self.archive.clone())
        }
    }

    fn extract(&mut self, _archive: &Path, destination: &Path) -> Result<(), String> {
        self.events.push("extract".into());
        write_tree(
            destination,
            &format!("kiana-cloud-{}", self.packaged_version),
            &self.packaged_version,
        )
    }

    async fn deploy(
        &mut self,
        _package: &Path,
        _options: &DeployOptions,
        origin_file: &Path,
    ) -> Result<(), String> {
        self.events.push("deploy".into());
        if let Some(error) = &self.deploy_error {
            return Err(error.clone());
        }
        if let Some(origin) = &self.deploy_origin {
            std::fs::write(origin_file, format!("{origin}\n"))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    async fn confirm(&mut self, question: &str) -> Result<bool, String> {
        self.events.push("confirm".into());
        self.confirms.push(question.to_owned());
        if let Some(output) = &self.watch {
            self.confirm_stderr.push(output.captured_stderr());
        }
        Ok(self.confirm_answer)
    }

    async fn save_origin(&mut self, origin: &str) -> Result<(), String> {
        self.events.push("save_origin".into());
        self.saved.push(origin.to_owned());
        Ok(())
    }

    async fn login(&mut self) -> Result<i32, String> {
        self.events.push("login".into());
        Ok(self.login_code)
    }
}

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

#[test]
fn parse_args_accepts_deploy_flags_and_defaults() {
    assert_eq!(
        parse_args(&args(&["deploy"])).unwrap(),
        CloudCommand::Deploy(DeployOptions::default())
    );
    assert_eq!(
        parse_args(&args(&[
            "deploy",
            "--name",
            "my-worker",
            "--yes",
            "--push",
            "--force"
        ]))
        .unwrap(),
        CloudCommand::Deploy(DeployOptions {
            name: Some("my-worker".into()),
            yes: true,
            push: true,
            force: true,
        })
    );
    assert_eq!(
        parse_args(&args(&["deploy", "--name=my-worker"])).unwrap(),
        CloudCommand::Deploy(DeployOptions {
            name: Some("my-worker".into()),
            ..DeployOptions::default()
        })
    );
}

#[test]
fn parse_args_shows_help_and_rejects_bad_input() {
    assert_eq!(parse_args(&args(&["--help"])).unwrap(), CloudCommand::Help);
    assert_eq!(
        parse_args(&args(&["deploy", "--help"])).unwrap(),
        CloudCommand::Help
    );
    assert!(parse_args(&args(&[])).is_err());
    assert!(parse_args(&args(&["frobnicate"])).is_err());
    assert!(parse_args(&args(&["deploy", "--nope"])).is_err());
    assert!(parse_args(&args(&["deploy", "--name"])).is_err());
    assert!(parse_args(&args(&["deploy", "--name", "Bad_Name"])).is_err());
    assert!(parse_args(&args(&["deploy", "--name", "ab"])).is_err());
    assert!(parse_args(&args(&["deploy", "--name", "-abc"])).is_err());
}

#[test]
fn valid_worker_name_matches_cloudflare_rules() {
    assert!(valid_worker_name("kiana-account"));
    assert!(valid_worker_name("abc"));
    assert!(!valid_worker_name("ab"));
    assert!(!valid_worker_name("abc-"));
    assert!(!valid_worker_name("Upper"));
    assert!(!valid_worker_name("has space"));
}

#[test]
fn checksum_for_requires_an_exact_archive_name() {
    let digest = crate::sha256_hex(b"archive-bytes");
    let sums = format!("{digest}  kiana-cloud-0.1.0.tar.gz\n").into_bytes();
    assert_eq!(
        checksum_for(&sums, "kiana-cloud-0.1.0.tar.gz").unwrap(),
        digest
    );
    let star = format!("{digest} *kiana-cloud-0.1.0.tar.gz\n").into_bytes();
    assert_eq!(
        checksum_for(&star, "kiana-cloud-0.1.0.tar.gz").unwrap(),
        digest
    );
    assert!(checksum_for(&sums, "kiana-cloud-0.1.1.tar.gz").is_err());
    let duplicate = format!("{digest}  a.tar.gz\n{digest}  a.tar.gz\n").into_bytes();
    assert!(checksum_for(&duplicate, "a.tar.gz").is_err());
}

#[test]
fn deploy_command_args_pass_through_options_and_origin_file() {
    let options = DeployOptions {
        name: Some("my-worker".into()),
        yes: true,
        push: true,
        force: true,
    };
    assert_eq!(
        deploy_command_args(&options, Path::new("/tmp/x/origin")),
        args(&[
            "scripts/deploy.mjs",
            "--name",
            "my-worker",
            "--yes",
            "--push",
            "--force",
            "--origin-file",
            "/tmp/x/origin",
        ])
    );
    assert_eq!(
        deploy_command_args(&DeployOptions::default(), Path::new("/tmp/x/origin")),
        args(&["scripts/deploy.mjs", "--origin-file", "/tmp/x/origin"])
    );
}

#[test]
fn valid_package_version_requires_strict_semver() {
    for version in [
        "0.1.0",
        "1.2.3",
        "1.2.3-rc.1",
        "1.2.3-0",
        "1.2.3-01a",
        "1.2.3+build.5",
        "1.2.3-rc.1+build.5",
    ] {
        assert!(valid_package_version(version), "{version} 应合法");
    }
    for version in [
        "",
        "v1.2.3",
        "1.2",
        "01.2.3",
        "1.2.3-",
        "1.2.3 ",
        "1..2",
        "1.2.3-rc..1",
        "1.2.3-01",
        "1.2.3-alpha.01",
    ] {
        assert!(!valid_package_version(version), "{version} 不应合法");
    }
}

#[test]
fn validate_package_tree_requires_expected_layout() {
    let temp = tempfile::tempdir().unwrap();
    let extracted = temp.path().join("extracted");
    write_tree(&extracted, &format!("kiana-cloud-{VERSION}"), VERSION).unwrap();
    assert_eq!(
        validate_package_tree(&extracted).unwrap(),
        extracted.join(format!("kiana-cloud-{VERSION}"))
    );

    let other = temp.path().join("other-version");
    write_tree(&other, "kiana-cloud-9.9.9", "9.9.9").unwrap();
    assert_eq!(
        validate_package_tree(&other).unwrap(),
        other.join("kiana-cloud-9.9.9")
    );

    let missing_js = temp.path().join("missing-js");
    write_tree(&missing_js, &format!("kiana-cloud-{VERSION}"), VERSION).unwrap();
    std::fs::remove_file(missing_js.join(format!("kiana-cloud-{VERSION}/build/index.js"))).unwrap();
    assert!(validate_package_tree(&missing_js).is_err());

    let missing_wasm = temp.path().join("missing-wasm");
    write_tree(&missing_wasm, &format!("kiana-cloud-{VERSION}"), VERSION).unwrap();
    std::fs::remove_file(missing_wasm.join(format!("kiana-cloud-{VERSION}/build/index_bg.wasm")))
        .unwrap();
    assert!(validate_package_tree(&missing_wasm).is_err());

    let missing_catalog = temp.path().join("missing-catalog");
    write_tree(&missing_catalog, &format!("kiana-cloud-{VERSION}"), VERSION).unwrap();
    std::fs::remove_file(
        missing_catalog.join(format!("kiana-cloud-{VERSION}/scripts/model-catalog.mjs")),
    )
    .unwrap();
    assert!(validate_package_tree(&missing_catalog).is_err());

    let missing_cpu = temp.path().join("missing-cpu");
    write_tree(&missing_cpu, &format!("kiana-cloud-{VERSION}"), VERSION).unwrap();
    std::fs::remove_file(missing_cpu.join(format!("kiana-cloud-{VERSION}/scripts/worker-cpu.mjs")))
        .unwrap();
    assert_eq!(
        validate_package_tree(&missing_cpu).unwrap_err(),
        "账号服务发行包缺少 scripts/worker-cpu.mjs"
    );

    let extra = temp.path().join("extra");
    write_tree(&extra, &format!("kiana-cloud-{VERSION}"), VERSION).unwrap();
    std::fs::write(extra.join("unexpected.txt"), "x").unwrap();
    assert!(validate_package_tree(&extra).is_err());

    let wrong_top = temp.path().join("wrong-top");
    write_tree(&wrong_top, "wrong_top", VERSION).unwrap();
    assert!(validate_package_tree(&wrong_top).is_err());

    let bad_version = temp.path().join("bad-version");
    write_tree(&bad_version, "kiana-cloud-1.2.3-", "1.2.3-").unwrap();
    assert!(validate_package_tree(&bad_version).is_err());

    let mismatched = temp.path().join("mismatched");
    write_tree(&mismatched, "kiana-cloud-9.9.9", VERSION).unwrap();
    assert!(validate_package_tree(&mismatched).is_err());

    let two = temp.path().join("two");
    write_tree(&two, &format!("kiana-cloud-{VERSION}"), VERSION).unwrap();
    write_tree(&two, "kiana-cloud-9.9.9", "9.9.9").unwrap();
    assert!(validate_package_tree(&two).is_err());
}

#[cfg(unix)]
#[test]
fn validate_package_tree_rejects_symlinks() {
    let temp = tempfile::tempdir().unwrap();
    let extracted = temp.path().join("extracted");
    write_tree(&extracted, &format!("kiana-cloud-{VERSION}"), VERSION).unwrap();
    let link = extracted.join(format!("kiana-cloud-{VERSION}/scripts/link.mjs"));
    std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();
    assert!(validate_package_tree(&extracted).is_err());
}

#[tokio::test]
async fn deploy_with_success_saves_origin_then_logs_in() {
    let mut host = FakeHost::for_version(VERSION);
    host.login_code = 0;
    let output = Output::capture();
    let code = deploy_with(&mut host, DeployOptions::default(), &output)
        .await
        .unwrap();
    assert_eq!(code, 0);
    assert_eq!(host.saved, vec!["https://account.example.com".to_owned()]);
    assert_eq!(
        host.events,
        vec![
            format!("fetch {RELEASE_BASE}/v{VERSION}/SHA256SUMS"),
            format!("fetch {RELEASE_BASE}/v{VERSION}/kiana-cloud-{VERSION}.tar.gz"),
            "extract".to_owned(),
            "deploy".to_owned(),
            "save_origin".to_owned(),
            "login".to_owned(),
        ]
    );
    assert_eq!(output.captured_stderr(), "");
}

#[tokio::test]
async fn deploy_with_version_mismatch_warns_before_deploy_and_defaults_to_no() {
    let mut host = FakeHost::for_version(VERSION);
    host.packaged_version = "9.9.9".into();
    let output = Output::capture();
    host.watch = Some(output.clone());
    let error = deploy_with(&mut host, DeployOptions::default(), &output)
        .await
        .unwrap_err();
    assert_eq!(error, "已取消部署。");
    assert!(output.captured_stderr().contains("警告"));
    assert!(output.captured_stderr().contains("9.9.9"));
    assert_eq!(host.confirms.len(), 1);
    assert_eq!(host.confirm_stderr.len(), 1);
    assert!(host.confirm_stderr[0].contains("警告"));
    assert!(!host.events.contains(&"deploy".to_owned()));
    assert!(host.saved.is_empty());
}

#[tokio::test]
async fn deploy_with_version_mismatch_continues_after_yes() {
    let mut host = FakeHost::for_version(VERSION);
    host.packaged_version = "9.9.9".into();
    host.confirm_answer = true;
    let output = Output::capture();
    let code = deploy_with(&mut host, DeployOptions::default(), &output)
        .await
        .unwrap();
    assert_eq!(code, 0);
    assert_eq!(host.confirms.len(), 1);
    assert!(host.events.contains(&"deploy".to_owned()));
    assert_eq!(host.saved, vec!["https://account.example.com".to_owned()]);
}

#[tokio::test]
async fn deploy_with_version_mismatch_with_yes_still_warns_without_asking() {
    let mut host = FakeHost::for_version(VERSION);
    host.packaged_version = "9.9.9".into();
    let output = Output::capture();
    let options = DeployOptions {
        yes: true,
        ..DeployOptions::default()
    };
    let code = deploy_with(&mut host, options, &output).await.unwrap();
    assert_eq!(code, 0);
    assert!(host.confirms.is_empty());
    assert!(output.captured_stderr().contains("警告"));
}

#[tokio::test]
async fn deploy_with_checksum_mismatch_stops_before_extracting() {
    let mut host = FakeHost::for_version(VERSION);
    host.archive = b"tampered".to_vec();
    let output = Output::capture();
    let error = deploy_with(&mut host, DeployOptions::default(), &output)
        .await
        .unwrap_err();
    assert!(error.contains("SHA256"));
    assert!(!host.events.contains(&"extract".to_owned()));
    assert!(host.saved.is_empty());
}

#[tokio::test]
async fn deploy_with_missing_checksum_entry_never_fetches_the_archive() {
    let mut host = FakeHost::for_version(VERSION);
    host.sums = b"0000000000000000000000000000000000000000000000000000000000000000  other.tar.gz\n"
        .to_vec();
    let output = Output::capture();
    let error = deploy_with(&mut host, DeployOptions::default(), &output)
        .await
        .unwrap_err();
    assert!(error.contains("SHA256SUMS"));
    assert_eq!(host.events.len(), 1);
    assert!(host.events[0].ends_with("SHA256SUMS"));
}

#[tokio::test]
async fn deploy_with_failed_deploy_does_not_save_or_log_in() {
    let mut host = FakeHost::for_version(VERSION);
    host.deploy_error = Some("账号服务部署失败，退出码 1".into());
    let output = Output::capture();
    let error = deploy_with(&mut host, DeployOptions::default(), &output)
        .await
        .unwrap_err();
    assert!(error.contains("退出码 1"));
    assert!(host.saved.is_empty());
    assert!(!host.events.contains(&"login".to_owned()));
}

#[tokio::test]
async fn deploy_with_invalid_origin_does_not_save_or_log_in() {
    let mut host = FakeHost::for_version(VERSION);
    host.deploy_origin = Some("http://example.com".into());
    let output = Output::capture();
    let error = deploy_with(&mut host, DeployOptions::default(), &output)
        .await
        .unwrap_err();
    assert!(error.contains("服务地址"));
    assert!(host.saved.is_empty());
    assert!(!host.events.contains(&"login".to_owned()));
}

#[test]
fn affirmative_accepts_only_explicit_yes_answers() {
    for answer in ["y", "Y", "yes", "YES", " yes ", "是"] {
        assert!(affirmative(answer), "{answer:?} 应被视为同意");
    }
    for answer in ["", "n", "no", "maybe", "yep", "yes please", "否"] {
        assert!(!affirmative(answer), "{answer:?} 不应被视为同意");
    }
}

#[tokio::test]
async fn run_help_documents_node_and_wrangler_login() {
    let output = Output::capture();
    let code = run(&args(&["--help"]), false, false, &output).await;
    assert_eq!(code, 0);
    let stdout = output.captured_stdout();
    assert!(stdout.contains("Usage: kiana cloud deploy"));
    assert!(stdout.contains("Node.js"));
    assert!(stdout.contains("24.2"));
    assert!(stdout.contains("npx wrangler login"));
}

#[tokio::test]
async fn run_unknown_flag_reports_usage_and_fails() {
    let output = Output::capture();
    let code = run(&args(&["deploy", "--bogus"]), false, false, &output).await;
    assert_eq!(code, 1);
    assert!(output.captured_stderr().contains("未知参数"));
}

#[tokio::test]
async fn run_rejects_ephemeral_and_no_config_before_any_network() {
    let output = Output::capture();
    let code = run(&args(&["deploy"]), true, false, &output).await;
    assert_eq!(code, 1);
    assert!(output.captured_stderr().contains("--ephemeral"));

    let output = Output::capture();
    let code = run(&args(&["deploy"]), false, true, &output).await;
    assert_eq!(code, 1);
    assert!(output.captured_stderr().contains("--no-config"));
}

#[tokio::test]
async fn run_help_still_works_with_persistence_flags() {
    let output = Output::capture();
    assert_eq!(
        run(&args(&["deploy", "--help"]), true, false, &output).await,
        0
    );
    assert!(
        output
            .captured_stdout()
            .contains("Usage: kiana cloud deploy")
    );

    let output = Output::capture();
    assert_eq!(run(&args(&["--help"]), false, true, &output).await, 0);
}

#[test]
fn describe_localizes_a_saved_origin_error() {
    use crate::cloud_error::describe;
    use crate::terminal_ui::locale::Locale;
    use kiana_config::cloud::CloudError;

    let error = CloudError::InvalidSavedOrigin {
        reason: "permissions",
    };
    assert_eq!(
        describe(Locale::Chinese, &error),
        "已保存的账号服务地址无效：文件权限过宽或存在硬链接\n重新运行 kiana cloud deploy 保存有效地址，或删除已保存的地址文件后重试。"
    );
    let english = describe(Locale::English, &error);
    assert!(english.starts_with("The saved account service address is invalid: "));
    for reason in ["content", "format", "permissions", "file", "encoding"] {
        let text = describe(Locale::English, &CloudError::InvalidSavedOrigin { reason });
        assert!(!text.contains("{{"), "{text}");
    }
}
