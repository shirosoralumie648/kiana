//! Compare a frozen user example using two previously authorized Work receipts.

mod user;

use std::collections::BTreeMap;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::receipt::{ReceiptContext, valid_revision};
use crate::subagent::result::{ReceiptStatus, matches_json_digest, sha256_hex};
use crate::subagent::work::WorkEvidence;

use super::AcceptanceStatus;
pub use user::PairedCheckView;

const MAX_SOURCE_BYTES: usize = 3200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SampleBehavior {
    Returned { value: Value },
    Raised { error: String },
}

/// The snippet must define `check(value)`. Its source is embedded in both commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PairedCheckPlan {
    pub baseline_revision: String,
    pub case_path: String,
    pub case_source: String,
    pub input: Value,
    pub expected: SampleBehavior,
    pub target_error: SampleBehavior,
    /// User-specified implementation paths eligible to establish a non-test change.
    pub implementation_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PairedReceiptRef {
    pub run_id: String,
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PairedReceiptPair {
    pub baseline: PairedReceiptRef,
    pub candidate: PairedReceiptRef,
    /// User confirms that both referenced runs used existing sandbox approval.
    pub approved_isolation: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PairStatus {
    FixEvidence,
    BothPassed,
    BothWrong,
    BaselineDoesNotReproduce,
    CandidateMismatch,
    NoImplementationChange,
    RegressionFailed,
    RegressionUnverified,
    Unverified,
}

impl PairStatus {
    fn label(self) -> &'static str {
        match self {
            Self::FixEvidence => "样例复现了旧错误，候选符合预期",
            Self::BothPassed => "两边均符合预期，未复现旧错误",
            Self::BothWrong => "两边均不符合预期",
            Self::BaselineDoesNotReproduce => "基线没有呈现登记的目标错误",
            Self::CandidateMismatch => "候选结果仍不符合预期",
            Self::NoImplementationChange => "未证实冻结范围内有实现变更",
            Self::RegressionFailed => "样例有改善，回归门失败",
            Self::RegressionUnverified => "样例有改善，回归门尚未核实",
            Self::Unverified => "成对结果无法核实",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SampleEvidence {
    pub run_id: String,
    pub receipt_id: String,
    pub receipt_seq: u64,
    pub revision: String,
    pub actual: SampleBehavior,
    pub implementation_sha256: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
struct FrozenCheck {
    command: String,
    case_sha256: String,
}

impl PairedCheckPlan {
    fn freeze(&self) -> Result<FrozenCheck, String> {
        let commit = self
            .baseline_revision
            .strip_prefix("git:")
            .unwrap_or_default();
        if !valid_revision(&self.baseline_revision)
            || !commit.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("A clean baseline Git fingerprint is required.".into());
        }
        if self.case_source.trim().is_empty()
            || self.case_source.contains('\0')
            || self.implementation_paths.is_empty()
            || !relative_path(&self.case_path)
            || self
                .implementation_paths
                .iter()
                .any(|path| !relative_path(path) || path == &self.case_path)
            || self.implementation_paths.len() > 16
            || self
                .implementation_paths
                .iter()
                .map(String::len)
                .sum::<usize>()
                > 1024
            || self.expected == self.target_error
        {
            return Err("Specify a case path, immutable example, distinct behavior and implementation paths.".into());
        }
        let input = kiana_json::stringify_native(&self.input);
        if self.case_source.len() + input.len() > MAX_SOURCE_BYTES
            || self.expected.to_string_len() + self.target_error.to_string_len() > MAX_SOURCE_BYTES
        {
            return Err("The example, input or behavior exceeds the inline receipt limit.".into());
        }
        let paths = kiana_json::stringify_native(&serde_json::json!(self.implementation_paths));
        let source = hex::encode(self.case_source.as_bytes());
        let input = hex::encode(input.as_bytes());
        let paths = hex::encode(paths.as_bytes());
        let script = format!(
            "SOURCE = bytes.fromhex(\"{source}\").decode()\nINPUT = bytes.fromhex(\"{input}\").decode()\nPATHS = bytes.fromhex(\"{paths}\").decode()\n{HARNESS}"
        );
        let command = format!("python3 -I -B -c '{}'", script.replace('\'', "'\"'\"'"));
        if command.len() + 128 > crate::subagent::result::EVIDENCE_RAW_CAP_BYTES {
            return Err("The frozen check exceeds the inline receipt limit.".into());
        }
        Ok(FrozenCheck {
            command,
            case_sha256: sha256_hex(self.case_source.as_bytes()),
        })
    }
}

impl SampleBehavior {
    fn to_string_len(&self) -> usize {
        kiana_json::stringify_native(&serde_json::json!(self)).len()
    }
}

fn relative_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', '\0'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && !matches!(part, "." | ".." | ".git"))
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// Two invocations never establish statistical determinism, but disagreement
/// is sufficient to reject the captured example. Import and compile failures
/// exit without a comparable result.
const HARNESS: &str = r#"import contextlib, hashlib, io, json, os, pathlib, sys
root = pathlib.Path.cwd().resolve()
sys.path.insert(0, os.fspath(root))
def implementation():
    digests = {}
    for path in json.loads(PATHS):
        file = root / path
        if file.resolve() != file or not file.is_file():
            raise RuntimeError("unavailable implementation file")
        with file.open("rb") as handle:
            contents = handle.read(4 * 1024 * 1024 + 1)
        if len(contents) > 4 * 1024 * 1024:
            raise RuntimeError("implementation snapshot exceeds limit")
        digests[path] = hashlib.sha256(contents).hexdigest()
    return digests
before = implementation()
scope = {}
with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
    exec(compile(SOURCE, "<frozen-work-example>", "exec"), scope)
    check = scope["check"]
    values = []
    for _ in range(2):
        try:
            actual = {"kind": "returned", "value": check(json.loads(INPUT))}
        except (ImportError, SyntaxError, OSError):
            raise
        except Exception as error:
            actual = {"kind": "raised", "error": type(error).__name__}
        values.append(json.dumps(actual, allow_nan=False, sort_keys=True))
if values[0] != values[1]:
    raise RuntimeError("frozen example produced different outcomes")
if before != implementation():
    raise RuntimeError("implementation changed during the check")
if pathlib.Path.cwd().resolve() != root:
    raise RuntimeError("working directory changed during the check")
print(json.dumps({"actual": json.loads(values[0]), "implementation": before, "workdir": os.fspath(root)}, sort_keys=True))
"#;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SampleOutput {
    actual: SampleBehavior,
    implementation: BTreeMap<String, String>,
    workdir: String,
}

fn receipt_sample(
    plan: &FrozenCheck,
    evidence: &WorkEvidence,
    context: &ReceiptContext,
    key: &ed25519_dalek::VerifyingKey,
    frozen_at_ms: u64,
) -> Result<SampleEvidence, String> {
    let receipt = evidence
        .signed_receipt
        .as_ref()
        .ok_or("Signed execution receipt is missing.")?;
    let args = evidence
        .arguments
        .as_ref()
        .ok_or("Inline receipt arguments are missing.")?;
    let output = evidence
        .output
        .as_ref()
        .ok_or("Inline receipt output is missing.")?;
    let revision = context
        .workspace_revision
        .as_ref()
        .filter(|value| valid_revision(value))
        .ok_or("Workspace revision is unknown.")?;
    if evidence.seq == 0
        || receipt.timestamp_ms <= frozen_at_ms
        || evidence.host_builtin != Some(true)
        || evidence.tool != "bash"
        || !evidence.binding(context).verify(receipt, key)
        || !matches_json_digest(args, &evidence.args_sha256)
        || !matches_json_digest(output, &evidence.output_sha256)
        || context.workspace_revision_before.as_ref() != Some(revision)
    {
        return Err("Receipt signature, freeze order, output integrity or stable revision could not be verified.".into());
    }
    if evidence.status != ReceiptStatus::Succeeded.as_str() {
        return Err("The harness did not complete. Compile, dependency, sandbox and unstable outcomes cannot be compared.".into());
    }
    if args.get("command").and_then(Value::as_str) != Some(plan.command.as_str())
        || !args.as_object().is_some_and(|obj| {
            obj.keys()
                .all(|key| matches!(key.as_str(), "command" | "timeout"))
        })
    {
        return Err("The signed command differs from the frozen example.".into());
    }

    let shell = output
        .get("structuredContent")
        .ok_or("Missing machine-readable shell receipt.")?;
    if shell.get("truncated").and_then(Value::as_bool) != Some(false)
        || shell.get("exit_code").and_then(Value::as_i64) != Some(0)
    {
        return Err("The isolated check was incomplete, failed or truncated.".into());
    }
    let stdout = shell
        .get("output")
        .and_then(Value::as_str)
        .ok_or("Missing example output.")?;
    let sample: SampleOutput = serde_json::from_str(stdout)
        .map_err(|_| "The example output does not contain one comparable result.")?;
    if sample.workdir != context.workdir {
        return Err("The check ran in a different directory than the signed Work scope.".into());
    }
    Ok(SampleEvidence {
        run_id: context
            .run_id
            .clone()
            .ok_or("Receipt has no Run binding.")?,
        receipt_id: receipt.receipt_id.clone(),
        receipt_seq: evidence.seq,
        revision: revision.clone(),
        actual: sample.actual,
        implementation_sha256: sample.implementation,
    })
}

fn classify(
    plan: &PairedCheckPlan,
    baseline: &SampleBehavior,
    candidate: &SampleBehavior,
    implementation_changed: bool,
    regression: AcceptanceStatus,
) -> PairStatus {
    match (baseline == &plan.expected, candidate == &plan.expected) {
        (true, true) => PairStatus::BothPassed,
        (false, false) => PairStatus::BothWrong,
        (true, false) => PairStatus::CandidateMismatch,
        (false, true) if baseline != &plan.target_error => PairStatus::BaselineDoesNotReproduce,
        (false, true) if !implementation_changed => PairStatus::NoImplementationChange,
        (false, true) => match regression {
            AcceptanceStatus::Passed => PairStatus::FixEvidence,
            AcceptanceStatus::Failed => PairStatus::RegressionFailed,
            AcceptanceStatus::Unverified => PairStatus::RegressionUnverified,
        },
    }
}

#[cfg(test)]
mod tests;
