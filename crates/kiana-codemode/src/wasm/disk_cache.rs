//! Authenticated storage for native Wasmtime modules. Only this host writes entries.

mod linux_hash;

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};
use wasmtime::{Engine, Module};

use self::linux_hash::{Digest, hmac_sha256, sha256};

const MAGIC: &[u8; 8] = b"KIANAPTC";
const FORMAT: u16 = 1;
const HEADER_LEN: usize = 22;
const MAX_METADATA: usize = 4096;
const MAX_PAYLOAD: usize = 32 * 1024 * 1024;
const MAX_CACHE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 32;
const MAX_RECORD: usize = HEADER_LEN + MAX_METADATA + MAX_PAYLOAD + 32;
const SECRET_FILE: &str = "codemode-cache.key";
const NATIVE_ABI: u16 = 1;
// A compiler patch changes native code even when the Wasm bytes and cache format are unchanged.
const CRANELIFT_VERSION: &str = "0.137.5";

pub(super) struct DiskCache {
    path: PathBuf,
    key_dir: PathBuf,
    uid: u32,
    descriptor: Value,
    key: String,
}

impl DiskCache {
    pub(super) fn open(engine: &Engine, profile: &str, wasm: &[u8]) -> Option<Self> {
        let home = std::env::home_dir()?;
        let base = home.join(".cache");
        if std::env::var_os("CARGO_TARGET_DIR").is_some_and(|path| base.starts_with(path))
            || base.ancestors().any(is_project_directory)
        {
            return None;
        }
        Self::at(
            base.join("kiana/codemode/v1"),
            home.join(".kiana/keys"),
            engine,
            profile,
            wasm,
        )
        .ok()
    }

    fn at(
        path: PathBuf,
        key_dir: PathBuf,
        engine: &Engine,
        profile: &str,
        wasm: &[u8],
    ) -> io::Result<Self> {
        let descriptor = json!({
            "wasm_sha256": hex(&sha256(&[wasm])?),
            "prelude_sha256": hex(&sha256(&[include_bytes!("../../js/prelude.js")])?),
            "host_abi": NATIVE_ABI,
            "format": FORMAT,
            "cranelift": CRANELIFT_VERSION,
            // Wasmtime's fingerprint includes target triple, CPU features, compiler flags,
            // tunables and its module version. The workspace pins Wasmtime and Cranelift.
            "engine": BuildHasherDefault::<DefaultHasher>::default()
                .hash_one(engine.precompile_compatibility_hash()),
            "profile": profile,
        });
        let key = hex(&sha256(&[kiana_json::stringify_canonical_lexical(
            &descriptor,
        )
        .as_bytes()])?);
        // SAFETY: geteuid has no pointer arguments or preconditions.
        let uid = unsafe { libc::geteuid() };
        prepare_private_directory(&path, uid)?;
        prepare_private_directory(&key_dir, uid)?;
        Ok(Self {
            path,
            key_dir,
            uid,
            descriptor,
            key,
        })
    }

    fn entry_path(&self) -> PathBuf {
        self.path.join(format!("{}.cwasm", self.key))
    }

    pub(super) fn load(&self, engine: &Engine) -> Option<Module> {
        let key = self.read_secret().ok()?;
        let entry = open_private(&self.entry_path(), self.uid).ok()?;
        let size = bounded_file_size(&entry, MAX_RECORD).ok()?;
        let mut bytes = Vec::with_capacity(size);
        entry
            .take((MAX_RECORD + 1) as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() != size {
            return None;
        }
        let (header, metadata, payload, tag) = decode_record(&bytes)?;
        let expected = hmac_sha256(&key, &[header, metadata, payload]).ok()?;
        if !authentic(tag, &expected) || metadata != self.metadata(payload).ok()?.as_bytes() {
            return None;
        }
        // SAFETY: the record came from an isolated owner-only directory and its entire
        // header, descriptor and native payload were authenticated with the local secret.
        // Deserialize these already-verified bytes rather than reopening a mutable path.
        unsafe { Module::deserialize(engine, payload) }.ok()
    }

    pub(super) fn lock(&self) -> io::Result<File> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.path.join("fill.lock"))?;
        verify_private_file(&lock, self.uid)?;
        // SAFETY: the fd belongs to the live File, which keeps this lock held until dropped.
        while unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } == -1 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        Ok(lock)
    }

    /// The caller holds the cache's cross-process fill lock.
    pub(super) fn publish(&self, module: &Module) -> io::Result<()> {
        let payload = module.serialize().map_err(io::Error::other)?;
        if payload.len() > MAX_PAYLOAD {
            return Err(invalid_record());
        }
        let metadata = self.metadata(&payload)?;
        if metadata.len() > MAX_METADATA {
            return Err(invalid_record());
        }
        let mut header = [0; HEADER_LEN];
        header[..8].copy_from_slice(MAGIC);
        header[8..10].copy_from_slice(&FORMAT.to_be_bytes());
        header[10..14].copy_from_slice(&(metadata.len() as u32).to_be_bytes());
        header[14..].copy_from_slice(&(payload.len() as u64).to_be_bytes());
        let secret = self.secret()?;
        let tag = hmac_sha256(&secret, &[&header, metadata.as_bytes(), &payload])?;
        self.atomic_write(
            &self.entry_path(),
            &[&header, metadata.as_bytes(), &payload, &tag],
        )?;
        self.prune()
    }

    fn metadata(&self, payload: &[u8]) -> io::Result<String> {
        Ok(kiana_json::stringify_canonical_lexical(&json!({
            "descriptor": self.descriptor,
            "key": self.key,
            "payload_sha256": hex(&sha256(&[payload])?),
        })))
    }

    fn read_secret(&self) -> io::Result<Digest> {
        let mut file = open_private(&self.key_dir.join(SECRET_FILE), self.uid)?;
        let mut key = [0; 32];
        if file.metadata()?.len() != key.len() as u64 {
            return Err(invalid_record());
        }
        file.read_exact(&mut key).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                invalid_record()
            } else {
                error
            }
        })?;
        Ok(key)
    }

    fn secret(&self) -> io::Result<Digest> {
        match self.read_secret() {
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                ) =>
            {
                let key = random_bytes()?;
                self.atomic_write(&self.key_dir.join(SECRET_FILE), &[&key])?;
                Ok(key)
            }
            result => result,
        }
    }

    fn atomic_write(&self, destination: &Path, parts: &[&[u8]]) -> io::Result<()> {
        let directory = destination.parent().ok_or_else(invalid_record)?;
        let temporary = directory.join(format!(".{}.tmp", hex(&random_bytes::<16>()?)));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        let result = (|| {
            for part in parts {
                file.write_all(part)?;
            }
            file.sync_all()?;
            fs::rename(&temporary, destination)?;
            File::open(directory)?.sync_all()
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    fn prune(&self) -> io::Result<()> {
        let mut entries = Vec::new();
        let mut total = 0_u64;
        for entry in fs::read_dir(&self.path)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "tmp") {
                // The fill lock excludes other publishers, so these are abandoned writes.
                let _ = fs::remove_file(path);
            } else if path.extension().is_some_and(|ext| ext == "cwasm")
                && let Ok(metadata) = fs::symlink_metadata(&path)
                && metadata.is_file()
            {
                total = total.saturating_add(metadata.len());
                entries.push((metadata.modified().ok(), metadata.len(), path));
            }
        }
        entries.sort_unstable();
        let mut count = entries.len();
        for (_, size, path) in entries {
            if count <= MAX_CACHE_ENTRIES && total <= MAX_CACHE_BYTES {
                break;
            }
            fs::remove_file(path)?;
            count -= 1;
            total = total.saturating_sub(size);
        }
        Ok(())
    }
}

fn is_project_directory(path: &Path) -> bool {
    // Other users can put a .git entry in a shared sticky directory, such as /tmp.
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.mode() & 0o022 == 0)
        && path.join(".git").exists()
}

type Record<'a> = (&'a [u8], &'a [u8], &'a [u8], &'a Digest);

fn decode_record(bytes: &[u8]) -> Option<Record<'_>> {
    let (header, bytes) = bytes.split_at_checked(HEADER_LEN)?;
    if &header[..8] != MAGIC || header[8..10] != FORMAT.to_be_bytes() {
        return None;
    }
    let metadata = u32::from_be_bytes(header[10..14].try_into().ok()?) as usize;
    let payload = u64::from_be_bytes(header[14..22].try_into().ok()?);
    if metadata > MAX_METADATA || payload > MAX_PAYLOAD as u64 {
        return None;
    }
    let (metadata, bytes) = bytes.split_at_checked(metadata)?;
    let (payload, tag) = bytes.split_at_checked(payload as usize)?;
    Some((header, metadata, payload, tag.try_into().ok()?))
}

fn authentic(tag: &Digest, expected: &Digest) -> bool {
    tag.iter()
        .zip(expected)
        .fold(0, |difference, (left, right)| difference | (left ^ right))
        == 0
}

fn bounded_file_size(file: &File, max: usize) -> io::Result<usize> {
    let len = file.metadata()?.len();
    if len > max as u64 {
        return Err(invalid_record());
    }
    Ok(len as usize)
}

fn open_private(path: &Path, uid: u32) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    verify_private_file(&file, uid)?;
    Ok(file)
}

fn verify_private_file(file: &File, uid: u32) -> io::Result<()> {
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != uid
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return Err(invalid_record());
    }
    Ok(())
}

fn prepare_private_directory(path: &Path, uid: u32) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(invalid_record());
    }
    let mut ancestor = PathBuf::new();
    for component in path.components() {
        if !matches!(component, Component::RootDir | Component::Normal(_)) {
            return Err(invalid_record());
        }
        ancestor.push(component);
        let metadata = match fs::symlink_metadata(&ancestor) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match DirBuilder::new().mode(0o700).create(&ancestor) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
                fs::symlink_metadata(&ancestor)?
            }
            result => result?,
        };
        let owner = metadata.uid();
        let mode = metadata.mode();
        let safe_parent = mode & 0o022 == 0 || (owner == 0 && mode & libc::S_ISVTX != 0);
        if !metadata.is_dir()
            || !trusted_owner(owner, uid)
            || !safe_parent
            || (ancestor == path && (owner != uid || mode & 0o077 != 0))
        {
            return Err(invalid_record());
        }
    }
    Ok(())
}

fn trusted_owner(owner: u32, uid: u32) -> bool {
    owner == 0 || owner == uid
}

fn invalid_record() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid native Wasm cache entry",
    )
}

fn random_bytes<const SIZE: usize>() -> io::Result<[u8; SIZE]> {
    let mut bytes = [0; SIZE];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(text, "{byte:02x}").expect("writing to a String cannot fail");
    }
    text
}

#[cfg(test)]
mod tests;
