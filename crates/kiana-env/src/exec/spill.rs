use crate::sys;
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

pub(super) const MAX_SPILL_BYTES: u64 = 256 * 1024 * 1024;

/// A random version 4 UUID used as a filename, not as a security token.
pub(super) fn random_uuid() -> String {
    let mut bytes = sys::random_bytes();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

#[derive(Debug, PartialEq, Eq)]
pub struct SpillLimits {
    pub(super) after_bytes: u64,
    pub(super) after_lines: u64,
    pub(super) max_bytes: u64,
    pub(super) dir: Option<String>,
}

/// Saves the original bytes of both output streams once either threshold is crossed.
pub(super) struct Spill {
    pub(super) limits: SpillLimits,
    pub(super) seen_bytes: u64,
    pub(super) seen_newlines: u64,
    pub(super) prefix: Vec<Vec<u8>>,
    pub(super) file: Option<File>,
    pub(super) path: Option<String>,
    pub(super) truncated: Option<Truncation>,
    saved_bytes: u64,
}

pub(super) struct Truncation {
    reason: &'static str,
    message: String,
}

impl Spill {
    pub(super) fn new(limits: SpillLimits) -> Self {
        Self {
            limits,
            seen_bytes: 0,
            seen_newlines: 0,
            prefix: Vec::new(),
            file: None,
            path: None,
            truncated: None,
            saved_bytes: 0,
        }
    }

    pub(super) fn push(&mut self, chunk: &[u8], tmpdir: &str) {
        self.seen_bytes = self.seen_bytes.saturating_add(chunk.len() as u64);
        if self.truncated.is_some() || chunk.is_empty() {
            return;
        }
        if self.file.is_none() {
            self.seen_newlines += chunk.iter().filter(|byte| **byte == b'\n').count() as u64;
            let lines = self.seen_newlines + u64::from(chunk.last() != Some(&b'\n'));
            if self.seen_bytes <= self.limits.after_bytes
                && self.seen_bytes <= self.limits.max_bytes
                && lines <= self.limits.after_lines
            {
                self.prefix.push(chunk.to_vec());
                return;
            }
            let result = self.start(tmpdir).and_then(|file| {
                self.file = Some(file);
                for chunk in std::mem::take(&mut self.prefix) {
                    self.write(&chunk)?;
                }
                Ok(())
            });
            if let Err(error) = result {
                self.truncate(
                    "io_error",
                    format!("Could not write the output log: {error}."),
                );
                return;
            }
        }
        let remaining = self.limits.max_bytes.saturating_sub(self.saved_bytes);
        let keep = remaining.min(chunk.len() as u64) as usize;
        if let Err(error) = self.write(&chunk[..keep]) {
            self.truncate(
                "io_error",
                format!("Could not write the output log: {error}."),
            );
        } else if keep < chunk.len() {
            self.truncate(
                "limit_exceeded",
                format!(
                    "The output log reached its {}-byte limit.",
                    self.limits.max_bytes
                ),
            );
        }
    }

    fn write(&mut self, mut chunk: &[u8]) -> io::Result<()> {
        let file = self.file.as_mut().expect("opened before writing");
        while !chunk.is_empty() {
            match file.write(chunk) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(wrote) => {
                    self.saved_bytes += wrote as u64;
                    chunk = &chunk[wrote..];
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn truncate(&mut self, reason: &'static str, message: String) {
        self.truncated = Some(Truncation { reason, message });
        self.prefix = Vec::new();
        self.file.take();
    }

    pub(super) fn metadata(&self) -> Value {
        let mut fields = json!({});
        if let Some(path) = &self.path {
            fields["spillPath"] = json!(path);
        }
        if let Some(truncated) = &self.truncated {
            fields["spillTruncated"] = json!(true);
            fields["spillTruncatedReason"] = json!(truncated.reason);
            fields["spillBytes"] = json!(self.saved_bytes);
            fields["spillDroppedBytes"] = json!(self.seen_bytes - self.saved_bytes);
            fields["spillWarning"] = json!(format!(
                "{} Execution continued without complete logging.",
                truncated.message,
            ));
        }
        fields
    }

    /// Create a fresh temporary directory so the log is private and its name never overwrites a file.
    fn start(&mut self, tmpdir: &str) -> io::Result<File> {
        let prefix = Path::new(self.limits.dir.as_deref().unwrap_or(tmpdir)).join("tmp-");
        let directory = sys::mkdtemp(&prefix.to_string_lossy())?;
        let path = Path::new(&directory).join(format!("kiana-output-{}.log", random_uuid()));
        match OpenOptions::new().append(true).create_new(true).open(&path) {
            Ok(file) => {
                self.path = Some(path.to_string_lossy().into_owned());
                Ok(file)
            }
            Err(error) => {
                let _ = std::fs::remove_dir(directory);
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spill_keeps_the_exact_prefix_and_counts_every_truncated_byte() {
        let mut spill = Spill::new(SpillLimits {
            after_bytes: 5,
            after_lines: 100,
            max_bytes: 6,
            dir: None,
        });
        let tmpdir = std::env::temp_dir();
        let tmpdir = tmpdir.to_string_lossy();
        spill.push(b"ab", &tmpdir);
        spill.push(b"cdefgh", &tmpdir);
        spill.push(b"ijkl", &tmpdir);
        let log = Path::new(spill.path.as_ref().unwrap());
        assert_eq!(std::fs::read(log).unwrap(), b"abcdef");
        let fields = spill.metadata();
        assert_eq!(fields["spillTruncatedReason"], "limit_exceeded");
        assert_eq!(fields["spillBytes"], 6);
        assert_eq!(fields["spillDroppedBytes"], 6);
        std::fs::remove_dir_all(log.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_disk_write_error_preserves_the_existing_path() {
        let mut spill = Spill::new(SpillLimits {
            after_bytes: 0,
            after_lines: 0,
            max_bytes: 64,
            dir: None,
        });
        let tmpdir = std::env::temp_dir();
        let tmpdir = tmpdir.to_string_lossy();
        spill.push(b"prefix", &tmpdir);
        let path = spill.path.clone().unwrap();
        spill.file = Some(File::open(&path).unwrap());
        spill.push(b"extra", &tmpdir);
        assert_eq!(std::fs::read(&path).unwrap(), b"prefix");
        assert_eq!(spill.metadata()["spillTruncatedReason"], "io_error");
        assert_eq!(spill.metadata()["spillBytes"], 6);
        assert_eq!(spill.metadata()["spillDroppedBytes"], 5);
        std::fs::remove_dir_all(Path::new(&path).parent().unwrap()).unwrap();
    }
}
