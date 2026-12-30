//! utils/zip.ts。
//!
//! TS: `packages/coding-agent/src/utils/zip.ts`（72 行）。
//!
//! 经典 ZIP（`docs/wiki/reference/spec/ca-cli.md` §2.21.15 / §8.2 第 14 条）：
//!
//! - local header 30 字节：`0x04034b50`、version 20、flags `0x0800`（UTF-8）、method 8
//!   （deflate）、DOS time/day、CRC32、压缩长度、原始长度、name 长度；
//! - central header 46 字节：`0x02014b50`、version made by 20、version needed 20、flags、
//!   method、time/day、CRC32、长度、name 长度、offset（写在 42）；
//! - EOCD 22 字节：`0x06054b50`、条目数（8、10 两处）、central 目录长度（12）、offset（16）。
//!
//! `deflateRawSync` → `flate2` 的 raw deflate（默认压缩级别 6，与 Node 相同）；
//! `zlib.crc32` → `crc32fast`（字节一致）。
//!
//! DOS 时间取**本地时间**：`time = (h<<11)|(m<<5)|(s>>1)`，
//! `day = ((max(1980,year)-1980)<<9)|((month+1)<<5)|date`（`chrono::Local`）。
//!
//! 已知差异：`zlib` 与 `flate2`（miniz_oxide）在相同 level 下的匹配搜索不同，压缩后的
//! **字节**可能不同，但解压结果一致；CRC 与头字段逐字节一致。
//!
//! ## 使用方与写盘边界
//!
//! 仓库内调用方只有 `kiana-resources::bug_report::write_bug_report_archive`（以及
//! `tests/zip.rs`）：把若干内存中的文本条目打成一个 bug report 归档。归档先在内存中完整
//! 组装，再一次性 `std::fs::write`：
//!
//! - 不创建父目录；父目录不存在时返回 `io::ErrorKind::NotFound`（测试断言）；
//! - 目标已存在时被创建/截断覆盖，不是追加或合并；
//! - deflate 失败发生在写盘之前，因此不会留下半成品；写盘本身失败时目标文件可能已被截断。
//!
//! ## 宽度截断（调用方需知的上限）
//!
//! 头字段是固定的 16/32 位宽，代码用 `as u16` / `as u32` 转换长度与偏移，**不做范围
//! 检查**：条目名超过 65535 字节、单条长度或整包偏移超过 4 GiB 时字段会被静默截断，
//! 生成的 ZIP 无法解压。本函数不做任何上限检查，复用到可能超限的场景时需由调用方限制。
//!
//! 条目名一律按 UTF-8 字节写入并置 flag `0x0800`；不生成目录条目（`dir/` 形式的名字要
//! 调用方自己作为普通条目传入），extra field / 注释 / 外部属性的长度字段保持 0。
//!
//! 时间戳：每次调用只取**一次** `Local::now()`，同一归档内所有条目共用同一个 DOS 时间。

use std::collections::HashMap;
use std::io;
use std::io::Read as _;
use std::path::Path;

use chrono::{Datelike, Local, Timelike};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use thiserror::Error;

use crate::atomic_file::{AtomicWriteMode, write_atomic};

/// 一个 ZIP 条目（TS `interface ZipEntry { name: string; data: string | Uint8Array }`）。
///
/// 条目顺序即写入归档的顺序；不做路径规范化或去重。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    /// 归档内的相对路径（可含 `/`），按 UTF-8 字节直接写入；长度必须 < 65536 字节，
    /// 否则 u16 长度字段会截断。
    pub name: String,
    /// 原始（未压缩）内容；写入时做 raw deflate 并计算 CRC32。
    pub data: Vec<u8>,
}

/// TS: `dosDateTime(date)`。
///
/// 返回 `(time, day)` 两个 DOS 位域。`time` 的秒只保留偶数（`second >> 1` 丢弃最低位，
/// DOS 精度 2 秒）；`day` 的年份下限是 1980。TS 公式里的 `month + 1` 是因为 JS
/// `getMonth()` 从 0 开始，而 `chrono` 的 `Datelike::month()` 已从 1 开始，所以这里直接使用。
fn dos_date_time(date: &chrono::DateTime<Local>) -> (u16, u16) {
    let time = ((date.hour() << 11) | (date.minute() << 5) | (date.second() >> 1)) as u16;
    let year = date.year().max(1980);
    let day = (((year - 1980) << 9) | ((date.month() as i32) << 5) | date.day() as i32) as u16;
    (time, day)
}

/// raw deflate（不带 zlib/gzip 头），对应 TS 的 `zlib.deflateRawSync`。
fn deflate_raw(data: &[u8]) -> io::Result<Vec<u8>> {
    use std::io::Write as _;
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data)?;
    encoder.finish()
}

fn write_u16(buffer: &mut [u8], offset: usize, value: u16) {
    buffer[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn write_u32(buffer: &mut [u8], offset: usize, value: u32) {
    buffer[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// Creates a small classic ZIP archive in memory.
pub fn create_zip_archive(entries: &[ZipEntry]) -> io::Result<Vec<u8>> {
    let mut files: Vec<u8> = Vec::new();
    let mut directory: Vec<u8> = Vec::new();
    let (time, day) = dos_date_time(&Local::now());
    let mut offset: u32 = 0;

    // 两段缓冲区：`files` 是 local header + 数据区，`directory` 是 central directory，
    // 最后与 EOCD 拼接。`offset` 始终等于下一条 local header 在 `files` 中的起点。
    for entry in entries {
        let name = entry.name.as_bytes();
        let data = &entry.data;
        let compressed = deflate_raw(data)?;
        let checksum = crc32fast::hash(data);

        // local header（30 字节）：version needed=20、UTF-8 flag=0x0800、method=8（deflate）；
        // extra field 长度（offset 28）保持 0。
        let mut local = [0u8; 30];
        write_u32(&mut local, 0, 0x0403_4b50);
        write_u16(&mut local, 4, 20);
        write_u16(&mut local, 6, 0x0800);
        write_u16(&mut local, 8, 8);
        write_u16(&mut local, 10, time);
        write_u16(&mut local, 12, day);
        write_u32(&mut local, 14, checksum);
        write_u32(&mut local, 18, compressed.len() as u32);
        write_u32(&mut local, 22, data.len() as u32);
        write_u16(&mut local, 26, name.len() as u16);

        // central header（46 字节）：version made by 与 version needed 都是 20；offset 42 处
        // 写入该条目 local header 的起始偏移，extra/comment/属性字段保持 0。
        let mut central = [0u8; 46];
        write_u32(&mut central, 0, 0x0201_4b50);
        write_u16(&mut central, 4, 20);
        write_u16(&mut central, 6, 20);
        write_u16(&mut central, 8, 0x0800);
        write_u16(&mut central, 10, 8);
        write_u16(&mut central, 12, time);
        write_u16(&mut central, 14, day);
        write_u32(&mut central, 16, checksum);
        write_u32(&mut central, 20, compressed.len() as u32);
        write_u32(&mut central, 24, data.len() as u32);
        write_u16(&mut central, 28, name.len() as u16);
        write_u32(&mut central, 42, offset);

        files.extend_from_slice(&local);
        files.extend_from_slice(name);
        files.extend_from_slice(&compressed);

        directory.extend_from_slice(&central);
        directory.extend_from_slice(name);

        offset += (local.len() + name.len() + compressed.len()) as u32;
    }

    // EOCD（22 字节）：磁盘号（4/6）与注释长度（20）保持 0；条目数在 8 与 10 两处都写，
    // 单盘归档下两者相同。
    let mut end = [0u8; 22];
    write_u32(&mut end, 0, 0x0605_4b50);
    write_u16(&mut end, 8, entries.len() as u16);
    write_u16(&mut end, 10, entries.len() as u16);
    write_u32(&mut end, 12, directory.len() as u32);
    write_u32(&mut end, 16, offset);

    let mut archive = files;
    archive.extend_from_slice(&directory);
    archive.extend_from_slice(&end);
    Ok(archive)
}

/// TS: `writeZipArchive(filePath, entries)` —— 创建 bug report 使用的小型经典 ZIP 归档。
///
/// 先在内存组装完整归档，再用 [`write_atomic`] 原子替换目标文件（保留已有权限，新文件
/// `0644`；拒绝符号链接目标/父目录并 fsync），**不创建父目录**。
/// 空 `entries` 也会写出一个只有 EOCD 的 22 字节归档（测试断言）。
/// 错误：deflate 编码错误与文件 I/O 错误都原样以 `io::Error` 返回，没有额外包装（错误文本
/// 可能包含同目录临时文件路径）。
pub fn write_zip_archive(path: &Path, entries: &[ZipEntry]) -> io::Result<()> {
    let archive = create_zip_archive(entries)?;
    write_atomic(path, &archive, AtomicWriteMode::ProjectShared)
}

// ===========================================================================
// 只读解包（Office 文档用）
// ===========================================================================

/// 读取 ZIP 的上限，防止压缩炸弹与超大目录。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZipReadLimits {
    /// 最多允许多少个条目。
    pub max_entries: usize,
    /// 单个条目解压后的最大字节数。
    pub max_entry_bytes: usize,
    /// 所有条目解压后的总字节数上限。
    pub max_total_bytes: usize,
}

impl Default for ZipReadLimits {
    fn default() -> Self {
        Self {
            max_entries: 4096,
            max_entry_bytes: 32 * 1024 * 1024,
            max_total_bytes: 128 * 1024 * 1024,
        }
    }
}

/// 只读解包时的错误。所有切片都先做边界检查，不 panic。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ZipReadError {
    #[error("ZIP 太短：找不到中央目录结尾记录")]
    MissingEndOfCentralDirectory,
    #[error("ZIP 结构损坏：{0}")]
    Corrupt(String),
    #[error("不支持 ZIP64")]
    UnsupportedZip64,
    #[error("不支持多卷 ZIP")]
    MultiDisk,
    #[error("ZIP 条目已加密：{0}")]
    Encrypted(String),
    #[error("ZIP 条目数 {0} 超过上限")]
    TooManyEntries(usize),
    #[error("ZIP 条目 {name} 解压后 {size} 字节超过上限")]
    EntryTooLarge { name: String, size: usize },
    #[error("ZIP 解压总量超过上限")]
    TotalTooLarge,
    #[error("ZIP 条目 {name} 使用不支持的压缩方法 {method}")]
    UnsupportedMethod { name: String, method: u16 },
    #[error("ZIP 条目 {name} CRC 校验失败：期望 {expected:#010x}，实际 {actual:#010x}")]
    CrcMismatch {
        name: String,
        expected: u32,
        actual: u32,
    },
    #[error("ZIP 条目名重复：{0}")]
    DuplicateName(String),
    #[error("ZIP 条目名不是合法 UTF-8")]
    InvalidName,
    #[error("ZIP 解压失败：{0}")]
    Inflate(String),
}

fn zip_u16(bytes: &[u8], offset: usize) -> Result<u16, ZipReadError> {
    bytes
        .get(offset..offset + 2)
        .map(|raw| u16::from_le_bytes([raw[0], raw[1]]))
        .ok_or_else(|| ZipReadError::Corrupt(format!("读取 u16 越界（偏移 {offset}）")))
}

fn zip_u32(bytes: &[u8], offset: usize) -> Result<u32, ZipReadError> {
    bytes
        .get(offset..offset + 4)
        .map(|raw| u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
        .ok_or_else(|| ZipReadError::Corrupt(format!("读取 u32 越界（偏移 {offset}）")))
}

/// 从文件尾部往回找 EOCD（`0x06054b50`）；末尾允许有最多 65535 字节注释。
fn find_eocd(bytes: &[u8]) -> Result<usize, ZipReadError> {
    if bytes.len() < 22 {
        return Err(ZipReadError::MissingEndOfCentralDirectory);
    }
    let lowest = bytes.len().saturating_sub(22 + 65535);
    for offset in (lowest..=bytes.len() - 22).rev() {
        if bytes[offset..offset + 4] == [0x50, 0x4b, 0x05, 0x06] {
            let comment_len = zip_u16(bytes, offset + 20)? as usize;
            if offset + 22 + comment_len == bytes.len() {
                return Ok(offset);
            }
        }
    }
    Err(ZipReadError::MissingEndOfCentralDirectory)
}

struct ZipCentralEntry {
    name: String,
    flags: u16,
    method: u16,
    crc: u32,
    compressed_size: usize,
    uncompressed_size: usize,
    local_offset: usize,
}

fn parse_central_entry(
    bytes: &[u8],
    cursor: usize,
    cd_end: usize,
) -> Result<(ZipCentralEntry, usize), ZipReadError> {
    if cursor + 46 > cd_end {
        return Err(ZipReadError::Corrupt(format!(
            "中央目录条目越界（偏移 {cursor}）"
        )));
    }
    if zip_u32(bytes, cursor)? != 0x0201_4b50 {
        return Err(ZipReadError::Corrupt(format!(
            "中央目录签名不对（偏移 {cursor}）"
        )));
    }
    let flags = zip_u16(bytes, cursor + 8)?;
    let method = zip_u16(bytes, cursor + 10)?;
    let crc = zip_u32(bytes, cursor + 16)?;
    let compressed_size = zip_u32(bytes, cursor + 20)? as usize;
    let uncompressed_size = zip_u32(bytes, cursor + 24)? as usize;
    let name_len = zip_u16(bytes, cursor + 28)? as usize;
    let extra_len = zip_u16(bytes, cursor + 30)? as usize;
    let comment_len = zip_u16(bytes, cursor + 32)? as usize;
    let local_offset = zip_u32(bytes, cursor + 42)? as usize;
    let name_start = cursor + 46;
    let name_end = name_start + name_len;
    if name_end > cd_end {
        return Err(ZipReadError::Corrupt("中央目录条目名越界".to_string()));
    }
    let name = std::str::from_utf8(&bytes[name_start..name_end])
        .map_err(|_| ZipReadError::InvalidName)?
        .to_string();
    let next = name_end + extra_len + comment_len;
    if next > cd_end {
        return Err(ZipReadError::Corrupt("中央目录条目尾部越界".to_string()));
    }
    Ok((
        ZipCentralEntry {
            name,
            flags,
            method,
            crc,
            compressed_size,
            uncompressed_size,
            local_offset,
        },
        next,
    ))
}

fn decode_zip_entry(
    bytes: &[u8],
    entry: &ZipCentralEntry,
    limits: &ZipReadLimits,
) -> Result<Vec<u8>, ZipReadError> {
    if entry.flags & 0x0001 != 0 {
        return Err(ZipReadError::Encrypted(entry.name.clone()));
    }
    if entry.uncompressed_size > limits.max_entry_bytes {
        return Err(ZipReadError::EntryTooLarge {
            name: entry.name.clone(),
            size: entry.uncompressed_size,
        });
    }
    let local = entry.local_offset;
    if local + 30 > bytes.len() || zip_u32(bytes, local)? != 0x0403_4b50 {
        return Err(ZipReadError::Corrupt(format!(
            "local header 损坏：{}",
            entry.name
        )));
    }
    let name_len = zip_u16(bytes, local + 26)? as usize;
    let extra_len = zip_u16(bytes, local + 28)? as usize;
    let data_start = local + 30 + name_len + extra_len;
    let data_end = data_start + entry.compressed_size;
    let raw = bytes
        .get(data_start..data_end)
        .ok_or_else(|| ZipReadError::Corrupt(format!("压缩数据越界：{}", entry.name)))?;
    let data = match entry.method {
        0 => raw.to_vec(),
        8 => {
            let mut decoder = DeflateDecoder::new(raw).take(limits.max_entry_bytes as u64 + 1);
            let mut data = Vec::new();
            decoder
                .read_to_end(&mut data)
                .map_err(|error| ZipReadError::Inflate(error.to_string()))?;
            if data.len() > limits.max_entry_bytes {
                return Err(ZipReadError::EntryTooLarge {
                    name: entry.name.clone(),
                    size: data.len(),
                });
            }
            data
        }
        method => {
            return Err(ZipReadError::UnsupportedMethod {
                name: entry.name.clone(),
                method,
            });
        }
    };
    if data.len() != entry.uncompressed_size {
        return Err(ZipReadError::Corrupt(format!(
            "{} 解压长度与声明不符",
            entry.name
        )));
    }
    let actual = crc32fast::hash(&data);
    if actual != entry.crc {
        return Err(ZipReadError::CrcMismatch {
            name: entry.name.clone(),
            expected: entry.crc,
            actual,
        });
    }
    Ok(data)
}

/// 只读解析经典 ZIP（stored / deflate），返回 条目名 → 原始字节。
///
/// 长度以 central directory 为准（data descriptor 的 flag bit 3 也能读）；校验 CRC32；
/// ZIP64、加密、未知压缩方法都返回明确错误，不 panic。
pub fn read_zip_entries(
    bytes: &[u8],
    limits: &ZipReadLimits,
) -> Result<HashMap<String, Vec<u8>>, ZipReadError> {
    let eocd = find_eocd(bytes)?;
    let disk = zip_u16(bytes, eocd + 4)?;
    let cd_disk = zip_u16(bytes, eocd + 6)?;
    let entry_count = zip_u16(bytes, eocd + 10)? as usize;
    let cd_size = zip_u32(bytes, eocd + 12)? as usize;
    let cd_offset = zip_u32(bytes, eocd + 16)? as usize;
    if disk != 0 || cd_disk != 0 {
        return Err(ZipReadError::MultiDisk);
    }
    if entry_count == 0xFFFF || cd_offset == 0xFFFF_FFFF || cd_size == 0xFFFF_FFFF {
        return Err(ZipReadError::UnsupportedZip64);
    }
    if entry_count > limits.max_entries {
        return Err(ZipReadError::TooManyEntries(entry_count));
    }
    let cd_end = cd_offset
        .checked_add(cd_size)
        .ok_or_else(|| ZipReadError::Corrupt("中央目录偏移溢出".to_string()))?;
    if cd_end > bytes.len() {
        return Err(ZipReadError::Corrupt("中央目录超出文件范围".to_string()));
    }
    let mut cursor = cd_offset;
    let mut total = 0usize;
    let mut entries = HashMap::new();
    for _ in 0..entry_count {
        let (entry, next) = parse_central_entry(bytes, cursor, cd_end)?;
        cursor = next;
        if entry.uncompressed_size == 0xFFFF_FFFF || entry.compressed_size == 0xFFFF_FFFF {
            return Err(ZipReadError::UnsupportedZip64);
        }
        total = total.saturating_add(entry.uncompressed_size);
        if total > limits.max_total_bytes {
            return Err(ZipReadError::TotalTooLarge);
        }
        let data = decode_zip_entry(bytes, &entry, limits)?;
        if entries.insert(entry.name.clone(), data).is_some() {
            return Err(ZipReadError::DuplicateName(entry.name));
        }
    }
    if cursor != cd_end {
        return Err(ZipReadError::Corrupt("中央目录长度与声明不符".to_string()));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as _;

    #[test]
    fn dos_date_time_matches_js_formulas() {
        let date = Local.with_ymd_and_hms(2024, 3, 9, 14, 25, 37).unwrap();
        let (time, day) = dos_date_time(&date);
        assert_eq!(time, (14 << 11) | (25 << 5) | (37 >> 1));
        assert_eq!(day, ((2024 - 1980) << 9) | (3 << 5) | 9);

        // 1980 之前的年份被夹到 1980。
        let date = Local.with_ymd_and_hms(1970, 1, 1, 0, 0, 0).unwrap();
        let (_, day) = dos_date_time(&date);
        assert_eq!(day, (1 << 5) | 1);
    }
}
