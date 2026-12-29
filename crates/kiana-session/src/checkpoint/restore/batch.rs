//! Per-restore bounded Git object reader.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use super::*;

#[derive(Clone)]
pub(super) struct TreeEntry {
    pub(super) oid: String,
    pub(super) mode: u32,
    pub(super) kind: String,
}

pub(super) fn snapshot_tree(bytes: &[u8]) -> Result<BTreeMap<String, TreeEntry>, CheckpointError> {
    let mut map = BTreeMap::new();
    for field in split_nul(bytes) {
        let (meta, path) = field
            .split_once('\t')
            .ok_or_else(|| CheckpointError::Metadata("invalid tree entry".into()))?;
        let mut parts = meta.split_whitespace();
        let (Some(mode), Some(kind), Some(oid), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(CheckpointError::Metadata("invalid tree metadata".into()));
        };
        let mode = u32::from_str_radix(mode, 8)
            .map_err(|_| CheckpointError::Metadata("invalid tree mode".into()))?;
        if !oid.bytes().all(|b| b.is_ascii_hexdigit()) || !(oid.len() == 40 || oid.len() == 64) {
            return Err(CheckpointError::Metadata("invalid tree object id".into()));
        }
        map.insert(
            path.to_string(),
            TreeEntry {
                oid: oid.to_string(),
                mode,
                kind: kind.to_string(),
            },
        );
    }
    Ok(map)
}

pub(super) struct BatchReader {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    max_bytes: u64,
}

impl BatchReader {
    pub(super) fn start(git: &GitRunner<'_>) -> Result<Self, CheckpointError> {
        let mut child = git
            .command(&["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child
            .stdin
            .take()
            .ok_or_else(|| CheckpointError::Metadata("missing batch input".into()))?;
        let output = child
            .stdout
            .take()
            .ok_or_else(|| CheckpointError::Metadata("missing batch output".into()))?;
        Ok(Self {
            child,
            input,
            output: BufReader::new(output),
            max_bytes: git.manager.options.max_total_bytes,
        })
    }

    pub(super) fn read(&mut self, entry: &TreeEntry) -> Result<Vec<u8>, CheckpointError> {
        if entry.kind != "blob" {
            return Err(CheckpointError::Metadata(
                "snapshot entry is not a blob".into(),
            ));
        }
        writeln!(self.input, "{}", entry.oid)?;
        self.input.flush()?;
        read_batch_response(&mut self.output, entry, self.max_bytes)
    }
}

fn read_batch_response(
    output: &mut impl BufRead,
    entry: &TreeEntry,
    max_bytes: u64,
) -> Result<Vec<u8>, CheckpointError> {
    let mut header = Vec::new();
    output.by_ref().take(256).read_until(b'\n', &mut header)?;
    let header = std::str::from_utf8(&header)
        .map_err(|_| CheckpointError::Metadata("invalid batch header".into()))?;
    let mut fields = header
        .strip_suffix('\n')
        .ok_or_else(|| CheckpointError::Metadata("truncated batch header".into()))?
        .split(' ');
    let (Some(oid), Some(kind), Some(size), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return Err(CheckpointError::Metadata(
            "missing or invalid batch object".into(),
        ));
    };
    let size: u64 = size
        .parse()
        .map_err(|_| CheckpointError::Metadata("invalid batch length".into()))?;
    if oid != entry.oid || kind != "blob" || size > max_bytes || usize::try_from(size).is_err() {
        return Err(CheckpointError::Metadata(
            "unexpected or oversized batch object".into(),
        ));
    }
    let mut bytes = vec![0; size as usize];
    output.read_exact(&mut bytes)?;
    let mut terminator = [0];
    output.read_exact(&mut terminator)?;
    if terminator != [b'\n'] {
        return Err(CheckpointError::Metadata("invalid batch terminator".into()));
    }
    Ok(bytes)
}

impl Drop for BatchReader {
    fn drop(&mut self) {
        if let Err(error) = self.child.kill() {
            kiana_core::tracing::debug!(%error, "batch reader already exited");
        }
        if let Err(error) = self.child.wait() {
            kiana_core::tracing::warn!(%error, "failed to reap batch reader");
        }
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    use std::io::Cursor;

    fn entry() -> TreeEntry {
        TreeEntry {
            oid: "0123456789012345678901234567890123456789".into(),
            mode: 0o100644,
            kind: "blob".into(),
        }
    }

    #[test]
    fn batch_response_checks_identity_type_length_and_terminator() {
        let entry = entry();
        let good = format!("{} blob 3\n", entry.oid)
            .into_bytes()
            .into_iter()
            .chain([0, 255, 10, 10])
            .collect::<Vec<_>>();
        assert_eq!(
            read_batch_response(&mut Cursor::new(good), &entry, 3).unwrap(),
            [0, 255, 10]
        );
        for response in [
            format!("{} missing\n", entry.oid),
            format!("{} tree 0\n\n", entry.oid),
            format!("{} blob 4\nabc", entry.oid),
            format!("{} blob 1\na!", entry.oid),
            format!("{} blob 99\n", entry.oid),
            format!("{} blob 0", entry.oid),
        ] {
            assert!(read_batch_response(&mut Cursor::new(response), &entry, 3).is_err());
        }
        assert!(
            read_batch_response(
                &mut Cursor::new(format!("{} blob 0\n\n", "a".repeat(40))),
                &entry,
                3
            )
            .is_err()
        );
        assert!(
            read_batch_response(
                &mut Cursor::new(format!("{} blob 0\n\n", entry.oid)),
                &entry,
                0
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn tree_preserves_newline_paths_and_modes() {
        let oid = "0123456789012345678901234567890123456789";
        let input = format!("100644 blob {oid}\tspace name\0100755 blob {oid}\tline\nname\0");
        let entries = snapshot_tree(input.as_bytes()).unwrap();
        assert_eq!(entries["space name"].mode, 0o100644);
        assert_eq!(entries["line\nname"].mode, 0o100755);
        assert_eq!(entries["line\nname"].oid, entries["space name"].oid);
    }
}
