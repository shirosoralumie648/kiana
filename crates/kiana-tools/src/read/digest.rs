use std::path::Path;

/// FNV-1a 64 位初始值。
pub(super) const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a 64 位乘数。
pub(super) const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// FNV-1a 64 位哈希：只用于同一进程内的快照比较，不用于密码学场景。
pub fn fingerprint_bytes(bytes: &[u8]) -> u64 {
    let mut hash = FNV_OFFSET_BASIS;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// 流式计算文件的 FNV-1a 哈希与行数，内存占用固定为 64 KiB。
pub(super) fn fingerprint_file(path: &Path) -> std::io::Result<FileDigest> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Read fingerprints require a regular file",
        ));
    }
    let mut reader = file.take(u64::MAX);
    let mut buffer = [0u8; 64 * 1024];
    let mut hash = FNV_OFFSET_BASIS;
    let mut line_count = 1u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        for byte in &buffer[..read] {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(FNV_PRIME);
            if *byte == b'\n' {
                line_count += 1;
            }
        }
    }
    Ok(FileDigest { hash, line_count })
}

/// 流式计算文件的指纹与行数，供“附上内容即算读过”的调用方使用。
pub fn fingerprint_file_digest(path: &Path) -> std::io::Result<(u64, u64)> {
    let digest = fingerprint_file(path)?;
    Ok((digest.hash, digest.line_count))
}

/// [`fingerprint_file`] 的结果。
pub(super) struct FileDigest {
    /// FNV-1a 64 位哈希。
    pub(super) hash: u64,
    /// 按 `\n` 计的行数（空文件为 1）。
    pub(super) line_count: u64,
}

/// 按 `\n` 计行（与 read 工具 `split('\n')` 的行数一致：空文件为 1 行）。
pub(super) fn count_lines(contents: &[u8]) -> u64 {
    contents.iter().filter(|byte| **byte == b'\n').count() as u64 + 1
}
