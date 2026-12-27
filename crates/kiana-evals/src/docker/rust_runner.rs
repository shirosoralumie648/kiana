use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use kiana_ai::providers::all::get_builtin_model;
use sha2::{Digest as _, Sha256};

use crate::cli::write_stdout_line;

use super::{
    DockerError, create_dir_once, credential, execute, path_text, push_environment,
    require_eval_auth_file, require_success,
};

const RUNTIME: &[(&str, &str)] = &[
    ("Dockerfile", include_str!("../../docker/Dockerfile.rust")),
    (
        "credential-broker.ts",
        include_str!("../../docker/credential-broker.ts"),
    ),
    (
        "rust-entrypoint.ts",
        include_str!("../../docker/rust-entrypoint.ts"),
    ),
];

const USAGE: &str = "Usage: kiana-evals docker [--binary PATH] [--provider ID --model ID [--thinking LEVEL] [--api-key-env NAME]]\nWithout model options, runs the Linux kiana binary's --version inside Docker. With model options, scores a headless exact-response smoke trial.";

#[derive(Default)]
struct RustOptions {
    binary: Option<PathBuf>,
    provider: Option<String>,
    model: Option<String>,
    thinking: Option<String>,
    api_key_env: Option<String>,
}

impl RustOptions {
    fn parse(args: &[String]) -> Result<Self, DockerError> {
        let mut options = Self::default();
        for pair in args.chunks(2) {
            let value = pair
                .get(1)
                .filter(|value| !value.is_empty() && !value.starts_with("--"))
                .ok_or_else(|| {
                    DockerError::message(format!("{} requires a value.\n{USAGE}", pair[0]))
                })?;
            match pair[0].as_str() {
                "--binary" => options.binary = Some(PathBuf::from(value)),
                "--provider" => options.provider = Some(value.clone()),
                "--model" => options.model = Some(value.clone()),
                "--thinking" => options.thinking = Some(value.clone()),
                "--api-key-env" => options.api_key_env = Some(value.clone()),
                flag => {
                    return Err(DockerError::message(format!(
                        "Unsupported Docker eval argument: {flag}\n{USAGE}"
                    )));
                }
            }
        }
        if options.provider.is_some() != options.model.is_some()
            || (options.provider.is_none()
                && (options.thinking.is_some() || options.api_key_env.is_some()))
        {
            return Err(DockerError::message(
                "Docker live evaluation requires both --provider and --model.",
            ));
        }
        if let Some(level) = options.thinking.as_deref()
            && kiana_coding_agent::cli::args::parse_thinking_level(level).is_none()
        {
            return Err(DockerError::message(format!(
                "Invalid Docker eval thinking level: {level}"
            )));
        }
        Ok(options)
    }
}

/// Run a credential-free version check or a model-backed smoke evaluation of a Linux `kiana`.
pub fn run_rust_cli(args: &[String], cwd: &Path) -> Result<i32, DockerError> {
    if matches!(args, [help] if help == "--help" || help == "-h") {
        write_stdout_line(format_args!("{USAGE}"));
        return Ok(0);
    }
    let options = RustOptions::parse(args)?;
    let binary = match &options.binary {
        Some(path) => cwd.join(path),
        None => workspace_binary(cwd)?,
    };
    let (staged, tag) = stage_runtime(&binary)?;
    require_success(
        "docker",
        &[
            "build".into(),
            "--tag".into(),
            tag.clone(),
            path_text(&staged.0),
        ],
    )?;
    let mut docker_args = [
        "run",
        "--rm",
        "--read-only",
        "--cap-drop=ALL",
        "--cap-add=CHOWN",
        "--cap-add=SETUID",
        "--cap-add=SETGID",
        "--security-opt=no-new-privileges",
        "--tmpfs",
        "/tmp:rw,noexec,nosuid,mode=1777",
    ]
    .map(str::to_string)
    .to_vec();
    if let (Some(provider), Some(model)) = (&options.provider, &options.model) {
        return run_live(&options, &mut docker_args, tag, provider, model);
    }
    docker_args.extend(["--network=none".into(), tag]);
    Ok(execute("docker", &docker_args, false)?.status)
}

fn run_live(
    options: &RustOptions,
    args: &mut Vec<String>,
    tag: String,
    provider: &str,
    model: &str,
) -> Result<i32, DockerError> {
    let catalog_model = get_builtin_model(provider, model).ok_or_else(|| {
        DockerError::message(format!(
            "Docker eval catalog model not found: {provider}/{model}"
        ))
    })?;
    args.push("--interactive".into());
    push_environment(args, "KIANA_PROVIDER", provider);
    push_environment(args, "KIANA_MODEL", model);
    push_environment(args, "KIANA_EVAL_UPSTREAM", &catalog_model.base_url);
    push_environment(args, "KIANA_EVAL_API", &catalog_model.api);
    if let Some(thinking) = &options.thinking {
        push_environment(args, "KIANA_EVAL_THINKING", thinking);
    }
    args.push(tag);
    let key = match &options.api_key_env {
        Some(name) => std::env::var(name).map_err(|_| {
            DockerError::message(format!("Set {name} to the selected provider API key."))
        })?,
        None => credential::selected_api_key(&require_eval_auth_file(provider)?, provider)?,
    };
    let result = credential::execute_with_key(args, key, true)?;
    if result.status != 0 {
        return Ok(result.status);
    }
    let passed = result.stdout.trim() == "Kiana";
    write_stdout_line(format_args!(
        "{provider}/{model} Docker smoke: {}",
        if passed { "passed" } else { "failed" }
    ));
    Ok(i32::from(!passed))
}

fn rust_workspace(cwd: &Path) -> Option<&Path> {
    cwd.ancestors().find(|directory| {
        directory.join("Cargo.toml").is_file()
            && directory
                .join("crates/kiana-coding-agent/Cargo.toml")
                .is_file()
    })
}

#[expect(
    clippy::disallowed_methods,
    reason = "调用 cargo metadata 定位 workspace 二进制，需保留固定参数与输出解析"
)]
fn workspace_binary(cwd: &Path) -> Result<PathBuf, DockerError> {
    let workspace = rust_workspace(cwd).ok_or_else(|| {
        DockerError::message(
            "Run Docker eval inside a Kiana Rust workspace or supply --binary PATH.",
        )
    })?;
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| workspace.join("target"), |path| cwd.join(path));
    let binary = target.join("debug/kiana");
    let status = Command::new("cargo")
        .args([
            "build",
            "--locked",
            "-p",
            "kiana-coding-agent",
            "--bin",
            "kiana",
        ])
        .env("CARGO_TARGET_DIR", &target)
        .current_dir(workspace)
        .stdin(Stdio::null())
        .status()?;
    if !status.success() || !binary.is_file() {
        return Err(DockerError::message(
            "Cannot build workspace kiana; supply a compatible Linux binary with --binary PATH.",
        ));
    }
    Ok(binary)
}

/// Owned build context keeps home, repository and credentials out of the Docker build upload.
struct BuildContext(PathBuf);

impl Drop for BuildContext {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "写 Docker build context 临时目录中的 runtime 文件，随后由 docker build 消费，不需要崩溃一致性"
)]
fn stage_runtime(binary: &Path) -> Result<(BuildContext, String), DockerError> {
    if !binary.is_file() {
        return Err(DockerError::message(format!(
            "Kiana binary does not exist: {}",
            path_text(binary)
        )));
    }
    let mut magic = [0; 4];
    std::fs::File::open(binary)?.read_exact(&mut magic)?;
    if &magic != b"\x7fELF" {
        return Err(DockerError::message(
            "Docker eval requires a Linux ELF kiana binary.",
        ));
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let path = std::env::temp_dir().join(format!("kiana-eval-docker-{id}"));
    create_dir_once(&path, 0o700)?;
    let context = BuildContext(path);
    let staged_binary = context.0.join("kiana");
    std::fs::copy(binary, &staged_binary)?;
    let mut digest = Sha256::new();
    let mut input = std::fs::File::open(staged_binary)?;
    let mut buffer = [0; 8192];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    for (file, source) in RUNTIME {
        std::fs::write(context.0.join(file), source)?;
        digest.update(file.as_bytes());
        digest.update(source.as_bytes());
    }
    Ok((
        context,
        format!("kiana-evals-rust:{}", hex::encode(digest.finalize())),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_a_kiana_workspace_from_its_nested_crate() {
        let temp = tempfile::tempdir().unwrap();
        let nested = temp.path().join("crates/kiana-coding-agent");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(temp.path().join("Cargo.toml"), "[workspace]").unwrap();
        assert_eq!(rust_workspace(&nested), None);
        std::fs::write(nested.join("Cargo.toml"), "[package]").unwrap();
        assert_eq!(rust_workspace(&nested), Some(temp.path()));
    }
}
