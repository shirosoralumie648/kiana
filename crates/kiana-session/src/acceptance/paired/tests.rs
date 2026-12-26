use std::fs;
use std::process::Command;

use serde_json::json;

use super::*;
use crate::receipt::ReceiptSigner;
use crate::subagent::result::sha256_json;

fn plan() -> PairedCheckPlan {
    PairedCheckPlan {
        baseline_revision: format!("git:{}", "a".repeat(40)),
        case_path: "checks/invalid-date.py".into(),
        case_source:
            "from calendar_example import parse\ndef check(value):\n    return parse(value)".into(),
        input: json!("31/02/2026"),
        expected: SampleBehavior::Raised {
            error: "ValueError".into(),
        },
        target_error: SampleBehavior::Returned { value: Value::Null },
        implementation_paths: vec!["calendar_example.py".into()],
    }
}

fn signed_sample(
    signer: &ReceiptSigner,
    frozen: &FrozenCheck,
    context: &ReceiptContext,
    output: &str,
) -> WorkEvidence {
    let arguments = json!({"command": frozen.command});
    let output =
        json!({"structuredContent":{"output": output, "truncated": false, "exit_code": 0}});
    let mut receipt = WorkEvidence {
        seq: 1,
        tool: "bash".into(),
        tool_call_id: Some(context.child_session_id.clone()),
        args_sha256: sha256_json(&arguments),
        output_sha256: sha256_json(&output),
        arguments: Some(arguments),
        output: Some(output),
        args_artifact: None,
        output_artifact: None,
        status: ReceiptStatus::Succeeded.as_str().into(),
        failure_stage: None,
        host_builtin: Some(true),
        signed_receipt: None,
    };
    receipt.signed_receipt = Some(signer.sign(&receipt.binding(context)));
    receipt
}

#[cfg(unix)]
#[test]
fn same_frozen_example_distinguishes_real_temporary_trees() {
    let temp = tempfile::tempdir().unwrap();
    let baseline = temp.path().join("baseline");
    let candidate = temp.path().join("candidate");
    for (path, source) in [
        (&baseline, "def parse(value):\n    return None\n"),
        (
            &candidate,
            "def parse(value):\n    if value == '31/02/2026':\n        raise ValueError('invalid date')\n    return value\n",
        ),
    ] {
        fs::create_dir(path).unwrap();
        fs::write(path.join("calendar_example.py"), source).unwrap();
    }

    let plan = plan();
    let frozen = plan.freeze().unwrap();
    let signer = ReceiptSigner::load_or_create(&temp.path().join("agent")).unwrap();
    let evidence = |dir: &Path, run: &str, revision: String| {
        let output = Command::new("bash")
            .arg("-c")
            .arg(&frozen.command)
            .current_dir(dir)
            .output()
            .expect("bootstrap bash for frozen-check fixture");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mut context = ReceiptContext::for_session("owner", run, dir);
        context.work_uid = Some("work".into());
        context.work_id = Some(1);
        context.run_id = Some(run.into());
        context.workspace_revision = Some(revision.clone());
        context.workspace_revision_before = Some(revision);
        let raw = signed_sample(
            &signer,
            &frozen,
            &context,
            &String::from_utf8(output.stdout).unwrap(),
        );
        (raw, context)
    };
    let (raw_old, old_context) = evidence(&baseline, "baseline", plan.baseline_revision.clone());
    let (raw_new, new_context) =
        evidence(&candidate, "candidate", format!("git:{}", "b".repeat(40)));
    let key = signer.verifying_key();
    let old = receipt_sample(&frozen, &raw_old, &old_context, &key, 0).unwrap();
    let new = receipt_sample(&frozen, &raw_new, &new_context, &key, 0).unwrap();
    assert_eq!(old.actual, plan.target_error);
    assert_eq!(new.actual, plan.expected);
    assert_eq!(
        classify(
            &plan,
            &old.actual,
            &new.actual,
            true,
            AcceptanceStatus::Passed
        ),
        PairStatus::FixEvidence
    );
    assert_eq!(
        classify(
            &plan,
            &new.actual,
            &new.actual,
            true,
            AcceptanceStatus::Passed
        ),
        PairStatus::BothPassed
    );
    assert_eq!(
        classify(
            &plan,
            &old.actual,
            &old.actual,
            true,
            AcceptanceStatus::Passed
        ),
        PairStatus::BothWrong
    );
    assert_eq!(
        classify(
            &plan,
            &old.actual,
            &new.actual,
            false,
            AcceptanceStatus::Passed
        ),
        PairStatus::NoImplementationChange
    );
    assert_eq!(
        classify(
            &plan,
            &old.actual,
            &new.actual,
            true,
            AcceptanceStatus::Failed
        ),
        PairStatus::RegressionFailed
    );
    assert_eq!(
        classify(
            &plan,
            &old.actual,
            &new.actual,
            true,
            AcceptanceStatus::Unverified
        ),
        PairStatus::RegressionUnverified
    );

    let mut altered = raw_new.clone();
    altered.output = raw_old.output.clone();
    assert!(receipt_sample(&frozen, &altered, &new_context, &key, 0).is_err());
    assert!(receipt_sample(&frozen, &raw_new, &new_context, &key, u64::MAX).is_err());
    let mut different = plan.clone();
    different.input = json!("01/03/2026");
    assert!(
        receipt_sample(
            &different.freeze().unwrap(),
            &raw_new,
            &new_context,
            &key,
            0
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(baseline).unwrap().count(), 1);
    assert_eq!(fs::read_dir(candidate).unwrap().count(), 1);
}

#[test]
fn rejects_unknown_unstable_and_malformed_results() {
    let temp = tempfile::tempdir().unwrap();
    let signer = ReceiptSigner::load_or_create(temp.path()).unwrap();
    let plan = plan();
    let frozen = plan.freeze().unwrap();
    let mut context = ReceiptContext::for_session("owner", "child", temp.path());
    context.run_id = Some("run".into());
    context.workspace_revision = Some(plan.baseline_revision);
    context
        .workspace_revision_before
        .clone_from(&context.workspace_revision);
    for output in [
        "ModuleNotFoundError: service is unavailable",
        "RuntimeError: frozen example produced different outcomes",
        "",
    ] {
        let receipt = signed_sample(&signer, &frozen, &context, output);
        assert!(receipt_sample(&frozen, &receipt, &context, &signer.verifying_key(), 0).is_err());
    }
    let invalid_scope = ReceiptContext {
        workspace_revision_before: None,
        ..context.clone()
    };
    let receipt = signed_sample(
        &signer,
        &frozen,
        &invalid_scope,
        r#"{"kind":"returned","value":null}"#,
    );
    assert!(
        receipt_sample(
            &frozen,
            &receipt,
            &invalid_scope,
            &signer.verifying_key(),
            0
        )
        .is_err()
    );
}
