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
    record_failure(FailureRecord {
        session_file: s,
        session_id: "sid",
        file: "d.pdf",
        version: v,
        settings: S,
        total: Some(3),
        outcomes: out,
        message: m,
    })
    .unwrap()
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
