use std::collections::BTreeSet;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::Serialize;

use super::is_portable_sync_text;
use crate::{MemoryError, MemoryResult, ScopePaths};

const MAX_REPOSITORIES: usize = 32;
const MAX_CARD_BYTES: usize = 24_000;
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Cards are short-lived. The receiver uses their observation time to discard stale projections.
pub const ENV_CAPABILITY_CARD_TTL: Duration = Duration::from_secs(5 * 60);

/// This is the current projection contract of the cloud memory guard.
pub const ENV_CAPABILITY_CARD_VERSION: u32 = 1;

/// Host observations for fields that the device capability protocol allows.
pub struct EnvCapabilityInput<'a> {
    pub label: &'a str,
    pub os: &'a str,
    pub arch: &'a str,
    pub has_gpu: bool,
    pub gpu_class: Option<&'a str>,
    pub has_docker: bool,
    pub repos: &'a [RepoCapabilityInput<'a>],
    pub p2p_capable: bool,
    pub online: bool,
    pub last_seen_ms: u64,
}

pub struct RepoCapabilityInput<'a> {
    pub repo_fingerprint: &'a str,
    pub branch: &'a str,
    pub dirty: bool,
}

/// Read-only cloud projection. It is created from host observations rather than memory text
/// and can only be exported while current.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvCapabilityCard(CardFields);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct CardFields {
    device_id: String,
    label: String,
    os: String,
    arch: String,
    has_gpu: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_class: Option<String>,
    has_docker: bool,
    repos: Vec<RepoCapability>,
    p2p_capable: bool,
    online: bool,
    last_seen_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepoCapability {
    repo_fingerprint: String,
    branch: String,
    dirty: bool,
}

impl RepoCapability {
    pub fn repo_fingerprint(&self) -> &str {
        &self.repo_fingerprint
    }

    pub fn branch(&self) -> &str {
        &self.branch
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }
}

impl EnvCapabilityCard {
    /// Projects only the authorized repositories and omits unsafe optional information.
    /// Invalid display descriptions fall back to generic values.
    pub fn project(
        device: &ScopePaths,
        input: EnvCapabilityInput<'_>,
        allowed_repo_fingerprints: &BTreeSet<String>,
    ) -> MemoryResult<Self> {
        let device_id = device
            .device_id()
            .filter(|id| is_safe_device_id(id))
            .ok_or_else(|| {
                MemoryError::InvalidArgument("a device-bound memory scope is required".into())
            })?;
        if input.last_seen_ms > MAX_SAFE_INTEGER {
            return Err(MemoryError::InvalidArgument(
                "invalid capability observation time".into(),
            ));
        }
        let mut distinct_repos = BTreeSet::new();
        let repos = input
            .repos
            .iter()
            .filter(|repo| {
                allowed_repo_fingerprints.contains(repo.repo_fingerprint)
                    && is_repo_fingerprint(repo.repo_fingerprint)
                    && is_safe_branch(repo.branch)
                    && distinct_repos.insert((repo.repo_fingerprint, repo.branch))
            })
            .take(MAX_REPOSITORIES)
            .map(|repo| RepoCapability {
                repo_fingerprint: repo.repo_fingerprint.to_owned(),
                branch: repo.branch.to_owned(),
                dirty: repo.dirty,
            })
            .collect();
        let gpu_class = input
            .gpu_class
            .filter(|name| input.has_gpu && safe_text(name, 64, &DISPLAY_TEXT));
        Ok(Self(CardFields {
            device_id: device_id.to_owned(),
            label: safe_display_or(input.label, 128, "Kiana device"),
            os: safe_display_or(input.os, 48, "unknown"),
            arch: safe_display_or(input.arch, 48, "unknown"),
            has_gpu: input.has_gpu,
            gpu_class: gpu_class.map(str::to_owned),
            has_docker: input.has_docker,
            repos,
            p2p_capable: input.p2p_capable,
            online: input.online,
            last_seen_ms: input.last_seen_ms,
        }))
    }

    pub fn device_id(&self) -> &str {
        &self.0.device_id
    }

    pub fn repositories(&self) -> &[RepoCapability] {
        &self.0.repos
    }

    pub fn is_current_at(&self, now_ms: u64) -> bool {
        now_ms
            .checked_sub(self.0.last_seen_ms)
            .is_some_and(|age| u128::from(age) < ENV_CAPABILITY_CARD_TTL.as_millis())
    }

    /// Produces JSON accepted by the cloud capability-card validator.
    pub fn to_json_at(&self, now_ms: u64) -> MemoryResult<String> {
        if !self.is_current_at(now_ms) {
            return Err(MemoryError::InvalidArgument(
                "capability card is expired or not yet current".into(),
            ));
        }
        let value = serde_json::to_value(&self.0).expect("capability card fields are JSON values");
        let json = kiana_json::js_object::stringify(&value);
        if json.len() > MAX_CARD_BYTES {
            return Err(MemoryError::InvalidArgument(
                "capability card exceeds its size limit".into(),
            ));
        }
        Ok(json)
    }
}

pub(super) fn is_safe_device_id(id: &str) -> bool {
    DEVICE_ID.is_match(id) && !has_sensitive_text(id) && is_portable_sync_text(id)
}

pub(crate) fn is_repo_fingerprint(id: &str) -> bool {
    is_safe_device_id(id)
        || id.strip_prefix("sha256:").is_some_and(|hash| {
            hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

fn safe_display_or(value: &str, max_len: usize, fallback: &str) -> String {
    if safe_text(value, max_len, &DISPLAY_TEXT) {
        value.to_owned()
    } else {
        fallback.to_owned()
    }
}

fn is_safe_branch(value: &str) -> bool {
    safe_text(value, 256, &BRANCH_TEXT)
        && !value.contains("..")
        && !value.ends_with('.')
        && value
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

fn safe_text(value: &str, max_len: usize, allowed: &Regex) -> bool {
    value == value.trim()
        && value.encode_utf16().count() <= max_len
        && allowed.is_match(value)
        && !value
            .chars()
            .any(|ch| matches!(ch, '\u{ff00}'..='\u{ffef}'))
        && !has_sensitive_text(value)
        && is_portable_sync_text(value)
}

pub(crate) fn has_sensitive_text(value: &str) -> bool {
    CREDENTIAL.is_match(value)
        || PRIVATE_HOST.is_match(value)
        || IPV4.captures_iter(value).any(|capture| {
            let [a, b, c, d] = capture.extract().1;
            let (Ok(a), Ok(b), Ok(_), Ok(_)) = (
                a.parse::<u8>(),
                b.parse::<u8>(),
                c.parse::<u8>(),
                d.parse::<u8>(),
            ) else {
                return true;
            };
            matches!(
                (a, b),
                (0 | 10 | 127, _)
                    | (100, 64..=127)
                    | (169, 254)
                    | (172, 16..=31)
                    | (192, 168)
                    | (198, 18..=19)
            )
        })
}

static DEVICE_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$").expect("valid device ID pattern")
});
static DISPLAY_TEXT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{M}0-9 ._()+-]+$").expect("valid display pattern"));
static BRANCH_TEXT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{M}0-9._+/-]+$").expect("valid branch pattern"));
static PRIVATE_HOST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[\s(/])localhost(?:[.\s/)]|$)|\.(?:local|localdomain|lan|internal|corp|home|intranet)(?:[\s/)]|$)",
    ).expect("valid private host pattern")
});
static IPV4: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})")
        .expect("valid IP address pattern")
});
static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[^\p{L}\p{N}])(?:(?:sk[-_]|gh[pousr]_|github_pat_|glpat-|xox[baprs]-|hf_|npm_|pypi-)[\w-]{8,}|(?:akia|asia)[a-z0-9]{16}|aiza[\w-]{35}|eyj[\w-]+\.eyj[\w-]+\.[\w-]+|bearer\s+\S+|[a-z_][a-z0-9_]*_(?:key|secret|token|password|proxy)\s+\S)",
    ).expect("valid credential pattern")
});
