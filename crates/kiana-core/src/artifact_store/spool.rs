//! Streaming import of a process-owned output handle. Never open a path
//! described by the process, a hook or an LLM.
use super::*;
use std::io::{BufRead, BufReader, BufWriter, Seek};

pub(super) fn write_private_stream(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> Result<u64, ArtifactError>,
) -> Result<(), ArtifactError> {
    let parent = path
        .parent()
        .ok_or_else(|| ArtifactError::Io("artifact path has no parent".to_string()))?;
    let temp_name = format!(".tmp-{}-{}", std::process::id(), uuid::Uuid::new_v4());
    let temp_path = parent.join(temp_name);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp_path).map_err(io_error)?;
    let result = (|| -> Result<(), ArtifactError> {
        let expected = write(&mut file)?;
        file.flush().map_err(io_error)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(io_error)?;
        }
        let written = file.metadata().map_err(io_error)?.len();
        if written != expected {
            return Err(ArtifactError::Io(format!(
                "artifact write incomplete: wrote {written} of {expected} bytes"
            )));
        }
        Ok(())
    })();
    drop(file);
    let result = result.and_then(|()| fs::rename(&temp_path, path).map_err(io_error));
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

impl ArtifactStore {
    /// Import a complete shell log. The observer receives sanitized UTF-8
    /// lines only, and only a completed file is ever published. Reject an
    /// unbounded single record instead of publishing an incomplete artifact.
    pub fn save_spool(
        &self,
        id: &str,
        tool: &str,
        mut input: std::fs::File,
        mut observe: impl FnMut(&str),
    ) -> Result<ArtifactHandle, ArtifactError> {
        validate_component(id, "artifact id")?;
        let (base, _guard) = base_lock(&self.base_dir, true)?.expect("created artifact base");
        let root = self.ensure_dir(&base)?;
        let file_name = format!("{id}.{}.{ARTIFACT_EXTENSION}", sanitize_tool_name(tool));
        let path = ensure_within(&root, &root.join(&file_name))?;
        match self.checked_path_for_id(id) {
            Err(ArtifactError::NotFound(_)) => {}
            Err(e) => return Err(e),
            Ok(_) => return Err(io_error(io::ErrorKind::AlreadyExists.into())),
        }
        input.rewind().map_err(io_error)?;
        let mut source = BufReader::new(input);
        let mut redacted = false;
        let mut bytes = 0;
        write_private_stream(&path, |dest| {
            let mut out = BufWriter::new(dest);
            let mut raw = Vec::new();
            let mut key = false;
            loop {
                raw.clear();
                const MAX_RECORD: u64 = 16 * 1024 * 1024;
                let read = source
                    .by_ref()
                    .take(MAX_RECORD + 1)
                    .read_until(b'\n', &mut raw)
                    .map_err(io_error)?;
                if read == 0 {
                    break;
                }
                if read as u64 > MAX_RECORD {
                    return Err(ArtifactError::Io(
                        "shell output line exceeds safe import size".into(),
                    ));
                }
                let line = String::from_utf8_lossy(&raw);
                key |= line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----");
                let (safe, changed) = if key {
                    if line.contains("-----END ") && line.contains("PRIVATE KEY-----") {
                        key = false;
                    }
                    ("[REDACTED:private_key]\n".into(), true)
                } else {
                    redact_secrets(&line)
                };
                redacted |= changed;
                observe(&safe);
                out.write_all(safe.as_bytes()).map_err(io_error)?;
                bytes += safe.len() as u64;
            }
            out.flush().map_err(io_error)?;
            Ok(bytes)
        })?;
        Ok(ArtifactHandle {
            id: id.to_string(),
            path: self.root.join(file_name),
            bytes,
            redacted,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spool_redacts_pem_and_never_overwrites_a_previous_handle() {
        let dir = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(dir.path(), "s").unwrap();
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(b"top\n-----BEGIN PRIVATE KEY-----\nfake-private-material\n-----END PRIVATE KEY-----\nbottom").unwrap();
        let mut seen = String::new();
        let handle = store
            .save_spool("abc", "bash", f.try_clone().unwrap(), |s| seen.push_str(s))
            .unwrap();
        assert!(handle.redacted);
        assert!(!seen.contains("fake-private-material"));
        assert!(seen.starts_with("top\n") && seen.ends_with("bottom"));
        assert_eq!(seen, store.read("abc").unwrap());
        assert!(store.save_spool("abc", "other", f, |_| {}).is_err());
    }
}
