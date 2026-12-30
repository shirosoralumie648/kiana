//! 验收检查（`acceptance.rs`）测试。
//!
//! 覆盖 DoD：
//! - `tests_passed:<command>` 没有真实 bash receipt 时判 `UNVERIFIED`；
//! - 只有匹配到运行时打戳、哈希可复算的执行记录才可能通过；
//! - 输出没有测试摘要形状（例如只有 BUILD SUCCESS）判 `UNVERIFIED`；
//! - 失败摘要优先于通过摘要；
//! - 文件 exists/non-empty/json-valid/json-exact/csv-columns 用代码判定；
//! - 不可判定的 criterion 一律 `UNVERIFIED`，绝不静默通过。

use std::fs;

use kiana_session::acceptance::{
    AcceptanceContext, AcceptanceStatus, ExecutionRecord, classify_test_output, evaluate_acceptance,
};
use kiana_session::receipt::{ReceiptContext, ReceiptSigner};
use kiana_session::subagent::WorkEvidence;
use kiana_session::subagent::result::{FailureStage, ReceiptStatus, ToolReceipt};
use serde_json::json;

fn context<'a>(
    workdir: &std::path::Path,
    executions: &'a [ExecutionRecord],
) -> AcceptanceContext<'a> {
    AcceptanceContext::new(workdir.to_path_buf(), executions)
}

fn bash(command: &str, output: &str, status: ReceiptStatus, seq: u64) -> ExecutionRecord {
    signed_execution("bash", command, output, status, seq)
}

fn signed_execution(
    tool: &str,
    command: &str,
    output: &str,
    status: ReceiptStatus,
    seq: u64,
) -> ExecutionRecord {
    signed_execution_with_stage(tool, command, output, status, seq, None)
}

fn signed_execution_with_stage(
    tool: &str,
    command: &str,
    output: &str,
    status: ReceiptStatus,
    seq: u64,
    failure_stage: Option<FailureStage>,
) -> ExecutionRecord {
    let temp = tempfile::tempdir().expect("signing directory");
    let signer = ReceiptSigner::load_or_create(temp.path()).expect("signer");
    let context = ReceiptContext::for_session("parent", "child", temp.path());
    let mut record = ExecutionRecord::record(
        tool,
        json!({ "command": command }),
        output,
        status,
        seq,
        failure_stage,
    );
    record.sign(&signer, &context, &format!("call-{seq}"));
    record
}

fn failed_execution_detail(
    output: &str,
    status: ReceiptStatus,
    failure_stage: Option<FailureStage>,
) -> String {
    let temp = tempfile::tempdir().expect("temp");
    let executions = vec![signed_execution_with_stage(
        "bash",
        "cargo test",
        output,
        status,
        1,
        failure_stage,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Failed, "{report:?}");
    let leaf = &report.leaves[0];
    assert!(leaf.checked, "{leaf:?}");
    assert!(!leaf.holds, "{leaf:?}");
    leaf.detail.clone()
}

#[test]
fn tests_passed_accepts_powershell_executions() {
    let temp = tempfile::tempdir().expect("temp");
    let executions = vec![signed_execution(
        "powershell",
        "cargo test -p demo",
        "running 3 tests\ntest result: ok. 3 passed; 0 failed\n",
        ReceiptStatus::Succeeded,
        1,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test -p demo".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Passed, "{report:?}");
}

#[test]
fn tests_passed_without_any_recorded_execution_is_unverified() {
    let temp = tempfile::tempdir().expect("temp");
    let executions = Vec::new();
    let report = evaluate_acceptance(
        &["tests_passed:cargo test -p demo".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified);
    let leaf = &report.leaves[0];
    assert!(!leaf.checked);
    assert!(!leaf.holds);
    assert!(leaf.detail.contains("no matching recorded shell execution"));
    assert_eq!(report.unchecked.len(), 1);
}

#[test]
fn tests_passed_anchors_to_a_verified_successful_execution_with_a_pass_summary() {
    let temp = tempfile::tempdir().expect("temp");
    let executions = vec![bash(
        "cargo test -p demo",
        "running 3 tests\ntest result: ok. 3 passed; 0 failed\n",
        ReceiptStatus::Succeeded,
        1,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test -p demo".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Passed, "{report:?}");
    let leaf = &report.leaves[0];
    assert!(leaf.checked);
    assert!(leaf.holds);
}

#[test]
fn tampered_receipt_is_not_execution_evidence() {
    let temp = tempfile::tempdir().expect("temp");
    let mut execution = bash(
        "cargo test",
        "test result: ok. 1 passed\n",
        ReceiptStatus::Succeeded,
        1,
    );
    // 模拟持久化后被改写：output 变了，receipt 仍是旧哈希。
    execution.output.push_str("forged");
    assert!(!execution.verify());
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &[execution]),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified);
    assert!(!report.leaves[0].checked);
}

#[test]
fn mentioning_the_command_inside_echo_does_not_anchor_the_criterion() {
    let temp = tempfile::tempdir().expect("temp");
    let executions = vec![bash(
        "echo 'cargo test'",
        "cargo test\n",
        ReceiptStatus::Succeeded,
        1,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified);
}

#[test]
fn command_segment_match_works_for_chained_commands() {
    let temp = tempfile::tempdir().expect("temp");
    // 前置 `&&` 在记录为成功时可以归因：左侧成功才会执行右侧的测试命令。
    // `cd` 目标必须在 workdir 之内（auto-prefix 的形状），否则输出不可归因。
    let executions = vec![bash(
        &format!("cd {} && cargo test -p demo", temp.path().display()),
        "test result: ok. 2 passed\n",
        ReceiptStatus::Succeeded,
        4,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test -p demo".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Passed, "{report:?}");

    // 匹配段后面还有命令时，整条命令的 exit status 不属于测试命令，不能归因。
    let executions = vec![bash(
        &format!(
            "cd {} && cargo test -p demo && echo done",
            temp.path().display()
        ),
        "test result: ok. 2 passed\n",
        ReceiptStatus::Succeeded,
        5,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test -p demo".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");
}

#[test]
fn shell_comments_and_escaped_operators_are_not_execution_evidence() {
    let temp = tempfile::tempdir().expect("temp");
    // 注释里的 `; cargo test` 不执行任何东西，不能锚定 criterion。
    let executions = vec![bash(
        "echo 'test result: ok. 1 passed' # ; cargo test",
        "test result: ok. 1 passed\n",
        ReceiptStatus::Succeeded,
        1,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");

    // 转义的 `\;` 是 echo 的参数，不是分隔符。
    let executions = vec![bash(
        "echo hi \\; cargo test",
        "test result: ok. 1 passed\n",
        ReceiptStatus::Succeeded,
        2,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");

    // 换行是真实分隔符，最后一段确实是测试命令；但前面的 echo 不静默，输出仍不可归因。
    let executions = vec![bash(
        "echo hi\ncargo test",
        "test result: ok. 1 passed\n",
        ReceiptStatus::Succeeded,
        3,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");
}

#[test]
fn the_latest_unprovable_match_overrides_an_earlier_pass() {
    let temp = tempfile::tempdir().expect("temp");
    // 第一次真的跑过并通过；第二次文本命中但尾随了 `&& echo done`，状态不可归因。
    // 最新一次匹配是决定性的：必须判 UNVERIFIED，而不是沿用旧证据。
    let executions = vec![
        bash(
            "cargo test",
            "test result: ok. 1 passed\n",
            ReceiptStatus::Succeeded,
            1,
        ),
        bash(
            "cargo test && echo done",
            "test result: ok. 1 passed\n",
            ReceiptStatus::Succeeded,
            2,
        ),
    ];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");
    assert!(!report.leaves[0].checked);
}

#[test]
fn out_of_scope_cd_and_export_make_the_run_unprovable() {
    let temp = tempfile::tempdir().expect("temp");
    // 子代理可控目录（workdir 之外）里的 `cargo` 可以伪造摘要。
    let executions = vec![bash(
        "cd /tmp/fake && cargo test",
        "test result: ok. 1 passed\n",
        ReceiptStatus::Succeeded,
        1,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");

    // PATH 前缀让实际执行的可执行文件不可见。
    let executions = vec![bash(
        "export PATH=/tmp/fake:$PATH; cargo test",
        "test result: ok. 1 passed\n",
        ReceiptStatus::Succeeded,
        2,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");

    // `..` 走出 workdir。
    let executions = vec![bash(
        "cd .. && cargo test",
        "test result: ok. 1 passed\n",
        ReceiptStatus::Succeeded,
        3,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");

    // workdir 内的 auto-prefix `cd` 是静默、可归因的。
    let executions = vec![bash(
        &format!("cd {} && cargo test", temp.path().display()),
        "test result: ok. 1 passed\n",
        ReceiptStatus::Succeeded,
        4,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Passed, "{report:?}");

    // 相对子目录同样在范围内。
    let executions = vec![bash(
        "cd sub && cargo test",
        "test result: ok. 1 passed\n",
        ReceiptStatus::Succeeded,
        5,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Passed, "{report:?}");

    // 末段重定向把真正的摘要带走了。
    let executions = vec![bash(
        "cargo test > out.txt",
        "test result: ok. 1 passed\n",
        ReceiptStatus::Succeeded,
        6,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");
}

#[test]
fn failing_test_summary_fails_and_failure_wins_over_pass_text() {
    let temp = tempfile::tempdir().expect("temp");
    let executions = vec![bash(
        "cargo test",
        "test result: ok. 1 passed\n1 failed\ntest result: FAILED. 1 passed; 1 failed\n",
        ReceiptStatus::Succeeded,
        1,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Failed);
}

#[test]
fn build_success_banner_without_test_summary_is_unverified() {
    let temp = tempfile::tempdir().expect("temp");
    let executions = vec![bash(
        "cargo build",
        "Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.2s\n",
        ReceiptStatus::Succeeded,
        1,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo build".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified);
    assert!(!report.leaves[0].checked);
}

#[test]
fn failed_execution_record_is_a_checked_failure() {
    let temp = tempfile::tempdir().expect("temp");
    let executions = vec![bash(
        "cargo test",
        "test result: ok. 1 passed\n",
        ReceiptStatus::Failed,
        1,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Failed);
    assert!(report.leaves[0].checked);
}

#[test]
fn file_exists_non_empty_json_and_csv_are_checked_in_code() {
    let temp = tempfile::tempdir().expect("temp");
    fs::write(temp.path().join("data.json"), r#"{"ok": true}"#).expect("json");
    fs::write(temp.path().join("table.csv"), "\u{feff}id,name\n1,alice\n").expect("csv");
    fs::write(temp.path().join("empty.txt"), "").expect("empty");
    let executions = Vec::new();
    let report = evaluate_acceptance(
        &[
            "file:data.json exists".to_string(),
            "file:data.json non-empty".to_string(),
            "file:data.json json-valid".to_string(),
            "file:table.csv csv-columns:[\"id\", \"name\"]".to_string(),
            "file:table.csv csv-columns:[\"name\", \"id\"]".to_string(),
            "file:empty.txt non-empty".to_string(),
            "file:missing.txt exists".to_string(),
            "file_written:data.json".to_string(),
            "file_written:missing.txt".to_string(),
        ],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Failed);
    assert!(report.leaves[0].holds);
    assert!(report.leaves[1].holds);
    assert!(report.leaves[2].holds);
    assert!(report.leaves[3].holds);
    // csv-columns 是「包含」语义（顺序无关）：表头 `id,name` 包含 `["name", "id"]`。
    assert!(report.leaves[4].holds);
    assert!(report.leaves[5].checked);
    assert!(!report.leaves[5].holds);
    assert!(report.leaves[6].checked);
    assert!(!report.leaves[6].holds);
    assert!(report.leaves[7].checked);
    assert!(report.leaves[7].holds);
    assert!(report.leaves[8].checked);
    assert!(!report.leaves[8].holds);
}

#[test]
fn zero_byte_file_written_holds_and_directories_stay_unverified() {
    let temp = tempfile::tempdir().expect("temp");
    fs::write(temp.path().join("empty.txt"), "").expect("empty");
    fs::create_dir(temp.path().join("dir")).expect("dir");
    let executions = Vec::new();
    let report = evaluate_acceptance(
        &[
            "file_written:empty.txt".to_string(),
            "file:dir exists".to_string(),
            "file_written:dir".to_string(),
        ],
        &context(temp.path(), &executions),
    );
    // 零字节文件：存在 + 0 字节回读成功 → holds（与参照实现的 file_written 一致）。
    assert!(report.leaves[0].checked);
    assert!(report.leaves[0].holds, "{:?}", report.leaves[0]);
    // 目录不是普通文件：参照实现降级为 UNVERIFIED，而不是已执行的失败。
    assert!(!report.leaves[1].checked);
    assert!(!report.leaves[2].checked);
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");
}

#[test]
fn csv_columns_require_unique_names_and_accept_supersets() {
    let temp = tempfile::tempdir().expect("temp");
    fs::write(
        temp.path().join("users.csv"),
        "id,name,email\n1,a,b@example.com\n",
    )
    .expect("csv");
    fs::write(temp.path().join("dup.csv"), "id,id\n1,2\n").expect("dup");
    let executions = Vec::new();
    let context = context(temp.path(), &executions);
    let report = evaluate_acceptance(
        &[
            "file:users.csv csv-columns:[\"id\",\"name\"]".to_string(),
            "file:users.csv csv-columns:[\"name\",\"id\"]".to_string(),
            "file:users.csv csv-columns:[\"id\",\"missing\"]".to_string(),
            "file:dup.csv csv-columns:[\"id\"]".to_string(),
            // 重复/空的 criterion 列名不是可判定的检查，保持 UNVERIFIED。
            "file:users.csv csv-columns:[\"id\",\"id\"]".to_string(),
            "file:users.csv csv-columns:[]".to_string(),
        ],
        &context,
    );
    assert!(report.leaves[0].holds, "{:?}", report.leaves[0]);
    assert!(report.leaves[1].holds, "{:?}", report.leaves[1]);
    assert!(report.leaves[2].checked);
    assert!(!report.leaves[2].holds);
    assert!(report.leaves[3].checked);
    assert!(
        !report.leaves[3].holds,
        "duplicate header names cannot certify"
    );
    assert!(!report.leaves[4].checked);
    assert!(!report.leaves[5].checked);
}

#[test]
fn node_test_counters_decide_the_verdict() {
    let failing = concat!(
        "ok 1 - a\n",
        "not ok 2 - b\n",
        "# tests 2\n",
        "# suites 1\n",
        "# pass 1\n",
        "# fail 1\n",
        "# cancelled 0\n",
        "# skipped 0\n",
        "# todo 0\n"
    );
    assert_eq!(classify_test_output(failing), AcceptanceStatus::Failed);

    // 只有 TAP 测试点、没有完整 counters：不是完整摘要，保持 UNVERIFIED。
    assert_eq!(
        classify_test_output("ok 1 - a\nnot ok 2 - b\n"),
        AcceptanceStatus::Unverified
    );

    let passing = concat!(
        "ℹ tests 3\n",
        "ℹ suites 1\n",
        "ℹ pass 3\n",
        "ℹ fail 0\n",
        "ℹ cancelled 0\n",
        "ℹ skipped 0\n",
        "ℹ todo 0\n"
    );
    assert_eq!(classify_test_output(passing), AcceptanceStatus::Passed);

    // 计数不自洽的块不算证据。
    let inconsistent = concat!(
        "# tests 3\n",
        "# suites 1\n",
        "# pass 1\n",
        "# fail 0\n",
        "# cancelled 0\n",
        "# skipped 0\n",
        "# todo 0\n"
    );
    assert_eq!(
        classify_test_output(inconsistent),
        AcceptanceStatus::Unverified
    );
}

#[test]
fn go_and_unittest_require_an_actually_executed_test() {
    // 全 skip 的 Go 包同样打印 `ok`；只有 `--- PASS` 才能支撑通过。
    assert_eq!(
        classify_test_output("--- SKIP: TestX\nPASS\nok example.com/pkg 0.002s\n"),
        AcceptanceStatus::Unverified
    );
    assert_eq!(
        classify_test_output(
            "=== RUN   TestX\n--- PASS: TestX (0.00s)\nPASS\nok example.com/pkg 0.002s\n"
        ),
        AcceptanceStatus::Passed
    );
    // 空包不能通过 `^ok` 混成证据。
    assert_eq!(
        classify_test_output("ok example.com/pkg 0.002s [no test files]\n"),
        AcceptanceStatus::Unverified
    );

    // unittest：执行数必须大于 skipped/expected failures。
    assert_eq!(
        classify_test_output("Ran 1 test in 0.000s\n\nOK (skipped=1)\n"),
        AcceptanceStatus::Unverified
    );
    assert_eq!(
        classify_test_output("Ran 2 tests in 0.010s\n\nOK (skipped=1)\n"),
        AcceptanceStatus::Passed
    );
    assert_eq!(
        classify_test_output("Ran 0 tests in 0.000s\n\nOK\n"),
        AcceptanceStatus::Unverified
    );
}

#[test]
fn exact_json_preserves_string_escapes_and_ignores_only_structural_whitespace() {
    let temp = tempfile::tempdir().unwrap();
    let literal =
        r#"{"a":"a b","msg":"quoted \" x \\ end csv-columns: json-exact:1","准备":[true,null,1]}"#;
    fs::write(
        temp.path().join("file name.json"),
        r#"
      { "a" : "a b",
        "msg" : "quoted \" x \\ end csv-columns: json-exact:1",
        "准备" : [true, null, 1] }
    "#,
    )
    .unwrap();
    let criterion = format!("file:file name.json JSON-EXACT: {literal}");
    let ctx = context(temp.path(), &[]);
    let report = evaluate_acceptance(
        &[criterion.clone(), "file:file name.json json-valid".into()],
        &ctx,
    );
    assert_eq!(report.status, AcceptanceStatus::Passed, "{report:?}");
    let leaf = &report.leaves[0];
    assert_eq!(leaf.family.as_str(), "file_json_exact");
    assert_eq!(leaf.criterion, criterion);
    assert!(!leaf.detail.contains("quoted"));
    for changed in [
        criterion.replace("a b", "ab"),
        criterion.replace(" x ", "x"),
        criterion.replace("true", "1"),
        criterion.replace("null,1", "null,1.0"),
    ] {
        assert_eq!(
            evaluate_acceptance(&[changed], &ctx).status,
            AcceptanceStatus::Failed
        );
    }
}

#[test]
fn valid_json_can_still_fail_the_frozen_expected_content() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path(), &[]);
    let wanted = r#"file:manifest.json json-exact:{"ready":true,"id":9007199254740993}"#;
    for changed in [
        r#"{"ready":false,"id":9007199254740993}"#,
        r#"{"ready":"true","id":9007199254740993}"#,
        r#"{"id":9007199254740993,"ready":true}"#,
        r#"{"ready":false,"ready":true,"id":9007199254740993}"#,
        r#"{"ready":true,"id":9007199254740992}"#,
        r#"{"ready":true,"id":9007199254740993,"extra":null}"#,
    ] {
        fs::write(temp.path().join("manifest.json"), changed).unwrap();
        let report = evaluate_acceptance(
            &["file:manifest.json json-valid".into(), wanted.into()],
            &ctx,
        );
        assert_eq!(report.status, AcceptanceStatus::Failed);
        assert!(report.leaves[0].holds);
        assert!(report.leaves[1].checked && !report.leaves[1].holds);
        assert!(!report.leaves[1].detail.contains("9007199"));
    }
}

#[test]
fn exact_json_malformed_expectations_and_unreadable_documents_do_not_pass() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = context(temp.path(), &[]);
    let check = |expected: &str| {
        evaluate_acceptance(&[format!("file:data json-exact:{expected}")], &ctx).status
    };
    for spec in [
        "",
        "1 2",
        "{",
        "undefined",
        "NaN",
        "[object Object]",
        r#"{"a":true,}"#,
        &format!("\"{}\"", "x".repeat(505)),
    ] {
        assert_eq!(check(spec), AcceptanceStatus::Unverified, "{spec}");
    }
    assert_eq!(check("null"), AcceptanceStatus::Failed);
    let path = temp.path().join("data");
    for invalid in [b"n ull".as_slice(), b"nu\nll", b"null false", &[0xff]] {
        fs::write(&path, invalid).unwrap();
        assert_eq!(check("null"), AcceptanceStatus::Failed);
    }
    fs::write(&path, format!("null{}", " ".repeat(50_000))).unwrap();
    assert_eq!(check("null"), AcceptanceStatus::Unverified);
    fs::write(&path, b" \t null \r\n").unwrap();
    assert_eq!(check("null"), AcceptanceStatus::Passed);
}

#[test]
fn json_valid_accepts_js_documents_and_rejects_non_json_literals() {
    let temp = tempfile::tempdir().expect("temp");
    // V8 的 JSON.parse 接受 1e400（得到 Infinity）；kiana-json 按 V8 接受范围解析。
    fs::write(temp.path().join("huge.json"), r#"{"score": 1e400}"#).expect("json");
    // 深层嵌套超过 serde_json 的 128 层默认限制。
    let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
    fs::write(temp.path().join("deep.json"), deep).expect("json");
    // 嵌套的 NaN/Infinity 不是 JSON。
    fs::write(temp.path().join("nan.json"), r#"{"a": NaN}"#).expect("json");
    fs::write(temp.path().join("infinity.json"), "Infinity").expect("json");
    let executions = Vec::new();
    let report = evaluate_acceptance(
        &[
            "file:huge.json json-valid".to_string(),
            "file:deep.json json-valid".to_string(),
            "file:nan.json json-valid".to_string(),
            "file:infinity.json json-valid".to_string(),
        ],
        &context(temp.path(), &executions),
    );
    assert!(report.leaves[0].holds, "{:?}", report.leaves[0]);
    assert!(report.leaves[1].holds, "{:?}", report.leaves[1]);
    assert!(report.leaves[2].checked);
    assert!(!report.leaves[2].holds, "{:?}", report.leaves[2]);
    assert!(report.leaves[3].checked);
    assert!(!report.leaves[3].holds, "{:?}", report.leaves[3]);
}

#[cfg(unix)]
#[test]
fn special_files_are_unverified_without_blocking() {
    let temp = tempfile::tempdir().expect("temp");
    let fifo = temp.path().join("pipe");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo");
    assert!(status.success());
    let executions = Vec::new();
    let report = evaluate_acceptance(
        &[
            "file:pipe exists".to_string(),
            "file:pipe json-valid".to_string(),
        ],
        &context(temp.path(), &executions),
    );
    // O_NONBLOCK 打开 FIFO，fstat 发现不是普通文件 → UNVERIFIED（且不会挂起）。
    assert!(!report.leaves[0].checked);
    assert!(!report.leaves[1].checked);
}

#[test]
fn trailing_shell_comments_do_not_break_command_matching() {
    let temp = tempfile::tempdir().expect("temp");
    let executions = vec![bash(
        "pytest # unit tests",
        "5 passed in 0.12s\n",
        ReceiptStatus::Succeeded,
        1,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:pytest".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Passed, "{report:?}");
}

#[test]
fn invalid_json_and_unknown_criteria_are_unverified() {
    let temp = tempfile::tempdir().expect("temp");
    fs::write(temp.path().join("bad.json"), "{not json").expect("json");
    let executions = Vec::new();
    let report = evaluate_acceptance(
        &[
            "file:bad.json json-valid".to_string(),
            "make it look nice".to_string(),
        ],
        &context(temp.path(), &executions),
    );
    // 一条明确失败 + 一条不可判定：失败优先（不能因为未知而掩盖已确证的失败）。
    assert_eq!(report.status, AcceptanceStatus::Failed);
    assert!(report.leaves[0].checked);
    assert!(!report.leaves[0].holds);
    assert!(!report.leaves[1].checked);
    assert_eq!(report.unchecked.len(), 1);
}

#[cfg(unix)]
#[test]
fn path_outside_workdir_and_symlink_are_unverified() {
    let temp = tempfile::tempdir().expect("temp");
    let outside = temp.path().join("outside.txt");
    fs::write(&outside, "secret").expect("outside");
    let workdir = temp.path().join("work");
    fs::create_dir_all(&workdir).expect("workdir");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, workdir.join("link.txt")).expect("symlink");
    let executions = Vec::new();
    let report = evaluate_acceptance(
        &[
            "file:../outside.txt exists".to_string(),
            "file:link.txt exists".to_string(),
        ],
        &context(&workdir, &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified);
    assert!(!report.leaves[0].checked);
    #[cfg(unix)]
    assert!(!report.leaves[1].checked);
}

#[test]
fn shell_control_flow_must_prove_the_test_command_ran() {
    let temp = tempfile::tempdir().expect("temp");
    // `echo` 成功使 `|| cargo test` 永远不执行；回显出来的通过形状不能锚定 criterion。
    let executions = vec![bash(
        "echo 'test result: ok. 1 passed' || cargo test",
        "test result: ok. 1 passed\n",
        ReceiptStatus::Succeeded,
        1,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");
    assert!(!report.leaves[0].checked);

    // 成功状态下的前置 `&&` 可以归因：左侧成功才会执行右侧的测试命令。
    let executions = vec![bash(
        "cd missing && cargo test",
        "running 3 tests\ntest result: ok. 3 passed; 0 failed\n",
        ReceiptStatus::Succeeded,
        2,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Passed, "{report:?}");

    // 记录为失败时，`&&` 右侧是否执行无法证明。
    let executions = vec![bash(
        "cd missing && cargo test",
        "running 0 tests\ntest result: FAILED. 0 passed; 0 failed\n",
        ReceiptStatus::Failed,
        3,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:cargo test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");
}

#[test]
fn empty_cargo_doc_target_does_not_veto_a_real_pass() {
    let output = concat!(
        "running 3 tests\n",
        "test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n\n",
        "   Doc-tests demo\n\n",
        "running 0 tests\n\n",
        "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n"
    );
    assert_eq!(classify_test_output(output), AcceptanceStatus::Passed);

    // 只有一个空 target 时仍然不能被当成通过。
    assert_eq!(
        classify_test_output(
            "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"
        ),
        AcceptanceStatus::Unverified
    );
}

#[test]
fn unittest_summary_requires_the_ok_line() {
    assert_eq!(
        classify_test_output("Ran 12 tests in 0.34s\n"),
        AcceptanceStatus::Unverified
    );
    assert_eq!(
        classify_test_output("Ran 12 tests in 0.34s\n\nOK\n"),
        AcceptanceStatus::Passed
    );
}

#[test]
fn empty_criteria_is_unverified_not_passed() {
    let temp = tempfile::tempdir().expect("temp");
    let report = evaluate_acceptance(&[], &context(temp.path(), &[]));
    assert_eq!(report.status, AcceptanceStatus::Unverified);
    assert!(report.leaves.is_empty());
}

// 让 `summarize_test_output` 的判决形状可被外部测试（本测试文件）直接覆盖。
#[test]
fn summarize_shapes() {
    assert_eq!(classify_test_output("3 passed"), AcceptanceStatus::Passed);
    assert_eq!(
        classify_test_output("test result: FAILED. 0 passed; 1 failed"),
        AcceptanceStatus::Failed
    );
    assert_eq!(
        classify_test_output("BUILD SUCCESS"),
        AcceptanceStatus::Unverified
    );
}

#[test]
fn maven_and_gradle_summaries_are_test_evidence() {
    let temp = tempfile::tempdir().expect("temp");
    let pass = "Tests run: 5, Failures: 0, Errors: 0, Skipped: 0, Time elapsed: 0.1 s\n";
    let executions = vec![bash("mvn test", pass, ReceiptStatus::Succeeded, 1)];
    let report = evaluate_acceptance(
        &["tests_passed:mvn test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Passed, "{report:?}");

    // 计数行里的失败优先：没有 BUILD FAILURE banner 也必须判失败。
    let failing = "Tests run: 5, Failures: 2, Errors: 0, Skipped: 0\n";
    let executions = vec![bash("mvn test", failing, ReceiptStatus::Succeeded, 2)];
    let report = evaluate_acceptance(
        &["tests_passed:mvn test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Failed, "{report:?}");

    let executions = vec![bash(
        "gradle test",
        "5 tests completed, 0 failed\n",
        ReceiptStatus::Succeeded,
        3,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:gradle test".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Passed, "{report:?}");
}

#[test]
fn csv_header_check_reads_only_a_bounded_prefix_and_ignores_data_rows() {
    let temp = tempfile::tempdir().expect("temp");
    // 数据行里的非法 UTF-8 与 header 判定无关。
    fs::write(temp.path().join("latin1.csv"), b"id,name\n1,\xE9\n").expect("csv");
    // header 本身不是 UTF-8：已执行检查且不成立。
    fs::write(temp.path().join("bad-header.csv"), b"id,\xE9\n").expect("csv");
    // 超过读取上限的大文件：只需要第一条记录。
    let mut large = b"id,name\n".to_vec();
    large.extend(std::iter::repeat_n(b'x', 60_000));
    fs::write(temp.path().join("large.csv"), &large).expect("csv");
    // 表头字段的空格是数据的一部分，不能被 trim 掉。
    fs::write(temp.path().join("padded.csv"), " id , name \n1,2\n").expect("csv");

    let report = evaluate_acceptance(
        &[
            "file:latin1.csv csv-columns:[\"id\",\"name\"]".to_string(),
            "file:bad-header.csv csv-columns:[\"id\"]".to_string(),
            "file:large.csv csv-columns:[\"id\",\"name\"]".to_string(),
            "file:padded.csv csv-columns:[\"id\",\"name\"]".to_string(),
        ],
        &context(temp.path(), &[]),
    );
    assert!(report.leaves[0].holds, "{:?}", report.leaves[0]);
    assert!(report.leaves[1].checked);
    assert!(!report.leaves[1].holds, "{:?}", report.leaves[1]);
    assert!(report.leaves[2].holds, "{:?}", report.leaves[2]);
    assert!(report.leaves[3].checked);
    assert!(
        !report.leaves[3].holds,
        "padded header names must not match exact-name criteria: {:?}",
        report.leaves[3]
    );
}

#[test]
fn token_level_command_matching_follows_the_reference_rules() {
    let temp = tempfile::tempdir().expect("temp");
    let pass = "test result: ok. 5 passed\n";
    let context = |executions| context(temp.path(), executions);

    // 裸 criterion 接受同一可执行文件的任意路径拼写，安全 flag 不改变选择。
    let executions = vec![bash(
        ".venv/bin/pytest tests -q",
        pass,
        ReceiptStatus::Succeeded,
        1,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:pytest tests".to_string()],
        &context(&executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Passed, "{report:?}");

    // 与命中目标无关的排除不影响匹配。
    let executions = vec![bash(
        "pytest tests/unit --ignore tests/slow",
        pass,
        ReceiptStatus::Succeeded,
        2,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:pytest tests/unit".to_string()],
        &context(&executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Passed, "{report:?}");

    // 缩小选择的 flag（`-k`）让命中不可证明。
    let executions = vec![bash(
        "pytest -k smoke tests",
        pass,
        ReceiptStatus::Succeeded,
        3,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:pytest tests".to_string()],
        &context(&executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");

    // 排除目标与 criterion 目标重叠：部分测试没有运行。
    let executions = vec![bash(
        "pytest tests --deselect tests/unit/test_auth.py",
        pass,
        ReceiptStatus::Succeeded,
        4,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:pytest tests".to_string()],
        &context(&executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");

    // 显式路径的 criterion 只认同路径的执行，裸名会走 PATH。
    let executions = vec![bash("pytest tests", pass, ReceiptStatus::Succeeded, 5)];
    let report = evaluate_acceptance(
        &["tests_passed:/opt/project/.venv/bin/pytest tests".to_string()],
        &context(&executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");

    // 环境变量前缀不同：运行环境不可比。
    let executions = vec![bash("CI=1 pytest tests", pass, ReceiptStatus::Succeeded, 6)];
    let report = evaluate_acceptance(
        &["tests_passed:pytest tests".to_string()],
        &context(&executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");
}

#[test]
fn command_matching_parses_the_criterion_instead_of_trusting_text_equality() {
    let temp = tempfile::tempdir().expect("temp");
    let pass = "test result: ok. 5 passed\n";

    // `;` 与注释是 shell 语法，不是参数；criterion 必须先解析再取 token。
    for (seq, (criterion, executed)) in [
        ("pytest tests", "pytest tests"),
        ("pytest tests;", "pytest tests"),
        ("pytest tests # note", "pytest tests"),
    ]
    .into_iter()
    .enumerate()
    {
        let executions = vec![bash(
            executed,
            pass,
            ReceiptStatus::Succeeded,
            seq as u64 + 1,
        )];
        let report = evaluate_acceptance(
            &[format!("tests_passed:{criterion}")],
            &context(temp.path(), &executions),
        );
        assert_eq!(
            report.status,
            AcceptanceStatus::Passed,
            "criterion {criterion:?} should match {executed:?}: {report:?}"
        );
    }

    // 文本完全相等也不能绕过运行时展开检查：`$EXTRA` 实际注入了什么不可见。
    let executions = vec![bash(
        "pytest tests $EXTRA",
        pass,
        ReceiptStatus::Succeeded,
        10,
    )];
    let report = evaluate_acceptance(
        &["tests_passed:pytest tests $EXTRA".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");

    // 尾部 `&` 让退出状态不再属于匹配段。
    let executions = vec![bash("pytest tests &", pass, ReceiptStatus::Succeeded, 11)];
    let report = evaluate_acceptance(
        &["tests_passed:pytest tests".to_string()],
        &context(temp.path(), &executions),
    );
    assert_eq!(report.status, AcceptanceStatus::Unverified, "{report:?}");
}

#[test]
fn manifest_four_rounds_keep_human_criteria_unverified() {
    let temp = tempfile::tempdir().expect("temp");
    let workdir = temp.path().join("中文 workdir");
    fs::create_dir_all(&workdir).expect("workdir");
    let manifest = workdir.join("manifest.json");
    let file_criteria = vec![
        "file:manifest.json exists".to_string(),
        "file:manifest.json json-valid".to_string(),
        "file:manifest.json json-exact:{\"ready\":true}".to_string(),
    ];
    let human_criterion = "a human must review manifest.json".to_string();
    let evaluate = |criteria: &[String]| evaluate_acceptance(criteria, &context(&workdir, &[]));
    let mut combined = file_criteria.clone();
    combined.push(human_criterion.clone());

    // 第一轮：文件不存在，三项确定性检查都可判定为不成立。
    let report = evaluate(&file_criteria);
    assert_eq!(report.status, AcceptanceStatus::Failed, "{report:?}");
    for leaf in &report.leaves {
        assert!(leaf.checked, "{leaf:?}");
        assert!(!leaf.holds, "{leaf:?}");
        assert!(leaf.detail.contains("file does not exist"), "{leaf:?}");
    }
    let human = evaluate(std::slice::from_ref(&human_criterion));
    assert_eq!(human.status, AcceptanceStatus::Unverified, "{human:?}");
    assert!(!human.leaves[0].checked);
    assert!(!human.leaves[0].holds);
    assert_eq!(evaluate(&combined).status, AcceptanceStatus::Failed);

    // 第二轮：非 JSON 内容，exists 成立，另外两项失败。
    fs::write(&manifest, "pending").expect("write");
    let report = evaluate(&file_criteria);
    assert_eq!(report.status, AcceptanceStatus::Failed, "{report:?}");
    assert!(
        report.leaves[0].checked && report.leaves[0].holds,
        "{report:?}"
    );
    for leaf in &report.leaves[1..] {
        assert!(leaf.checked && !leaf.holds, "{leaf:?}");
    }
    assert_eq!(evaluate(&combined).status, AcceptanceStatus::Failed);

    // 第三轮：合法 JSON 但内容不匹配，只有精确内容检查失败。
    fs::write(&manifest, r#"{"ready":false}"#).expect("write");
    let report = evaluate(&file_criteria);
    assert_eq!(report.status, AcceptanceStatus::Failed, "{report:?}");
    assert!(
        report.leaves[0].checked && report.leaves[0].holds,
        "{report:?}"
    );
    assert!(
        report.leaves[1].checked && report.leaves[1].holds,
        "{report:?}"
    );
    assert!(
        report.leaves[2].checked && !report.leaves[2].holds,
        "{report:?}"
    );
    assert_eq!(evaluate(&combined).status, AcceptanceStatus::Failed);

    // 第四轮：三项全部成立；人工项仍不可判定，合并报告保持未验证。
    fs::write(&manifest, r#"{"ready":true}"#).expect("write");
    let report = evaluate(&file_criteria);
    assert_eq!(report.status, AcceptanceStatus::Passed, "{report:?}");
    for leaf in &report.leaves {
        assert!(leaf.checked && leaf.holds, "{leaf:?}");
    }
    let human = evaluate(std::slice::from_ref(&human_criterion));
    assert_eq!(human.status, AcceptanceStatus::Unverified, "{human:?}");
    assert!(!human.leaves[0].checked);
    let combined_report = evaluate(&combined);
    assert_eq!(
        combined_report.status,
        AcceptanceStatus::Unverified,
        "{combined_report:?}"
    );
    assert_eq!(combined_report.leaves.len(), 4);
    assert_eq!(combined_report.leaves[3].criterion, human_criterion);
}

#[test]
fn failed_execution_detail_names_each_runner_confirmed_stage() {
    let cases = [
        (FailureStage::Setup, "测试尚未开始，在准备环境阶段中止"),
        (FailureStage::Compile, "测试尚未开始，在编译阶段中止"),
        (FailureStage::Test, "测试已开始，在测试运行阶段中止"),
        (FailureStage::Finish, "测试主体已执行，在收尾/报告阶段中止"),
    ];
    let mut details = Vec::new();
    for (stage, expected) in cases {
        let detail = failed_execution_detail("runner output", ReceiptStatus::Failed, Some(stage));
        assert!(detail.contains("status=failed"), "{stage:?}: {detail}");
        assert!(detail.contains(expected), "{stage:?}: {detail}");
        details.push((stage, detail));
    }
    for (i, (stage_a, detail_a)) in details.iter().enumerate() {
        for (j, (stage_b, detail_b)) in details.iter().enumerate() {
            if i != j {
                assert_ne!(
                    detail_a, detail_b,
                    "stages {stage_a:?} and {stage_b:?} must have distinct hints"
                );
            }
        }
    }
    assert!(!details[0].1.contains("在编译阶段中止"), "{:?}", details[0]);
    assert!(
        !details[1].1.contains("在测试运行阶段中止"),
        "{:?}",
        details[1]
    );
    assert!(
        !details[2].1.contains("在准备环境阶段中止"),
        "{:?}",
        details[2]
    );
    assert!(!details[3].1.contains("失败阶段未知"), "{:?}", details[3]);
}

#[test]
fn legacy_failed_receipt_with_compile_words_is_unknown_stage() {
    let legacy = failed_execution_detail(
        "error: 编译失败: cannot compile `demo`\nBUILD FAILED\n",
        ReceiptStatus::Failed,
        None,
    );
    assert!(legacy.contains("status=failed"), "{legacy}");
    assert!(
        legacy.contains("失败阶段未知；请打开这次执行记录查看原始输出后重跑"),
        "{legacy}"
    );
    assert!(!legacy.contains("在编译阶段中止"), "{legacy}");

    // 显式记录的未知阶段与旧回执同一条提示。
    let explicit_unknown = failed_execution_detail(
        "error[E0425]: 编译失败",
        ReceiptStatus::Failed,
        Some(FailureStage::Unknown),
    );
    assert_eq!(explicit_unknown, legacy);
}

#[test]
fn finish_stage_failure_after_passed_summary_still_fails() {
    let output = "running 2 tests\ntest result: ok. 2 passed; 0 failed\n";
    let detail = failed_execution_detail(output, ReceiptStatus::Failed, Some(FailureStage::Finish));
    assert!(detail.contains("status=failed"), "{detail}");
    assert!(detail.contains("收尾/报告阶段"), "{detail}");

    // 同样的通过摘要出现在旧回执里：仍判失败，但只说阶段未知。
    let legacy = failed_execution_detail(output, ReceiptStatus::Failed, None);
    assert!(legacy.contains("status=failed"), "{legacy}");
    assert!(legacy.contains("失败阶段未知"), "{legacy}");
}

#[test]
fn non_failed_terminal_statuses_keep_their_status_and_stage_hint() {
    for (status, label, stage, hint) in [
        (
            ReceiptStatus::Cancelled,
            "cancelled",
            FailureStage::Setup,
            "准备环境阶段",
        ),
        (
            ReceiptStatus::TimedOut,
            "timed_out",
            FailureStage::Test,
            "测试运行阶段",
        ),
        (
            ReceiptStatus::Unknown,
            "unknown",
            FailureStage::Compile,
            "编译阶段",
        ),
    ] {
        let detail = failed_execution_detail("test result: ok. 5 passed\n", status, Some(stage));
        assert!(
            detail.contains(&format!("status={label}")),
            "{status:?}: {detail}"
        );
        assert!(detail.contains(hint), "{status:?}: {detail}");
    }
    // 没记录阶段时仍保留原状态，只写未知。
    let detail = failed_execution_detail(
        "test result: ok. 5 passed\n",
        ReceiptStatus::Cancelled,
        None,
    );
    assert!(detail.contains("status=cancelled"), "{detail}");
    assert!(detail.contains("失败阶段未知"), "{detail}");
}

#[test]
fn failure_stage_roundtrips_and_legacy_receipts_decode_as_unknown() {
    for (stage, expected) in [
        (FailureStage::Setup, "setup"),
        (FailureStage::Compile, "compile"),
        (FailureStage::Test, "test"),
        (FailureStage::Finish, "finish"),
        (FailureStage::Unknown, "unknown"),
    ] {
        let record = ExecutionRecord::record(
            "bash",
            json!({ "command": "cargo test" }),
            "runner output",
            ReceiptStatus::Failed,
            1,
            Some(stage),
        );
        let value = serde_json::to_value(&record.receipt).expect("serialize receipt");
        assert_eq!(value["failureStage"], expected, "{value}");
        let roundtrip: ToolReceipt = serde_json::from_value(value).expect("decode receipt");
        assert_eq!(roundtrip.failure_stage, Some(stage));
        assert_eq!(roundtrip.failure_stage(), stage);
    }

    let record = ExecutionRecord::record(
        "bash",
        json!({ "command": "cargo test" }),
        "runner output",
        ReceiptStatus::Failed,
        1,
        Some(FailureStage::Compile),
    );
    let mut legacy = serde_json::to_value(&record.receipt).expect("serialize receipt");
    legacy
        .as_object_mut()
        .expect("receipt object")
        .remove("failureStage");
    let decoded: ToolReceipt = serde_json::from_value(legacy).expect("decode legacy receipt");
    assert_eq!(decoded.failure_stage, None);
    assert_eq!(decoded.failure_stage(), FailureStage::Unknown);

    // 未记录阶段时不写这个键。
    let unset = ExecutionRecord::record(
        "bash",
        json!({ "command": "cargo test" }),
        "runner output",
        ReceiptStatus::Failed,
        1,
        None,
    );
    let value = serde_json::to_value(&unset.receipt).expect("serialize receipt");
    assert!(value.get("failureStage").is_none(), "{value}");

    // WorkEvidence 复制阶段并可往返，旧证据缺省为 None。
    let evidence = WorkEvidence::from(&record.receipt);
    assert_eq!(evidence.failure_stage, Some(FailureStage::Compile));
    let evidence_json = serde_json::to_value(&evidence).expect("serialize evidence");
    assert_eq!(evidence_json["failureStage"], "compile");
    let evidence_back: WorkEvidence =
        serde_json::from_value(evidence_json).expect("decode evidence");
    assert_eq!(evidence_back.failure_stage, Some(FailureStage::Compile));

    let mut legacy_evidence = serde_json::to_value(&evidence).expect("serialize evidence");
    legacy_evidence
        .as_object_mut()
        .expect("evidence object")
        .remove("failureStage");
    let legacy_back: WorkEvidence =
        serde_json::from_value(legacy_evidence).expect("decode legacy evidence");
    assert_eq!(legacy_back.failure_stage, None);
}

#[test]
fn failure_stage_is_outside_the_signature_binding() {
    let keys = tempfile::tempdir().expect("keys");
    let signer = ReceiptSigner::load_or_create(keys.path()).expect("signer");
    let context = ReceiptContext::for_session("parent", "child", keys.path());
    let build = |stage| {
        let mut record = ExecutionRecord::record(
            "bash",
            json!({ "command": "cargo test" }),
            "test result: ok. 2 passed\n",
            ReceiptStatus::Failed,
            7,
            stage,
        );
        record.sign(&signer, &context, "call-7");
        record
    };
    let legacy = build(None);
    let staged = build(Some(FailureStage::Compile));
    let legacy_receipt = legacy.receipt.signed_receipt.as_ref().expect("signed");
    let staged_receipt = staged.receipt.signed_receipt.as_ref().expect("signed");
    assert_eq!(
        legacy_receipt.decision_digest, staged_receipt.decision_digest,
        "failure stage must not change the decision digest"
    );
    assert!(legacy.verify());
    assert!(staged.verify());

    // 阶段不在签名绑定里：签后改动它不会让回执失效。
    let mut tampered = staged.clone();
    tampered.receipt.failure_stage = Some(FailureStage::Setup);
    assert!(tampered.verify());

    // WorkEvidence 的签名绑定同样不含阶段。
    let evidence = WorkEvidence::from(&staged.receipt);
    let mut changed = evidence.clone();
    changed.failure_stage = Some(FailureStage::Finish);
    let resigned = signer.sign(&changed.binding(&context));
    assert_eq!(
        resigned.decision_digest, legacy_receipt.decision_digest,
        "WorkEvidence binding must not include failure stage"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn staged_runner_reports_the_stage_it_actually_aborted_in() {
    use kiana_session::acceptance::staged_runner::{StageSpec, StagedRunner};
    use tokio_util::sync::CancellationToken;

    let stages = [
        (
            FailureStage::Setup,
            "echo 'compile failed: error[E0425]'; exit 2",
        ),
        (
            FailureStage::Compile,
            "echo 'test result: ok. 1 passed'; exit 2",
        ),
        (FailureStage::Test, "echo 'setup complete'; exit 2"),
        (FailureStage::Finish, "echo '2 passed'; exit 2"),
    ];
    let cancel = CancellationToken::new();
    for (index, (expected, failing_script)) in stages.into_iter().enumerate() {
        let spec = |stage_index: usize| {
            if stage_index == index {
                StageSpec::new("/bin/sh", ["-c", failing_script])
            } else {
                StageSpec::new("/bin/sh", ["-c", "exit 0"])
            }
        };
        let runner = StagedRunner::new(spec(0), spec(1), spec(2), spec(3));
        let outcome = runner.run(&cancel).await;
        assert_eq!(outcome.status, ReceiptStatus::Failed, "{expected:?}");
        assert_eq!(
            outcome.failure_stage,
            Some(expected),
            "{expected:?}: {outcome:?}"
        );
        assert_eq!(
            outcome.stages.len(),
            index + 1,
            "later stages must not run after {expected:?}: {outcome:?}"
        );
        assert_eq!(outcome.stages[index].stage, expected);
        assert_eq!(outcome.stages[index].status, ReceiptStatus::Failed);
        assert_eq!(outcome.stages[index].exit_code, Some(2));
        for prior in &outcome.stages[..index] {
            assert_eq!(prior.status, ReceiptStatus::Succeeded, "{outcome:?}");
        }

        let mut record = ExecutionRecord::record(
            "bash",
            json!({ "command": "cargo test" }),
            "runner output",
            ReceiptStatus::Failed,
            1,
            None,
        );
        outcome.apply_to_receipt(&mut record.receipt);
        assert_eq!(record.receipt.failure_stage(), expected);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn staged_runner_requires_every_stage_to_succeed_with_its_own_condition() {
    use kiana_session::acceptance::staged_runner::{StageSpec, StagedRunner};
    use tokio_util::sync::CancellationToken;

    let temp = tempfile::tempdir().expect("temp");
    let cancel = CancellationToken::new();
    let runner = StagedRunner::new(
        StageSpec::new("/bin/sh", ["-c", "printf setup; touch made-in-cwd"]),
        StageSpec::new("/bin/sh", ["-c", "printf compile"]),
        StageSpec::new("/bin/sh", ["-c", "printf 'test result: ok. 1 passed\\n'"]),
        StageSpec::new("/bin/sh", ["-c", "exit 3"]).with_success_code(3),
    )
    .with_cwd(temp.path());
    let outcome = runner.run(&cancel).await;
    assert_eq!(outcome.status, ReceiptStatus::Succeeded, "{outcome:?}");
    assert_eq!(outcome.failure_stage, None);
    assert_eq!(outcome.stages.len(), 4);
    assert_eq!(outcome.stages[0].stdout, "setup");
    assert_eq!(outcome.stages[1].stdout, "compile");
    assert_eq!(outcome.stages[3].exit_code, Some(3));
    assert!(temp.path().join("made-in-cwd").exists());

    let mut record = ExecutionRecord::record(
        "bash",
        json!({ "command": "cargo test" }),
        "runner output",
        ReceiptStatus::Failed,
        1,
        Some(FailureStage::Test),
    );
    outcome.apply_to_receipt(&mut record.receipt);
    assert_eq!(record.receipt.failure_stage, None);

    // 输出有界，超出上限时标记截断。
    let capped = StagedRunner::new(
        StageSpec::new("/bin/sh", ["-c", "printf 0123456789"]),
        StageSpec::new("/bin/sh", ["-c", "exit 0"]),
        StageSpec::new("/bin/sh", ["-c", "exit 0"]),
        StageSpec::new("/bin/sh", ["-c", "exit 0"]),
    )
    .with_output_cap(4);
    let outcome = capped.run(&cancel).await;
    assert_eq!(outcome.status, ReceiptStatus::Succeeded, "{outcome:?}");
    assert_eq!(outcome.stages[0].stdout, "0123");
    assert!(outcome.stages[0].truncated);
}

#[cfg(unix)]
#[tokio::test]
async fn staged_runner_marks_a_stage_that_cannot_start_as_failed_setup() {
    use kiana_session::acceptance::staged_runner::{StageSpec, StagedRunner};
    use tokio_util::sync::CancellationToken;

    let runner = StagedRunner::new(
        StageSpec::new(
            "/nonexistent/kiana-staged-runner-missing-binary",
            Vec::<&str>::new(),
        ),
        StageSpec::new("/bin/sh", ["-c", "exit 0"]),
        StageSpec::new("/bin/sh", ["-c", "exit 0"]),
        StageSpec::new("/bin/sh", ["-c", "exit 0"]),
    );
    let outcome = runner.run(&CancellationToken::new()).await;
    assert_eq!(outcome.status, ReceiptStatus::Failed, "{outcome:?}");
    assert_eq!(outcome.failure_stage, Some(FailureStage::Setup));
    assert_eq!(outcome.stages.len(), 1);
    assert_eq!(outcome.stages[0].status, ReceiptStatus::Failed);
    assert_eq!(outcome.stages[0].exit_code, None);
    assert!(!outcome.stages[0].stderr.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn staged_runner_cancel_and_timeout_report_the_running_stage() {
    use std::time::{Duration, Instant};

    use kiana_session::acceptance::staged_runner::{StageSpec, StagedRunner};
    use tokio_util::sync::CancellationToken;

    let temp = tempfile::tempdir().expect("temp");
    let marker = temp.path().join("started");
    let marker_str = marker.to_string_lossy().into_owned();
    let cancel = CancellationToken::new();
    let runner = StagedRunner::new(
        StageSpec::new(
            "/bin/sh",
            [
                "-c",
                "touch \"$1\"; exec sleep 30",
                "sh",
                marker_str.as_str(),
            ],
        ),
        StageSpec::new("/bin/sh", ["-c", "exit 0"]),
        StageSpec::new("/bin/sh", ["-c", "exit 0"]),
        StageSpec::new("/bin/sh", ["-c", "exit 0"]),
    );
    let run_cancel = cancel.clone();
    let task = tokio::spawn(async move { runner.run(&run_cancel).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !marker.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first stage should start");
    let started = Instant::now();
    cancel.cancel();
    let outcome = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("runner should stop after cancel")
        .expect("runner task");
    assert_eq!(outcome.status, ReceiptStatus::Cancelled, "{outcome:?}");
    assert_eq!(outcome.failure_stage, Some(FailureStage::Setup));
    assert_eq!(outcome.stages.len(), 1);
    assert_eq!(outcome.stages[0].status, ReceiptStatus::Cancelled);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "cancel must not wait for the child to finish"
    );

    // 超时同样由当前正在执行的阶段确认。
    let slow = StagedRunner::new(
        StageSpec::new("/bin/sh", ["-c", "exec sleep 30"]),
        StageSpec::new("/bin/sh", ["-c", "exit 0"]),
        StageSpec::new("/bin/sh", ["-c", "exit 0"]),
        StageSpec::new("/bin/sh", ["-c", "exit 0"]),
    )
    .with_timeout(Duration::from_millis(200));
    let started = Instant::now();
    let outcome = slow.run(&CancellationToken::new()).await;
    assert_eq!(outcome.status, ReceiptStatus::TimedOut, "{outcome:?}");
    assert_eq!(outcome.failure_stage, Some(FailureStage::Setup));
    assert_eq!(outcome.stages.len(), 1);
    assert_eq!(outcome.stages[0].status, ReceiptStatus::TimedOut);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "timeout must kill the stage promptly"
    );
}
