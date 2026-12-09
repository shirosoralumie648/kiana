use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use kiana_policy::cedar_engine::CedarPrincipal;
use kiana_policy::oap_passport::{
    OAP_TOOL_AUDIENCE, OapClaims, OapPassport, OapScope, PassportStatus,
};
use kiana_policy::{
    ActionKind, PermissionEngine, PermissionFlags, PermissionMode, PermissionRequest,
};
use serde_json::{Value, json};

fn engine(cwd: &Path, mode: &str, authorization: Option<Value>) -> PermissionEngine {
    let mut settings = json!({"mode": mode, "allow": ["write"]});
    if let Some(authorization) = authorization {
        settings["authorization"] = authorization;
    }
    PermissionEngine::from_settings_and_flags(cwd, Some(&settings), &PermissionFlags::default())
        .unwrap()
}

fn request(cwd: &Path, tool: &str, file: &str) -> PermissionRequest {
    PermissionRequest::from_tool_call(tool, &json!({"path": file}), cwd)
}

#[test]
fn cedar_forbid_vetoes_permits_bypass_and_cached_approvals() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let target = cwd.join("restricted.txt").to_str().unwrap().to_owned();
    let restrict_path = format!(
        "forbid (principal, action, resource) when {{ context.paths.contains({}) }};",
        kiana_json::stringify(&Value::String(target)),
    );
    let policy_file = cwd.join("policy.cedar");
    std::fs::write(&policy_file, &restrict_path).unwrap();
    let engine = engine(
        cwd,
        "bypass",
        Some(json!({
            "cedar": {
                "managedForbidsFile": policy_file,
                "policy": "permit (principal, action, resource);"
            }
        })),
    );
    let restricted = request(cwd, "write", "restricted.txt");
    engine.record_session_allow(&restricted);
    let decision = engine.evaluate(&restricted);
    assert!(decision.is_deny(), "{decision:?}");
    assert!(decision.reason().contains("Cedar policy forbids"));
    assert!(decision.reason().contains("policy0"));
    assert!(
        engine
            .evaluate(&request(cwd, "write", "normal.txt"))
            .is_allow()
    );
}

#[test]
fn cedar_uses_host_principal_action_resource_and_context() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let engine = engine(
        cwd,
        "bypass",
        Some(json!({
            "principal": "reader",
            "cedar": {"policy": r#"
                permit (principal == LeadAgent::"reader", action == Action::"read", resource == Tool::"read")
                    when { context.builtin };
                forbid (principal, action, resource == Tool::"read") when { context.network };
            "#}
        })),
    );
    assert!(
        engine
            .evaluate(&request(cwd, "read", "normal.txt"))
            .is_allow()
    );
    let other = engine.evaluate(&request(cwd, "write", "normal.txt"));
    assert!(other.is_deny());
    assert!(other.reason().contains("no matching permit"));
    let mut read = request(cwd, "read", "normal.txt");
    read.network = true;
    assert!(
        engine
            .evaluate(&read)
            .reason()
            .contains("Cedar policy forbids")
    );
}

#[test]
fn managed_forbids_only_preserve_legacy_decisions_and_hold_permissions_open() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let settings = json!({
        "mode": "off",
        "authorization": {
            "cedar": {"managedForbids": r#"forbid (principal, action, resource == Tool::"write");"#}
        }
    });
    assert!(!PermissionEngine::configuration_disables(
        cwd,
        Some(&settings)
    ));
    let engine = PermissionEngine::from_settings_and_flags(
        cwd,
        Some(&settings),
        &PermissionFlags {
            mode: Some(PermissionMode::BypassPermissions),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(engine.evaluate(&request(cwd, "write", "x")).is_deny());
    assert!(engine.evaluate(&request(cwd, "read", "x")).is_allow());
}

#[test]
fn malformed_or_unavailable_config_and_evaluation_errors_deny() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let req = request(cwd, "write", "x");
    assert!(engine(cwd, "bypass", None).evaluate(&req).is_allow());
    for authorization in [
        Value::Null,
        json!({"cedar": {"policy": "permit (principal, action, resource);"}, "oap": null}),
        json!({"cedar": {"policy": "not Cedar"}}),
        json!({"cedar": {"policyFile": cwd.join("missing.cedar")}}),
        json!({"cedar": {"managedForbids": "permit (principal, action, resource);"}}),
        json!({"cedar": {"policy": "", "policyFile": "policy.cedar"}}),
        json!({"oap": {"trustedIssuers": {"issuer": "not a key"}}}),
    ] {
        let engine = engine(cwd, "bypass", Some(authorization));
        assert!(engine.evaluate(&req).is_deny());
        assert_eq!(
            engine.rule_diagnostics()[0].code,
            "invalid-tool-authorization"
        );
    }
    let engine = engine(
        cwd,
        "bypass",
        Some(json!({"cedar": {
            "policy": "permit (principal, action, resource);",
            "managedForbids": "forbid (principal, action, resource) when { context.missing };"
        }})),
    );
    assert!(
        engine
            .evaluate(&req)
            .reason()
            .contains("Cedar policy evaluation failed")
    );
}

#[test]
fn file_without_a_trusted_configuration_origin_cannot_load_from_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    std::fs::write(
        cwd.join("project.cedar"),
        "permit (principal, action, resource);",
    )
    .unwrap();
    let engine = engine(
        cwd,
        "bypass",
        Some(json!({"cedar": {"policyFile": "project.cedar"}})),
    );
    assert!(engine.evaluate(&request(cwd, "write", "x")).is_deny());
    assert!(
        engine.rule_diagnostics()[0]
            .message
            .contains("absolute host path")
    );
}

fn claims() -> OapClaims {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    OapClaims {
        issuer: "security".to_owned(),
        principal: CedarPrincipal::LeadAgent("reader".to_owned()),
        audience: OAP_TOOL_AUDIENCE.to_owned(),
        issued_at: now - 60,
        expires_at: now + 60,
        status: PassportStatus::Active,
        scopes: vec![OapScope {
            action: ActionKind::Read,
            tool: "read".to_owned(),
        }],
    }
}

fn oap_settings(passport: Value, trusted_key: &SigningKey) -> Value {
    json!({
        "principal": "reader",
        "cedar": {
            "policy": r#"permit (principal == LeadAgent::"reader", action, resource);"#
        },
        "oap": {
            "passport": passport,
            "trustedIssuers": { "security": hex::encode(trusted_key.verifying_key().as_bytes()) },
        }
    })
}

#[test]
fn passport_and_cedar_bind_the_same_principal_and_exact_tool_scope() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let key = SigningKey::from_bytes(&[17; 32]);
    let passport = serde_json::to_value(OapPassport::sign(&key, claims()).unwrap()).unwrap();
    let mut authorization = oap_settings(passport.clone(), &key);
    let passport_file = cwd.join("signed.json");
    std::fs::write(&passport_file, kiana_json::stringify(&passport)).unwrap();
    authorization["oap"]
        .as_object_mut()
        .unwrap()
        .shift_remove("passport");
    authorization["oap"]["passportFile"] = json!(passport_file);
    let engine = engine(cwd, "bypass", Some(authorization));
    let read = request(cwd, "read", "x");
    assert!(engine.evaluate(&read).is_allow());
    assert!(
        engine
            .evaluate(&request(cwd, "find", "x"))
            .reason()
            .contains("scope")
    );
    let overridden = PermissionRequest::from_tool_call_with("read", &json!({}), cwd, false);
    assert!(engine.evaluate(&overridden).reason().contains("scope"));

    let mut child = PermissionEngine::new(engine.policy());
    child.inherit_tool_authorization(&engine, CedarPrincipal::Subagent("reader".to_owned()));
    assert!(child.evaluate(&read).reason().contains("principal"));
    assert!(
        child
            .with_policy_snapshot(child.policy())
            .evaluate(&read)
            .is_deny()
    );
}

#[test]
fn forged_expired_and_inapplicable_passports_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let key = SigningKey::from_bytes(&[17; 32]);
    let other_key = SigningKey::from_bytes(&[18; 32]);
    let current = claims();
    let cases = [
        (
            OapClaims {
                issuer: "unknown".into(),
                ..current.clone()
            },
            &key,
            "issuer",
        ),
        (current.clone(), &other_key, "signature"),
        (
            OapClaims {
                expires_at: current.issued_at + 1,
                ..current.clone()
            },
            &key,
            "expired",
        ),
        (
            OapClaims {
                issued_at: current.expires_at,
                expires_at: current.expires_at + 60,
                ..current.clone()
            },
            &key,
            "validity",
        ),
        (
            OapClaims {
                audience: "different".into(),
                ..current.clone()
            },
            &key,
            "audience",
        ),
        (
            OapClaims {
                principal: CedarPrincipal::LeadAgent("other".into()),
                ..current.clone()
            },
            &key,
            "principal",
        ),
        (
            OapClaims {
                status: PassportStatus::Revoked,
                ..current.clone()
            },
            &key,
            "status",
        ),
        (
            OapClaims {
                scopes: vec![],
                ..current.clone()
            },
            &key,
            "claims",
        ),
    ];
    for (claims, signer, reason) in cases {
        let passport = serde_json::to_value(OapPassport::sign(signer, claims).unwrap()).unwrap();
        let engine = engine(cwd, "bypass", Some(oap_settings(passport, &key)));
        let decision = engine.evaluate(&request(cwd, "read", "x"));
        assert!(decision.is_deny());
        assert!(decision.reason().contains(reason), "{decision:?}");
    }
    let mut tampered = serde_json::to_value(OapPassport::sign(&key, current).unwrap()).unwrap();
    tampered["claims"]["scopes"] = json!([{"action":"write","tool":"write"}]);
    let engine = engine(cwd, "bypass", Some(oap_settings(tampered, &key)));
    assert!(
        engine
            .evaluate(&request(cwd, "write", "x"))
            .reason()
            .contains("signature")
    );
}
