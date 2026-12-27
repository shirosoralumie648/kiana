//! 手机接续的线格式：云中继 ↔ 桌面（kiana-coding-agent）之间的明文控制帧和密文信封。
//!
//! 手机→桌面的 `cmd` 帧和桌面→手机的 `event` 帧里只有信封是加密的；
//! `offline` / `revoked` / `ping` / `pong` / `ack` / `claimed` 是明文控制帧。

use super::e2ee::Envelope;
use serde_json::json;

#[derive(Clone, Debug)]
pub enum Incoming {
    Claimed {
        phone_pub_b64: String,
        expires_at: Option<u64>,
    },
    Cmd {
        seq: u64,
        client_id: String,
        kind: String,
        envelope: Envelope,
    },
    Ack,
    Revoked,
    Pong,
    Offline,
    Resync {
        after_seq: u64,
    },
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhoneApproval {
    Once,
    Ticket,
    Deny { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhoneCommand {
    Send(String),
    Approve {
        approval_id: String,
        choice: PhoneApproval,
    },
    Stop,
}

pub fn event_frame(pair_id: &str, seq: u64, kind: &str, envelope: &Envelope) -> String {
    kiana_json::stringify_native(&json!({
        "t": "event",
        "pair_id": pair_id,
        "seq": seq,
        "kind": kind,
        "envelope": envelope.to_value(),
    }))
}

pub fn ack_frame(seq: u64) -> String {
    kiana_json::stringify_native(&json!({"t": "ack", "seq": seq}))
}

pub fn parse(text: &str) -> Incoming {
    let Ok(value) = kiana_json::parse(text) else {
        return Incoming::Other;
    };
    match value.get("t").and_then(|v| v.as_str()) {
        Some("claimed") => match value.get("phone_pub_b64").and_then(|v| v.as_str()) {
            Some(phone_pub_b64) => Incoming::Claimed {
                phone_pub_b64: phone_pub_b64.to_string(),
                expires_at: value.get("expires_at").and_then(|v| v.as_u64()),
            },
            None => Incoming::Other,
        },
        Some("cmd") => {
            let Some(seq) = value.get("seq").and_then(|v| v.as_u64()) else {
                return Incoming::Other;
            };
            let Some(envelope) = value.get("envelope").and_then(Envelope::from_value) else {
                return Incoming::Other;
            };
            if envelope.aad_seq != seq {
                return Incoming::Other;
            }
            let client_id = value
                .get("client_id")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let kind = value
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            Incoming::Cmd {
                seq,
                client_id,
                kind,
                envelope,
            }
        }
        Some("ack") => Incoming::Ack,
        Some("revoked") => Incoming::Revoked,
        Some("pong") => Incoming::Pong,
        Some("offline") => Incoming::Offline,
        Some("resync") => Incoming::Resync {
            after_seq: value.get("after_seq").and_then(|v| v.as_u64()).unwrap_or(0),
        },
        _ => Incoming::Other,
    }
}

pub fn parse_command(plaintext: &[u8]) -> Option<PhoneCommand> {
    let text = std::str::from_utf8(plaintext).ok()?;
    let value = kiana_json::parse(text).ok()?;
    match value.get("type").and_then(|v| v.as_str())? {
        "send" => {
            let text = value.get("text").and_then(|v| v.as_str())?;
            Some(PhoneCommand::Send(text.to_string()))
        }
        "approve" => {
            let approval_id = value.get("approval_id").and_then(|v| v.as_str())?;
            let choice = match value.get("decision").and_then(|v| v.as_str())? {
                "allow_once" | "allow" => PhoneApproval::Once,
                "allow_ticket" => PhoneApproval::Ticket,
                "deny" => PhoneApproval::Deny {
                    reason: value
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|reason| !reason.is_empty())
                        .unwrap_or("在手机上拒绝")
                        .to_string(),
                },
                _ => return None,
            };
            Some(PhoneCommand::Approve {
                approval_id: approval_id.to_string(),
                choice,
            })
        }
        "stop" => Some(PhoneCommand::Stop),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_command_payloads() {
        assert_eq!(
            parse_command("{\"type\":\"send\",\"text\":\"你好\"}".as_bytes()),
            Some(PhoneCommand::Send("你好".into()))
        );
        assert_eq!(
            parse_command(br#"{"type":"approve","approval_id":"a1","decision":"allow_once"}"#),
            Some(PhoneCommand::Approve {
                approval_id: "a1".into(),
                choice: PhoneApproval::Once,
            })
        );
        assert_eq!(
            parse_command(br#"{"type":"approve","approval_id":"a1","decision":"allow_ticket"}"#),
            Some(PhoneCommand::Approve {
                approval_id: "a1".into(),
                choice: PhoneApproval::Ticket,
            })
        );
        assert_eq!(
            parse_command(br#"{"type":"approve","approval_id":"a1","decision":"deny"}"#),
            Some(PhoneCommand::Approve {
                approval_id: "a1".into(),
                choice: PhoneApproval::Deny {
                    reason: "在手机上拒绝".into()
                },
            })
        );
        assert_eq!(
            parse_command(
                r#"{"type":"approve","approval_id":"a1","decision":"deny","reason":"不要"}"#
                    .as_bytes()
            ),
            Some(PhoneCommand::Approve {
                approval_id: "a1".into(),
                choice: PhoneApproval::Deny {
                    reason: "不要".into()
                },
            })
        );
        assert_eq!(
            parse_command(br#"{"type":"approve","approval_id":"a1","decision":"yes"}"#),
            None
        );
        assert_eq!(
            parse_command(br#"{"type":"stop"}"#),
            Some(PhoneCommand::Stop)
        );
        assert_eq!(parse_command(b"not json"), None);
    }

    #[test]
    fn parses_incoming_frames() {
        assert!(matches!(parse("{\"t\":\"pong\"}"), Incoming::Pong));
        assert!(matches!(parse("{\"t\":\"revoked\"}"), Incoming::Revoked));
        assert!(matches!(parse("{\"t\":\"offline\"}"), Incoming::Offline));
        assert!(matches!(
            parse("{\"t\":\"resync\"}"),
            Incoming::Resync { after_seq: 0 }
        ));
        assert!(matches!(
            parse("{\"t\":\"resync\",\"after_seq\":7}"),
            Incoming::Resync { after_seq: 7 }
        ));
        assert!(matches!(parse("{\"t\":\"ack\",\"seq\":3}"), Incoming::Ack));
        assert!(matches!(
            parse("{\"t\":\"claimed\",\"pair_id\":\"p\",\"phone_pub_b64\":\"abc\"}"),
            Incoming::Claimed { .. }
        ));
        assert!(matches!(parse("{\"t\":\"other\"}"), Incoming::Other));
        assert!(matches!(parse("not json"), Incoming::Other));
    }

    #[test]
    fn rejects_cmd_when_aad_seq_does_not_match() {
        let envelope = Envelope {
            algorithm: super::super::e2ee::ALGORITHM.into(),
            ephemeral_pub_b64: "x".into(),
            nonce_b64: "y".into(),
            ciphertext_b64: "z".into(),
            aad_seq: 2,
        };
        let text = kiana_json::stringify_native(&json!({
            "t": "cmd", "pair_id": "p", "seq": 1, "client_id": "c", "kind": "send",
            "envelope": envelope.to_value(),
        }));
        assert!(matches!(parse(&text), Incoming::Other));
    }
}
