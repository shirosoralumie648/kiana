//! 会话级 PDF 资料记录：记下渲染过的页、片段编号、失败页和文件换版。
//!
//! 记录写在会话文件同目录的 `<会话文件名>.pdf-reads.jsonl`，不修改会话 JSONL 或原 PDF。
//! 每行一条由 `kiana-json` 写出的 JSON；同一文件版本重复读取会合并页记录，片段编号
//! `p{页码}-{序号}` 保持稳定。文件版本变化时旧记录标 `stale` 保留，不套到新页面上。

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::digest::fingerprint_file;
pub(crate) use super::pdf_outcome::{PdfPageOutcome, PdfReadFailure, PdfReadOutcome};
use crate::pdf::PdfReadSettings;

const RECORD_VERSION: u32 = 1;
const MAX_FRAGMENTS_PER_PAGE: usize = 200;
const MAX_FRAGMENT_CHARS: usize = 240;

/// 文件版本指纹：内容哈希、大小、修改时间与页数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct PdfVersion {
    pub hash: String,
    pub size: u64,
    pub mtime_ms: i64,
    pub pages: usize,
}

impl PdfVersion {
    fn same_file(&self, other: &Self) -> bool {
        self.hash == other.hash && self.size == other.size && self.mtime_ms == other.mtime_ms
    }

    fn key(&self) -> String {
        format!("{}:{}:{}", self.hash, self.size, self.mtime_ms)
    }
}

/// 读取时的 PDF 页数设置。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct PdfRecordSettings {
    pub max_pages: usize,
    pub inline_pages: usize,
}

impl From<PdfReadSettings> for PdfRecordSettings {
    fn from(settings: PdfReadSettings) -> Self {
        Self {
            max_pages: settings.max_pages,
            inline_pages: settings.inline_pages,
        }
    }
}

/// 页内可回溯的文字片段；`loc` 预留给后续的高亮位置/坐标。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct PdfFragment {
    pub id: String,
    pub page: usize,
    pub kind: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loc: Option<Value>,
}

/// 单页记录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct PdfPageRecord {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fragments: Vec<PdfFragment>,
}

/// sidecar 中的一条 JSON 记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PdfFileRecord {
    #[serde(default = "record_version", rename = "v")]
    pub v: u32,
    #[serde(default = "record_kind", rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub version: PdfVersion,
    #[serde(default)]
    pub settings: PdfRecordSettings,
    #[serde(default)]
    pub pages: BTreeMap<usize, PdfPageRecord>,
    #[serde(default)]
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub recorded_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleared_at: Option<u64>,
}

fn record_version() -> u32 {
    RECORD_VERSION
}

fn record_kind() -> String {
    "read".into()
}

/// 读取前从 sidecar 查到的已有记录。
#[derive(Debug, Clone)]
pub(crate) struct PreparedRead {
    pub version: PdfVersion,
    pub existing: Option<PdfFileRecord>,
    pub stale_previous: bool,
}

/// 会话文件对应的资料记录路径（`abc.jsonl` → `abc.pdf-reads.jsonl`）。
pub(crate) fn sidecar_path(session_file: &Path) -> PathBuf {
    session_file.with_extension("pdf-reads.jsonl")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

/// 计算当前文件版本；`pages` 留到记录读取结果时再补。
pub(crate) fn file_version(path: &Path) -> std::io::Result<PdfVersion> {
    let digest = fingerprint_file(path)?;
    let metadata = std::fs::metadata(path)?;
    let mtime_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_millis() as i64);
    Ok(PdfVersion {
        hash: format!("{:016x}", digest.hash),
        size: metadata.len(),
        mtime_ms,
        pages: 0,
    })
}

fn with_lock<T>(sidecar: &Path, action: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
    let lock_path = PathBuf::from(format!("{}.lock", sidecar.display()));
    let _lock =
        kiana_core::file_lock::FileLock::acquire_with_timeout(&lock_path, Duration::from_secs(5))?;
    action()
}

fn open_sidecar(path: &Path, append: bool) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true);
    if append {
        options.append(true);
    } else {
        options.truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

fn load_records(path: &Path) -> std::io::Result<Vec<PdfFileRecord>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut records = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let parsed = kiana_json::parse_native(line)
            .map_err(|error| error.to_string())
            .and_then(|value| {
                serde_json::from_value::<PdfFileRecord>(value).map_err(|error| error.to_string())
            });
        match parsed {
            Ok(record) => records.push(record),
            Err(error) => kiana_core::tracing::warn!(
                target: "pdf_records",
                "skipping unreadable PDF record line: {error}"
            ),
        }
    }
    Ok(records)
}

fn write_records(file: &mut std::fs::File, records: &[PdfFileRecord]) -> std::io::Result<()> {
    for record in records {
        let value = serde_json::to_value(record)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        file.write_all(kiana_json::stringify(&value).as_bytes())?;
        file.write_all(b"\n")?;
    }
    file.flush()?;
    file.sync_data()
}

fn append_records(path: &Path, records: &[PdfFileRecord]) -> std::io::Result<()> {
    let mut file = open_sidecar(path, true)?;
    write_records(&mut file, records)
}

fn latest_for(
    records: &[PdfFileRecord],
    file: &str,
    version: &PdfVersion,
) -> Option<PdfFileRecord> {
    records
        .iter()
        .rev()
        .find(|record| record.file == file && !record.stale && record.version.same_file(version))
        .cloned()
}

/// 把同文件其他非 stale 版本的记录各生成一条 stale 事件，旧记录保留不删。
fn stale_events(
    records: &[PdfFileRecord],
    file: &str,
    keep: Option<&PdfVersion>,
    now: u64,
) -> Vec<PdfFileRecord> {
    let Some(keep_key) = keep.map(PdfVersion::key) else {
        return Vec::new();
    };
    let already_stale: BTreeSet<String> = records
        .iter()
        .filter(|record| record.file == file && record.stale)
        .map(|record| record.version.key())
        .collect();
    let mut latest: BTreeMap<String, &PdfFileRecord> = BTreeMap::new();
    for record in records
        .iter()
        .filter(|record| record.file == file && !record.stale)
    {
        latest.insert(record.version.key(), record);
    }
    latest
        .into_values()
        .filter(|record| {
            record.version.key() != keep_key && !already_stale.contains(&record.version.key())
        })
        .map(|record| {
            let mut event = record.clone();
            event.kind = "stale".to_string();
            event.stale = true;
            event.stale_reason = Some("file_changed".to_string());
            event.recorded_at = now;
            event
        })
        .collect()
}

/// 读 PDF 前检查已有记录与文件版本，必要时把旧版本标 stale。
pub(crate) fn prepare_read(
    session_file: &Path,
    file: &str,
    path: &Path,
) -> std::io::Result<PreparedRead> {
    let version = file_version(path)?;
    let sidecar = sidecar_path(session_file);
    with_lock(&sidecar, || {
        let records = load_records(&sidecar)?;
        let existing = latest_for(&records, file, &version);
        let events = stale_events(&records, file, Some(&version), now_ms());
        let stale_previous = !events.is_empty()
            || (existing.is_none()
                && records
                    .iter()
                    .any(|record| record.file == file && record.stale));
        if !events.is_empty() {
            append_records(&sidecar, &events)?;
        }
        Ok(PreparedRead {
            version,
            existing,
            stale_previous,
        })
    })
}

fn new_record(
    session_id: &str,
    file: &str,
    version: &PdfVersion,
    settings: PdfRecordSettings,
    now: u64,
) -> PdfFileRecord {
    PdfFileRecord {
        v: RECORD_VERSION,
        kind: "read".to_string(),
        session_id: session_id.to_string(),
        file: file.to_string(),
        version: version.clone(),
        settings,
        pages: BTreeMap::new(),
        stale: false,
        stale_reason: None,
        error: None,
        recorded_at: now,
        cleared_at: None,
    }
}

fn same_content(left: &PdfFileRecord, right: &PdfFileRecord) -> bool {
    let mut left = left.clone();
    let mut right = right.clone();
    left.recorded_at = 0;
    right.recorded_at = 0;
    left.kind = String::new();
    right.kind = String::new();
    left == right
}

fn fragments_for_page(page: usize, text: &str) -> Vec<PdfFragment> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(MAX_FRAGMENTS_PER_PAGE)
        .enumerate()
        .map(|(index, line)| {
            let kind = if line.contains('\t') || line.contains("  ") {
                "table_row"
            } else {
                "text"
            };
            PdfFragment {
                id: format!("p{page}-{}", index + 1),
                page,
                kind: kind.to_string(),
                text: line.chars().take(MAX_FRAGMENT_CHARS).collect(),
                loc: None,
            }
        })
        .collect()
}

fn merge_page(pages: &mut BTreeMap<usize, PdfPageRecord>, outcome: &PdfPageOutcome) {
    let rendered = outcome.status == "rendered";
    if !rendered
        && pages
            .get(&outcome.page)
            .is_some_and(|page| page.status == "rendered")
    {
        return;
    }
    let record = if rendered {
        PdfPageRecord {
            status: "rendered".to_string(),
            mode: outcome.mode.map(str::to_string),
            digest: outcome.digest.clone(),
            truncated: outcome.truncated,
            reason: None,
            fragments: outcome
                .text
                .as_deref()
                .map(|text| fragments_for_page(outcome.page, text))
                .unwrap_or_default(),
        }
    } else {
        PdfPageRecord {
            status: outcome.status.to_string(),
            reason: outcome.reason.clone(),
            ..PdfPageRecord::default()
        }
    };
    pages.insert(outcome.page, record);
}

fn ensure_total_pages(pages: &mut BTreeMap<usize, PdfPageRecord>, total: usize) {
    for page in 1..=total {
        pages.entry(page).or_insert_with(|| PdfPageRecord {
            status: "not_selected".to_string(),
            ..PdfPageRecord::default()
        });
    }
}

/// 记录一次成功的 PDF 读取；重复读取同一版本且内容不变时不追加新行。
pub(crate) fn record_read(
    session_file: &Path,
    session_id: &str,
    file: &str,
    version: &PdfVersion,
    settings: PdfRecordSettings,
    total: usize,
    outcomes: &[PdfPageOutcome],
) -> std::io::Result<PdfFileRecord> {
    let sidecar = sidecar_path(session_file);
    with_lock(&sidecar, || {
        let records = load_records(&sidecar)?;
        let now = now_ms();
        let events = stale_events(&records, file, Some(version), now);
        let existing = latest_for(&records, file, version);
        let existed = existing.is_some();
        let mut record =
            existing.unwrap_or_else(|| new_record(session_id, file, version, settings, now));
        let previous = record.clone();
        record.v = RECORD_VERSION;
        record.kind = "read".to_string();
        record.session_id = session_id.to_string();
        record.file = file.to_string();
        record.version = version.clone();
        record.version.pages = total;
        record.settings = settings;
        record.stale = false;
        record.stale_reason = None;
        record.error = None;
        record.cleared_at = None;
        record.recorded_at = now;
        for outcome in outcomes {
            merge_page(&mut record.pages, outcome);
        }
        ensure_total_pages(&mut record.pages, total);
        if existed && events.is_empty() && same_content(&previous, &record) {
            return Ok(previous);
        }
        let mut batch = events;
        batch.push(record.clone());
        append_records(&sidecar, &batch)?;
        Ok(record)
    })
}

/// 记录一次失败的 PDF 读取，保留失败页原因与已有成功页。
pub(crate) fn record_failure(
    session_file: &Path,
    session_id: &str,
    file: &str,
    version: &PdfVersion,
    settings: PdfRecordSettings,
    total: Option<usize>,
    outcomes: &[PdfPageOutcome],
    message: &str,
) -> std::io::Result<PdfFileRecord> {
    let sidecar = sidecar_path(session_file);
    with_lock(&sidecar, || {
        let records = load_records(&sidecar)?;
        let now = now_ms();
        let events = stale_events(&records, file, Some(version), now);
        let existing = latest_for(&records, file, version);
        let existed = existing.is_some();
        let mut record =
            existing.unwrap_or_else(|| new_record(session_id, file, version, settings, now));
        let previous = record.clone();
        record.v = RECORD_VERSION;
        record.kind = "failure".to_string();
        record.session_id = session_id.to_string();
        record.file = file.to_string();
        record.version = version.clone();
        if let Some(total) = total {
            record.version.pages = total;
        }
        record.settings = settings;
        record.stale = false;
        record.stale_reason = None;
        record.error = Some(message.to_string());
        record.cleared_at = None;
        record.recorded_at = now;
        for outcome in outcomes {
            merge_page(&mut record.pages, outcome);
        }
        let total_pages = total.unwrap_or(record.version.pages);
        if total_pages > 0 {
            ensure_total_pages(&mut record.pages, total_pages);
        }
        if existed && events.is_empty() && same_content(&previous, &record) {
            return Ok(previous);
        }
        let mut batch = events;
        batch.push(record.clone());
        append_records(&sidecar, &batch)?;
        Ok(record)
    })
}

/// 清除会话的 PDF 资料记录：`file` 为 `Some` 时只清该文件，`None` 清空整个会话。
///
/// 只重写资料记录文件，不删除或修改原 PDF。
pub(crate) fn clear(session_file: &Path, file: Option<&Path>) -> std::io::Result<()> {
    let sidecar = sidecar_path(session_file);
    if !sidecar.exists() {
        return Ok(());
    }
    with_lock(&sidecar, || {
        let records = load_records(&sidecar)?;
        let target = file.map(|target| target.to_string_lossy().to_string());
        let kept: Vec<PdfFileRecord> = records
            .into_iter()
            .filter(|record| {
                target
                    .as_deref()
                    .is_some_and(|target| record.file != target)
            })
            .collect();
        let mut handle = open_sidecar(&sidecar, false)?;
        write_records(&mut handle, &kept)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const S: PdfRecordSettings = PdfRecordSettings {
        max_pages: 20,
        inline_pages: 10,
    };

    fn rendered(page: usize, text: &str) -> PdfPageOutcome {
        PdfPageOutcome::rendered(page, "text", false, Some(text.to_string()), None)
    }
    fn save_as(s: &Path, f: &str, v: &PdfVersion, n: usize, o: &[PdfPageOutcome]) -> PdfFileRecord {
        record_read(s, "sid", f, v, S, n, o).unwrap()
    }
    fn fail(s: &Path, v: &PdfVersion, out: &[PdfPageOutcome]) -> PdfFileRecord {
        let m = "render failed";
        record_failure(s, "sid", "d.pdf", v, S, Some(3), out, m).unwrap()
    }
    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let session = temp.path().join("s.jsonl");
        let pdf = temp.path().join("d.pdf");
        (temp, session, pdf)
    }
    #[test]
    fn records_fragments_and_reuses_same_version() {
        let (_temp, session, pdf) = setup();
        std::fs::write(&pdf, b"%PDF-1.4 v1").unwrap();
        let prepared = prepare_read(&session, "d.pdf", &pdf).unwrap();
        assert!(prepared.existing.is_none() && !prepared.stale_previous);
        let outcomes = vec![
            rendered(1, "标题\n重复行\n重复行\n列一\t列二"),
            PdfPageOutcome::skipped(3, "over_budget", "text budget exhausted"),
        ];
        let first = save_as(&session, "d.pdf", &prepared.version, 4, &outcomes);
        let frags = &first.pages[&1].fragments;
        let got: Vec<&str> = frags.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(got, ["p1-1", "p1-2", "p1-3", "p1-4"]);
        assert_eq!(frags[1].text, "重复行");
        assert_eq!(frags[2].text, "重复行");
        assert_eq!(frags[3].kind, "table_row");
        assert_eq!(first.pages[&2].status, "not_selected");
        assert_eq!(first.pages[&3].status, "over_budget");
        assert_eq!(first.version.pages, 4);
        let sidecar = sidecar_path(&session);
        let before = std::fs::read_to_string(&sidecar).unwrap();
        let again = prepare_read(&session, "d.pdf", &pdf).unwrap();
        assert!(again.existing.is_some());
        let second = save_as(&session, "d.pdf", &again.version, 4, &outcomes);
        assert_eq!(second, first);
        assert_eq!(std::fs::read_to_string(&sidecar).unwrap(), before);
    }
    #[test]
    fn changed_file_marks_old_record_stale_and_keeps_it() {
        let (_temp, session, pdf) = setup();
        std::fs::write(&pdf, b"%PDF-1.4 old").unwrap();
        let old = prepare_read(&session, "d.pdf", &pdf).unwrap();
        save_as(&session, "d.pdf", &old.version, 1, &[rendered(1, "旧页")]);
        std::fs::write(&pdf, b"%PDF-1.4 new content").unwrap();
        let prepared = prepare_read(&session, "d.pdf", &pdf).unwrap();
        assert!(prepared.stale_previous && prepared.existing.is_none());
        let sidecar = sidecar_path(&session);
        let old_kept = |r: &PdfFileRecord| r.stale && r.pages[&1].fragments[0].text == "旧页";
        let records = load_records(&sidecar).unwrap();
        assert!(records.iter().any(|r| old_kept(r) && r.kind == "stale"));
        let fresh = save_as(
            &session,
            "d.pdf",
            &prepared.version,
            1,
            &[rendered(1, "新页")],
        );
        assert_eq!(fresh.pages[&1].fragments[0].text, "新页");
        assert_eq!(fresh.pages[&1].fragments[0].id, "p1-1");
        let records = load_records(&sidecar).unwrap();
        assert_eq!(records.iter().filter(|r| r.stale).count(), 1);
        assert!(records.iter().any(old_kept));
        let again = prepare_read(&session, "d.pdf", &pdf).unwrap();
        assert!(again.existing.is_some() && !again.stale_previous);
    }
    #[test]
    fn failure_keeps_reason_and_rendered_pages() {
        let (_temp, session, pdf) = setup();
        std::fs::write(&pdf, b"%PDF-1.4").unwrap();
        let version = file_version(&pdf).unwrap();
        let outcomes = vec![
            PdfPageOutcome::rendered(1, "image", false, None, Some("abc".into())),
            PdfPageOutcome::skipped(2, "failed", "pdftoppm failed"),
        ];
        let record = fail(&session, &version, &outcomes);
        assert_eq!(record.kind, "failure");
        assert_eq!(record.error.as_deref(), Some("render failed"));
        assert_eq!(record.pages[&1].status, "rendered");
        assert_eq!(record.pages[&2].status, "failed");
        assert_eq!(record.pages[&2].reason.as_deref(), Some("pdftoppm failed"));
        assert_eq!(record.pages[&3].status, "not_selected");
    }
    #[test]
    fn clear_removes_records_without_touching_pdf() {
        let (temp, session, pdf_a) = setup();
        let pdf_b = temp.path().join("b.pdf");
        std::fs::write(&pdf_a, b"%PDF-1.4 a").unwrap();
        std::fs::write(&pdf_b, b"%PDF-1.4 b").unwrap();
        for path in [&pdf_a, &pdf_b] {
            let file = path.to_string_lossy().to_string();
            let prepared = prepare_read(&session, &file, path).unwrap();
            let out = [rendered(1, "page")];
            save_as(&session, &file, &prepared.version, 1, &out);
        }
        let before_a = std::fs::read(&pdf_a).unwrap();
        let sidecar = sidecar_path(&session);
        assert_eq!(load_records(&sidecar).unwrap().len(), 2);
        clear(&session, Some(&pdf_a)).unwrap();
        let remaining = load_records(&sidecar).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].file, pdf_b.to_string_lossy());
        clear(&session, None).unwrap();
        assert!(load_records(&sidecar).unwrap().is_empty());
        assert_eq!(std::fs::read(&pdf_a).unwrap(), before_a);
    }
    #[test]
    fn lock_serializes_concurrent_sidecar_writers() {
        let temp = tempfile::tempdir().unwrap();
        let sidecar = temp.path().join("s.pdf-reads.jsonl");
        let counter = temp.path().join("counter");
        std::fs::write(&counter, "0").unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let (sidecar, counter) = (sidecar.clone(), counter.clone());
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                with_lock(&sidecar, || {
                    let raw = std::fs::read_to_string(&counter)?;
                    let current: usize = raw.trim().parse().unwrap();
                    std::thread::sleep(Duration::from_millis(10));
                    std::fs::write(&counter, (current + 1).to_string())
                })
            }));
        }
        for handle in handles {
            handle.join().unwrap().unwrap();
        }
        assert_eq!(std::fs::read_to_string(&counter).unwrap(), "4");
    }
}
