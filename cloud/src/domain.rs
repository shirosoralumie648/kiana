//! The HTTP boundary accepts fixed fields, never device-local paths or tokens
//! as account identifiers. These checks run on the native test target too.
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use kiana_protocol::mesh_sync::relay::MeshCapability;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use url::{Host, Url};

pub fn digest(value: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(value.as_bytes()))
}

pub fn nonce() -> String {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).expect("secure RNG is required");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn user_code() -> String {
    // The browser code is separate from the long polling secret, time-limited
    // and rate-limited per account. Reject the incomplete last bucket.
    loop {
        let mut bytes = [0; 4];
        getrandom::fill(&mut bytes).expect("secure RNG is required");
        let n = u32::from_le_bytes(bytes);
        if n < 4_294_000_000 {
            return format!("KIAN-{:06}", n % 1_000_000);
        }
    }
}

pub fn valid_code(value: &str) -> bool {
    value
        .strip_prefix("KIAN-")
        .is_some_and(|s| s.len() == 6 && s.bytes().all(|c| c.is_ascii_digit()))
}

pub fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    }
}

pub fn valid_id(value: &str) -> bool {
    uuid::Uuid::parse_str(value)
        .is_ok_and(|uuid| uuid.hyphenated().to_string() == value && !uuid.is_nil())
}

pub fn safe_label(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.trim() == s
        && s.chars().count() <= max
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

pub fn valid_alias(s: &str) -> bool {
    safe_label(s, 128) && s != "." && s != ".." && !s.contains(['/', '\\', ':', '\0'])
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Enrollment {
    pub name: String,
    pub os: String,
    pub persistent: bool,
}

impl Enrollment {
    pub fn normalized(self) -> Option<Self> {
        if !self.persistent && self.name.is_empty() && self.os.is_empty() {
            return Some(Self {
                name: "临时会话".into(),
                os: "unknown".into(),
                persistent: false,
            });
        }
        (self.persistent
            && safe_label(&self.name, 64)
            && safe_label(&self.os, 32)
            && self
                .os
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')))
        .then_some(self)
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ceiling {
    pub projects: Vec<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub descriptions: std::collections::BTreeMap<String, String>,
    pub capabilities: Vec<MeshCapability>,
    pub allow_write: bool,
    pub allow_network: bool,
    // 执行者就绪状态。旧客户端不上报这两个字段，缺省按已就绪处理；
    // 未就绪时只上报固定原因类别，不接收本地路径或上游报错原文。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Ceiling {
    pub fn valid(&self) -> bool {
        let readiness_ok = match (self.ready, self.reason.as_deref()) {
            (Some(false), Some(reason)) => kiana_pm_core::reasons::is_readiness_reason(reason),
            (Some(false), None) => false,
            (_, None) => true,
            (_, Some(_)) => false,
        };
        readiness_ok
            && self.projects.len() <= 64
            && self.projects.iter().all(|a| valid_alias(a))
            && self.projects.iter().collect::<BTreeSet<_>>().len() == self.projects.len()
            && self.descriptions.iter().all(|(alias, description)| {
                self.projects.contains(alias)
                    && description.len() <= 256
                    && safe_label(description, 256)
            })
            && self.capabilities.len() <= 4
            && self
                .capabilities
                .iter()
                .enumerate()
                .all(|(i, c)| !self.capabilities[..i].contains(c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_enrollment_never_becomes_a_permanent_device() {
        assert!(!Enrollment::default().normalized().unwrap().persistent);
        let e = Enrollment {
            name: "桌面\u{1b}[0m".into(),
            os: "linux".into(),
            persistent: true,
        };
        assert!(e.normalized().is_none());
        assert!(!valid_code("KIAN-00000a"));
        assert!(valid_code(&user_code()));
        assert_ne!(digest(&nonce()), digest(&nonce()));
    }

    #[test]
    fn approval_expiry_is_a_receipt_reason_only() {
        use kiana_pm_core::reasons::{APPROVAL_EXPIRED, is_known, not_ready_reason};

        assert!(is_known(APPROVAL_EXPIRED));
        assert_eq!(not_ready_reason("device_not_ready:approval_expired"), None);
        assert!(
            !Ceiling {
                ready: Some(false),
                reason: Some(APPROVAL_EXPIRED.into()),
                ..Default::default()
            }
            .valid()
        );
    }

    #[test]
    fn capability_updates_do_not_advertise_local_paths() {
        assert!(Ceiling::default().valid());
        for alias in ["../src", "C:\\src", ".", "..", "/etc", "bad\nvalue"] {
            assert!(
                !Ceiling {
                    projects: vec![alias.into()],
                    ..Default::default()
                }
                .valid()
            );
        }
        assert!(valid_alias("游戏工具"));
        assert!(
            Ceiling {
                ready: Some(false),
                reason: Some(kiana_pm_core::reasons::MODEL_AUTH_FAILED.into()),
                ..Default::default()
            }
            .valid()
        );
        assert!(
            Ceiling {
                ready: Some(true),
                ..Default::default()
            }
            .valid()
        );
        assert!(
            !Ceiling {
                ready: Some(false),
                ..Default::default()
            }
            .valid()
        );
        assert!(
            !Ceiling {
                ready: Some(false),
                reason: Some("上游返回的原始报错".into()),
                ..Default::default()
            }
            .valid()
        );
        assert!(
            !Ceiling {
                reason: Some(kiana_pm_core::reasons::NO_MODEL.into()),
                ..Default::default()
            }
            .valid()
        );
        assert!(valid_id(&uuid::Uuid::new_v4().to_string()));
        assert!(!loopback(
            &Url::parse("https://127.0.0.1.invalid/").unwrap()
        ));
    }
}
