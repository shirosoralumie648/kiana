//! Opens update packages and exposes the manifest and artifact for verification.

use std::{
    io::{self, BufRead, BufReader, Read, Seek},
    path::{Path, PathBuf},
};

use kiana_desktop_core::update_policy::{
    UpdateManifest, artifact_sha256, open_regular_update_file,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::hex_nibble;

const MAX_ARTIFACT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_METADATA_BYTES: u64 = 16 * 1024;
const MAX_PACKAGE_BYTES: u64 = 2 * MAX_ARTIFACT_BYTES + MAX_METADATA_BYTES;

pub(super) enum Artifact {
    Installer(PathBuf),
    CombinedDigest([u8; 32]),
}

impl Artifact {
    pub(super) fn digest(self) -> io::Result<[u8; 32]> {
        let path = match self {
            Self::Installer(path) => path,
            Self::CombinedDigest(digest) => return Ok(digest),
        };
        let file = open_regular_update_file(&path)?;
        if file.metadata()?.len() > MAX_ARTIFACT_BYTES {
            return Err(invalid_package());
        }
        let mut bounded = file.take(MAX_ARTIFACT_BYTES + 1);
        let digest = artifact_sha256(&mut bounded)?;
        if bounded.limit() == 0 {
            return Err(invalid_package());
        }
        Ok(digest)
    }
}

pub(super) fn read(path: &Path) -> io::Result<(UpdateManifest, Artifact)> {
    let mut file = open_regular_update_file(path)?;
    let length = file.metadata()?.len();
    if length > MAX_PACKAGE_BYTES {
        return Err(invalid_package());
    }
    if length <= MAX_METADATA_BYTES
        && let Some(installer) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".update.json"))
            .filter(|name| !name.is_empty())
    {
        let mut metadata = Vec::new();
        file.by_ref()
            .take(MAX_METADATA_BYTES + 1)
            .read_to_end(&mut metadata)?;
        if metadata.len() as u64 <= MAX_METADATA_BYTES
            && let Ok(value) =
                serde_json::from_slice(metadata.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&metadata))
            && let Ok(manifest) = decode_manifest(value)
        {
            return Ok((
                manifest,
                Artifact::Installer(path.with_file_name(installer)),
            ));
        }
        file.rewind()?;
    }

    let mut bounded = BufReader::new(file.take(MAX_PACKAGE_BYTES + 1));
    if bounded.fill_buf()?.starts_with(b"\xef\xbb\xbf") {
        bounded.consume(3);
    }
    let (manifest, digest) = read_combined(&mut bounded)?;
    if bounded.into_inner().limit() == 0 {
        return Err(invalid_package());
    }
    Ok((manifest, Artifact::CombinedDigest(digest)))
}

fn read_combined(reader: &mut impl BufRead) -> io::Result<(UpdateManifest, [u8; 32])> {
    if next_token(reader)? != Some(b'{') {
        return Err(invalid_package());
    }
    let mut manifest = None;
    let mut digest = None;
    // The legacy package is a JSON object with two fields in either order. Only the
    // manifest and keys use the JSON deserializer, which buffers individual strings.
    loop {
        let key: String = read_json(reader)?;
        if next_token(reader)? != Some(b':') {
            return Err(invalid_package());
        }
        match key.as_str() {
            "manifest" if manifest.is_none() => {
                manifest = Some(decode_manifest(read_json(reader)?)?);
            }
            "artifact_hex" if digest.is_none() => {
                if next_token(reader)? != Some(b'"') {
                    return Err(invalid_package());
                }
                digest = Some(artifact_sha256(HexArtifact {
                    reader: &mut *reader,
                    remaining: MAX_ARTIFACT_BYTES,
                    closed: false,
                })?);
            }
            _ => return Err(invalid_package()),
        }
        match next_token(reader)? {
            Some(b',') => {}
            Some(b'}') => break,
            _ => return Err(invalid_package()),
        }
    }
    if next_token(reader)?.is_some() {
        return Err(invalid_package());
    }
    manifest.zip(digest).ok_or_else(invalid_package)
}

fn read_json<T: DeserializeOwned>(reader: &mut impl Read) -> io::Result<T> {
    T::deserialize(&mut serde_json::Deserializer::from_reader(
        reader.take(MAX_METADATA_BYTES),
    ))
    .map_err(|error| {
        error
            .io_error_kind()
            .map_or_else(invalid_package, io::Error::from)
    })
}

fn decode_manifest(value: Value) -> io::Result<UpdateManifest> {
    let fields = value.as_object().ok_or_else(invalid_package)?;
    if fields.keys().any(|key| {
        !matches!(
            key.as_str(),
            "version"
                | "source"
                | "sha256"
                | "signature"
                | "kill_switch"
                | "target_triple"
                | "component"
                | "key_id"
        )
    }) {
        return Err(invalid_package());
    }
    let manifest: UpdateManifest = serde_json::from_value(value).map_err(|_| invalid_package())?;
    if manifest.version.len() > 256
        || manifest.source.len() > 4096
        || manifest.sha256.len() > 64
        || manifest.signature.len() > 128
        || manifest.target_triple.len() > 128
        || manifest.component.len() > 128
        || manifest.key_id.len() > 128
    {
        return Err(invalid_package());
    }
    Ok(manifest)
}

fn next_token(reader: &mut impl BufRead) -> io::Result<Option<u8>> {
    loop {
        let chunk = reader.fill_buf()?;
        if let Some(offset) = chunk
            .iter()
            .position(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
        {
            let token = chunk[offset];
            reader.consume(offset + 1);
            return Ok(Some(token));
        }
        if chunk.is_empty() {
            return Ok(None);
        }
        let len = chunk.len();
        reader.consume(len);
    }
}

struct HexArtifact<R> {
    reader: R,
    remaining: u64,
    closed: bool,
}

impl<R: Read> HexArtifact<R> {
    fn nibble(&mut self) -> io::Result<Option<u8>> {
        let mut byte = [0];
        self.reader.read_exact(&mut byte)?;
        let character = match byte[0] {
            b'"' => return Ok(None),
            b'\\' => {
                // Hex digits can only be represented by a JSON Unicode escape of the form \u00xx.
                let mut escape = [0; 5];
                self.reader.read_exact(&mut escape)?;
                let [b'u', b'0', b'0', high, low] = escape else {
                    return Err(invalid_package());
                };
                (hex_nibble(high).ok_or_else(invalid_package)? << 4)
                    | hex_nibble(low).ok_or_else(invalid_package)?
            }
            character => character,
        };
        hex_nibble(character).map(Some).ok_or_else(invalid_package)
    }
}

impl<R: Read> Read for HexArtifact<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let mut written = 0;
        while written < output.len() && !self.closed {
            let Some(high) = self.nibble()? else {
                self.closed = true;
                break;
            };
            let low = self.nibble()?.ok_or_else(invalid_package)?;
            self.remaining = self.remaining.checked_sub(1).ok_or_else(invalid_package)?;
            output[written] = (high << 4) | low;
            written += 1;
        }
        Ok(written)
    }
}

fn invalid_package() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
