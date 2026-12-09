//! Content-addressed storage for collapsed editor pastes.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

/// A disk cache with a session-local fallback if writing fails.
#[derive(Debug)]
pub struct PasteStore {
    root: PathBuf,
    memory: RefCell<HashMap<String, String>>,
    memory_only: Cell<bool>,
    warnings: Cell<usize>,
}

impl PasteStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let store = Self {
            root: root.into(),
            memory: RefCell::default(),
            memory_only: Cell::new(false),
            warnings: Cell::new(0),
        };
        if let Some(cutoff) = SystemTime::now().checked_sub(Duration::from_secs(86_400)) {
            let _ = store.cleanup(cutoff, is_temp_file);
        }
        store
    }

    pub fn warning_count(&self) -> usize {
        self.warnings.get()
    }

    /// Store exact UTF-8 bytes and return the 16-digit content key.
    pub fn store(&self, content: &str) -> String {
        let key = paste_key(content);
        if !self.memory_only.get() && self.write_paste(&key, content).is_err() {
            self.memory_only.set(true);
            self.warn();
        }
        if self.memory_only.get() {
            self.memory
                .borrow_mut()
                .entry(key.clone())
                .or_insert_with(|| content.to_owned());
        }
        key
    }

    /// Read a paste. Missing, invalid, or truncated files count as one warning per lookup.
    pub fn read(&self, key: &str) -> Option<String> {
        if let Some(content) = self.memory.borrow().get(key) {
            return Some(content.clone());
        }
        if self.root_is_symlink() {
            self.warn();
            return None;
        }
        let content = is_paste_key(key)
            .then(|| read_private_file(&self.root.join(format!("{key}.txt"))).ok())
            .flatten()
            .filter(|content| paste_key(content) == key);
        if content.is_none() {
            self.warn();
        }
        content
    }

    /// Delete expired regular paste files. Foreign files and symlinks are skipped.
    pub fn cleanup_old_pastes(&self, cutoff: SystemTime) -> io::Result<usize> {
        self.cleanup(cutoff, |name| {
            name.strip_suffix(".txt").is_some_and(is_paste_key)
        })
    }

    fn warn(&self) {
        self.warnings.set(self.warnings.get().saturating_add(1));
    }

    fn root_is_symlink(&self) -> bool {
        fs::symlink_metadata(&self.root).is_ok_and(|metadata| metadata.file_type().is_symlink())
    }

    fn write_paste(&self, key: &str, content: &str) -> io::Result<()> {
        if self.root_is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "paste cache root must not be a symlink",
            ));
        }
        fs::create_dir_all(&self.root)?;
        if self.root_is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "paste cache root must not be a symlink",
            ));
        }
        let path = self.root.join(format!("{key}.txt"));
        if read_private_file(&path)
            .as_deref()
            .is_ok_and(|existing| existing == content)
        {
            return Ok(());
        }

        static NEXT_NONCE: AtomicU64 = AtomicU64::new(0);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);

        let (temp_path, mut file) = loop {
            let nonce = NEXT_NONCE.fetch_add(1, Ordering::Relaxed);
            let temp_path = self
                .root
                .join(format!("{key}.txt.tmp.{}.{nonce}", std::process::id()));
            match options.open(&temp_path) {
                Ok(file) => break (temp_path, file),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        };
        let result = (|| {
            #[cfg(unix)]
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            file.write_all(content.as_bytes())?;
            file.sync_all()
        })();
        drop(file);
        let result = result.and_then(|()| fs::rename(&temp_path, path));
        if result.is_err() {
            let _ = fs::remove_file(temp_path);
        }
        result
    }

    fn cleanup(
        &self,
        cutoff: SystemTime,
        matches_name: impl Fn(&str) -> bool,
    ) -> io::Result<usize> {
        if fs::symlink_metadata(&self.root).is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return Ok(0);
        }
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        let mut removed = 0;
        for entry in entries {
            let entry = entry?;
            if !entry.file_name().to_str().is_some_and(&matches_name) {
                continue;
            }
            // DirEntry::metadata does not follow symlinks.
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if metadata.is_file() && metadata.modified()? < cutoff {
                match fs::remove_file(entry.path()) {
                    Ok(()) => removed += 1,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(removed)
    }
}

fn read_private_file(path: &Path) -> io::Result<String> {
    #[cfg(unix)]
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    #[cfg(not(unix))]
    let mut file = {
        if !fs::symlink_metadata(path)?.is_file() {
            return Err(io::Error::other("paste is not a regular file"));
        }
        fs::File::open(path)?
    };

    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("paste is not a regular file"));
    }
    #[cfg(unix)]
    if metadata.permissions().mode() & 0o777 != 0o600 {
        return Err(io::Error::other("paste file permissions are not 0600"));
    }
    let mut content = String::new();
    file.read_to_string(&mut content)?;
    Ok(content)
}

fn is_temp_file(name: &str) -> bool {
    let Some((key, suffix)) = name.split_once(".txt.tmp") else {
        return false;
    };
    is_paste_key(key)
        && (suffix.is_empty()
            || suffix
                .strip_prefix('.')
                .and_then(|suffix| suffix.split_once('.'))
                .is_some_and(|(pid, nonce)| {
                    !pid.is_empty()
                        && !nonce.is_empty()
                        && pid.bytes().chain(nonce.bytes()).all(|b| b.is_ascii_digit())
                }))
}

fn is_paste_key(key: &str) -> bool {
    key.len() == 16 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// RFC 6234 SHA-256, retaining the first two digest words for the filename.
fn paste_key(content: &str) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let (blocks, remainder) = content.as_bytes().as_chunks::<64>();
    let mut tail = [0; 128];
    let tail_len = if remainder.len() < 56 { 64 } else { 128 };
    tail[..remainder.len()].copy_from_slice(remainder);
    tail[remainder.len()] = 0x80;
    tail[tail_len - 8..tail_len]
        .copy_from_slice(&(content.len() as u64).wrapping_mul(8).to_be_bytes());

    let (tail_blocks, _) = tail[..tail_len].as_chunks::<64>();
    for block in blocks.iter().chain(tail_blocks) {
        let mut words = [0u32; 64];
        let (block_words, _) = block.as_chunks::<4>();
        for (word, bytes) in words.iter_mut().zip(block_words) {
            *word = u32::from_be_bytes(*bytes);
        }
        for i in 16..64 {
            let x = words[i - 15];
            let y = words[i - 2];
            words[i] = words[i - 16]
                .wrapping_add(x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3))
                .wrapping_add(words[i - 7])
                .wrapping_add(y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10));
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for (word, constant) in words.into_iter().zip(K) {
            let sum1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let sum0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let ch = (e & f) ^ (!e & g);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t1 = h
                .wrapping_add(sum1)
                .wrapping_add(ch)
                .wrapping_add(constant)
                .wrapping_add(word);
            let t2 = sum0.wrapping_add(maj);
            [a, b, c, d, e, f, g, h] = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
        }
        for (value, word) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *value = value.wrapping_add(word);
        }
    }
    format!("{:08x}{:08x}", state[0], state[1])
}
