use std::path::Path;

use super::super::script_protocol::{ScriptProtocol, parse_script_protocol};

#[derive(Debug)]
pub(super) struct ScriptOutput {
    pub(super) status_success: bool,
    pub(super) exit_code: Option<i32>,
    pub(super) text: String,
    pub(super) stdout: String,
    pub(super) stdout_truncated: bool,
    pub(super) stderr_truncated: bool,
    pub(super) text_truncated: bool,
}

impl ScriptOutput {
    pub(super) fn from_streams(
        status_success: bool,
        exit_code: Option<i32>,
        stdout: Vec<u8>,
        stdout_truncated: bool,
        stderr: Vec<u8>,
        stderr_truncated: bool,
        max_bytes: usize,
    ) -> Self {
        let stdout = String::from_utf8_lossy(&stdout).into_owned();
        let (text, text_truncated) = merge_script_text(&stdout, &stderr, max_bytes);
        Self {
            status_success,
            exit_code,
            text,
            stdout,
            stdout_truncated,
            stderr_truncated,
            text_truncated,
        }
    }

    pub(super) fn protocol(&self) -> Option<ScriptProtocol> {
        (!self.stdout_truncated)
            .then(|| parse_script_protocol(&self.stdout))
            .flatten()
    }
}

struct DrainFailure {
    error: std::io::Error,
    kept: Vec<u8>,
    truncated: bool,
}

async fn drain_capped<R>(
    reader: &mut Option<R>,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), DrainFailure>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 8192];
    loop {
        let result = match reader.as_mut() {
            Some(pipe) => pipe.read(&mut chunk).await,
            None => break,
        };
        match result {
            Ok(0) => break,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                // Close a failed pipe so its writer cannot remain blocked while we wait.
                reader.take();
                return Err(DrainFailure {
                    error,
                    kept,
                    truncated,
                });
            }
            Ok(read) => {
                if kept.len() < max_bytes {
                    let take = (max_bytes - kept.len()).min(read);
                    kept.extend_from_slice(&chunk[..take]);
                    if take < read {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
        }
    }
    Ok((kept, truncated))
}

pub(super) async fn drain_script_streams<O, E>(
    stdout: &mut Option<O>,
    stderr: &mut Option<E>,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool, Vec<u8>, bool, Option<std::io::Error>), std::io::Error>
where
    O: tokio::io::AsyncRead + Unpin,
    E: tokio::io::AsyncRead + Unpin,
{
    let (stdout_result, stderr_result) = tokio::join!(
        drain_capped(stdout, max_bytes),
        drain_capped(stderr, max_bytes),
    );
    let (out, out_truncated) = stdout_result.map_err(|failure| failure.error)?;
    let (err, err_truncated, stderr_error) = match stderr_result {
        Ok((bytes, truncated)) => (bytes, truncated, None),
        Err(failure) => {
            kiana_core::tracing::warn!(
                error = %failure.error,
                "cannot fully read managed script stderr"
            );
            (failure.kept, failure.truncated, Some(failure.error))
        }
    };
    Ok((out, out_truncated, err, err_truncated, stderr_error))
}

fn merge_script_text(stdout: &str, stderr: &[u8], max_bytes: usize) -> (String, bool) {
    let stderr = String::from_utf8_lossy(stderr);
    let mut text = stdout.to_owned();
    if !stderr.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&stderr);
    }
    if text.len() <= max_bytes {
        return (text, false);
    }
    let mut cut = max_bytes;
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
    text.push_str("\n[script output truncated]");
    (text, true)
}

pub(super) fn stdout_read_error(script: &Path, error: std::io::Error) -> String {
    format!(
        "cannot fully read stdout from managed script {}: {error}",
        script.display()
    )
}
