//! Reconstruct a patch from already authenticated, same-Run evidence.
//! Never open project files here. Retain no old content after rendering.
use super::*;
use crate::receipt::ReceiptContext;
use crate::subagent::{
    WorkEvidence,
    write_proof::{LIMIT, WriteProof},
};
use ed25519_dalek::VerifyingKey;
use kiana_tools::edit_diff::{generate_unified_patch, normalize_to_lf};

const MAX_LINES: usize = 1024;

pub(super) struct Writes {
    proofs: Vec<WriteProof>,
    reads: BTreeMap<String, (u64, String)>,
}

impl Writes {
    pub(super) fn new(proofs: Vec<WriteProof>) -> Self {
        Self {
            proofs,
            reads: BTreeMap::new(),
        }
    }

    pub(super) fn enabled(&self) -> bool {
        !self.proofs.is_empty()
    }

    pub(super) fn remember(&mut self, path: String, seq: u64, args: &Value, output: &Value) {
        if self.reads.len() >= LIMIT
            || !output["details"].is_null()
            || ["offset", "limit", "byteRange", "pages"]
                .iter()
                .any(|key| args.get(*key).is_some())
        {
            return;
        }
        if let Some([block]) = output["content"].as_array().map(Vec::as_slice)
            && block["type"] == "text"
            && let Some(text) = block["text"].as_str()
            && text != kiana_tools::read::FILE_UNCHANGED_STUB
            && permitted(text)
        {
            self.reads.insert(path, (seq, text.to_owned()));
        }
    }

    pub(super) fn patch(
        &mut self,
        file: &mut HandoffChange,
        item: &WorkEvidence,
        context: &ReceiptContext,
        key: &VerifyingKey,
        args: &Value,
        remaining: &mut usize,
    ) {
        if item.args_artifact.as_ref().is_some_and(|a| a.redacted)
            || item.output_artifact.as_ref().is_some_and(|a| a.redacted)
        {
            return;
        }
        let Some((before, after)) = self
            .proofs
            .iter()
            .find_map(|proof| proof.verified(item, context, key))
        else {
            return;
        };
        let Some(new) = args["content"].as_str().filter(|text| permitted(text)) else {
            return;
        };
        let Some(new) = matches_bytes(new, after) else {
            return;
        };
        let old = if let Some(before) = before {
            let Some((seq, text)) = self.reads.get(&file.path) else {
                return;
            };
            if *seq >= item.seq {
                return;
            }
            let Some(old) = original(text, before) else {
                return;
            };
            old
        } else {
            file.kind = FileChangeKind::Create;
            String::new()
        };
        if old.len() + new.len() > MAX_PATCH || !permitted(&old) {
            return;
        }
        let path = file.path.clone();
        let patch = generate_unified_patch(&path, &old, &new);
        set_diff(file, &path, &patch, remaining);
        if self.reads.len() < LIMIT || self.reads.contains_key(&path) {
            self.reads.insert(path, (item.seq, new));
        }
    }
}

fn permitted(text: &str) -> bool {
    text.len() <= MAX_PATCH
        && text.lines().take(MAX_LINES + 1).count() <= MAX_LINES
        && !text.contains('\0')
        && !redact_secrets(text).1
}

// A numbered read drops the final line terminator. Recover it only when
// the exact bytes reproduce the host-observed digest at the write.
fn original(text: &str, digest: &str) -> Option<String> {
    if let Some(raw) = matches_bytes(text, digest) {
        return Some(raw);
    }
    let mut numbered = String::new();
    for (index, line) in text.split('\n').enumerate() {
        let (label, content) = line.split_once('\t')?;
        if label != (index + 1).to_string() {
            return None;
        }
        if index > 0 {
            numbered.push('\n');
        }
        numbered.push_str(content);
    }
    matches_bytes(&numbered, digest).or_else(|| {
        numbered.push('\n');
        matches_bytes(&numbered, digest)
    })
}

fn matches_bytes(text: &str, digest: &str) -> Option<String> {
    let lf = normalize_to_lf(text);
    (sha256_hex(text.as_bytes()) == digest
        || sha256_hex(lf.as_bytes()) == digest
        || sha256_hex(lf.replace('\n', "\r\n").as_bytes()) == digest)
        .then_some(lf)
}
