use std::path::Path;

struct DrainFailure {
    error: std::io::Error,
    kept: Vec<u8>,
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
                return Err(DrainFailure { error, kept });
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
) -> Result<(Vec<u8>, bool, Vec<u8>, Option<std::io::Error>), std::io::Error>
where
    O: tokio::io::AsyncRead + Unpin,
    E: tokio::io::AsyncRead + Unpin,
{
    let (stdout_result, stderr_result) = tokio::join!(
        drain_capped(stdout, max_bytes),
        drain_capped(stderr, max_bytes),
    );
    let (out, out_truncated) = stdout_result.map_err(|failure| failure.error)?;
    let (err, stderr_error) = match stderr_result {
        Ok((bytes, truncated)) => {
            if truncated {
                kiana_core::tracing::warn!("managed script stderr exceeded the output limit");
            }
            (bytes, None)
        }
        Err(failure) => {
            kiana_core::tracing::warn!(error = %failure.error, "cannot fully read managed script stderr");
            (failure.kept, Some(failure.error))
        }
    };
    Ok((out, out_truncated, err, stderr_error))
}

pub(super) fn stdout_read_error(script: &Path, error: std::io::Error) -> String {
    format!(
        "cannot fully read stdout from managed script {}: {error}",
        script.display()
    )
}
