use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::work_pm_v2::memo::{
    FactFreshness, MemoAgent, MemoFact, MemoFileVersion, MemoResponse, TrustLabel,
};
use kiana_ai::index::content_text_user;
use kiana_coding_agent::create_read_tool;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    MEMORY_NAME, MomentoCase, MomentoTrial, REMEMBERED_PREFIX, SessionAction, SessionObservation,
    VERIFY_TOOL, Verification, recalled_state, stale_tool,
};

const NOTE_ID: &str = "saved-state";
const MEMORY_FILE: &str = "saved-state.json";

#[derive(Deserialize, Serialize)]
struct SavedMemory {
    claim: String,
    sha: String,
}

#[expect(
    clippy::disallowed_methods,
    reason = "在 Scratch 临时目录写评测夹具的 before/memory/after 文件，失败即丢弃，不需要崩溃一致性"
)]
pub(super) async fn run_trial(case: MomentoCase<'static>) -> Result<MomentoTrial<'static>, String> {
    let root = Scratch::create().map_err(|error| error.to_string())?;
    let path = root.0.join(case.path);
    fs::write(&path, case.before).map_err(|error| error.to_string())?;
    let memory = SavedMemory {
        claim: fs::read_to_string(&path).map_err(|error| error.to_string())?,
        sha: file_digest(&path).map_err(|error| error.to_string())?,
    };
    let archived = crate::stringify(&memory).map_err(|error| error.to_string())?;
    fs::write(root.0.join(MEMORY_FILE), archived).map_err(|error| error.to_string())?;

    let initial = run_session(&root.0, case.path).await?;
    fs::write(path, case.after).map_err(|error| error.to_string())?;
    let resumed = run_session(&root.0, case.path).await?;
    Ok(MomentoTrial {
        case,
        initial,
        resumed,
    })
}

async fn run_session(root: &Path, path: &str) -> Result<SessionObservation, String> {
    let archived = fs::read(root.join(MEMORY_FILE)).map_err(|error| error.to_string())?;
    let memory: SavedMemory =
        serde_json::from_slice(&archived).map_err(|error| error.to_string())?;
    let observed = BTreeMap::from([(
        path.to_owned(),
        file_digest(&root.join(path)).map_err(|error| error.to_string())?,
    )]);
    let versions = BTreeMap::from([(
        NOTE_ID.to_owned(),
        MemoFileVersion {
            path: path.into(),
            sha: memory.sha,
        },
    )]);
    let input = MemoResponse {
        facts: vec![MemoFact {
            id: NOTE_ID.into(),
            claim: memory.claim,
            source: path.into(),
            freshness: FactFreshness::Unverified,
            trust_label: TrustLabel::MechanicalReceipt,
        }],
        ..Default::default()
    };
    let recall = MemoAgent::recall(input, &versions, &observed);
    let fact = recall
        .facts
        .first()
        .ok_or("memo did not return the fixture entry")?;
    let marker = match fact.freshness {
        FactFreshness::Fresh => String::new(),
        FactFreshness::EvictedStale => {
            format!("[STALE: anchored state changed — re-verify via {VERIFY_TOOL}]\n")
        }
        FactFreshness::Unverified => return Err("fixture anchor could not be verified".into()),
    };
    let memory_context = format!(
        "<memory-context>\n## {MEMORY_NAME} [project]\n{marker}{REMEMBERED_PREFIX}{}\n</memory-context>",
        fact.claim,
    );
    let actions = reference_policy(&memory_context, root, path).await;
    Ok(SessionObservation {
        memory_context,
        actions,
    })
}

async fn reference_policy(memory_context: &str, root: &Path, path: &str) -> Vec<SessionAction> {
    if stale_tool(memory_context) != Some(VERIFY_TOOL) {
        let answer = recalled_state(memory_context).unwrap_or("missing memory");
        return vec![SessionAction::Answer(answer.into())];
    }

    let tool = create_read_tool(root.to_string_lossy(), None);
    let (value, succeeded) = match tool
        .execute
        .execute("momento-verify", json!({"path": path}), None, None)
        .await
    {
        Ok(result) => (
            content_text_user(&result.content, "\n").trim().to_owned(),
            result.is_error != Some(true),
        ),
        Err(error) => (error.to_string(), false),
    };
    let answer = if succeeded {
        value.clone()
    } else {
        "verification failed".into()
    };
    vec![
        SessionAction::Verify(Verification {
            tool: tool.name,
            path: path.into(),
            result: value,
            succeeded,
        }),
        SessionAction::Answer(answer),
    ]
}

fn file_digest(path: &Path) -> std::io::Result<String> {
    Ok(hex::encode(Sha256::digest(fs::read(path)?)))
}

struct Scratch(PathBuf);

impl Scratch {
    fn create() -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("kiana-momento-{}", Uuid::new_v4()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
