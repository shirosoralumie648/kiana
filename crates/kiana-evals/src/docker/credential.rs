use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use super::{AuthFileCause, DockerError, ExecOutput, package_root, path_text, spawn_error};

pub(super) fn add_legacy_bootstrap_mounts(args: &mut Vec<String>) {
    let directory = package_root().join("docker");
    for script in ["entrypoint.ts", "credential-broker.ts", "legacy-fetch.ts"] {
        let path = path_text(&directory.join(script));
        args.push("--mount".to_string());
        args.push(format!(
            "type=bind,source={path},target=/repo/packages/evals/docker/{script},readonly"
        ));
    }
}

pub(super) fn read_auth(path: &Path) -> Result<serde_json::Value, DockerError> {
    let bytes = std::fs::read(path).map_err(|error| DockerError::InvalidAuthFile {
        path: path_text(path),
        source: AuthFileCause::Io(error),
    })?;
    kiana_json::parse(&String::from_utf8_lossy(&bytes)).map_err(|source| {
        DockerError::InvalidAuthFile {
            path: path_text(path),
            source: AuthFileCause::Json(source),
        }
    })
}

pub(super) fn selected_api_key(path: &Path, provider: &str) -> Result<String, DockerError> {
    let credentials = read_auth(path)?;
    let credential = &credentials[provider];
    if let Some(key) = credential["key"].as_str()
        && credential["type"].as_str() == Some("api_key")
    {
        return Ok(key.to_string());
    }
    Err(DockerError::message(format!(
        "Docker evaluation requires an API key credential for provider {provider}."
    )))
}

/// Docker receives exactly one selected key on stdin. A root-only bootstrap consumes it before
/// starting the unprivileged runtime and injects it only on the fixed upstream model route.
#[expect(
    clippy::disallowed_methods,
    reason = "docker login 需经 stdin 传入密钥并保留输出/错误语义"
)]
pub(super) fn execute_with_key(
    args: &[String],
    key: String,
    capture: bool,
) -> Result<ExecOutput, DockerError> {
    if key.is_empty() || key.len() > 4096 || !key.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
    {
        return Err(DockerError::message(
            "Docker evaluation API key has an invalid format.",
        ));
    }
    let mut process = Command::new("docker");
    process
        .args(args)
        .current_dir(package_root())
        .stdin(Stdio::piped())
        .stdout(if capture {
            Stdio::piped()
        } else {
            Stdio::inherit()
        })
        .stderr(Stdio::inherit());
    let mut child = process
        .spawn()
        .map_err(|error| spawn_error("docker", &error))?;
    let mut stdin = child
        .stdin
        .take()
        .expect("docker stdin was configured as a pipe");
    let mut key = key.into_bytes();
    let written = stdin.write_all(&key);
    drop(stdin);
    key.fill(0);
    std::hint::black_box(&key);
    let output = child.wait_with_output()?;
    written?;
    Ok(ExecOutput {
        status: output.status.code().unwrap_or(1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn legacy_bootstrap_mounts_only_trusted_read_only_scripts() {
        let mut args = Vec::new();
        super::add_legacy_bootstrap_mounts(&mut args);
        let scripts = ["entrypoint.ts", "credential-broker.ts", "legacy-fetch.ts"];
        let (mounts, remainder) = args.as_chunks::<2>();
        assert!(remainder.is_empty());
        assert_eq!(mounts.len(), scripts.len());
        for ([flag, mount], script) in mounts.iter().zip(scripts) {
            assert_eq!(flag, "--mount");
            assert!(mount.contains(&format!("/docker/{script},target=")));
            assert!(mount.ends_with(&format!("/docker/{script},readonly")));
        }
    }
}
