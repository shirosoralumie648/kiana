use kiana_interactive::workbench::operations;

use std::collections::HashSet;

use kiana_session_core::work_protocol::{
    commands::ApprovalRevokeGrant,
    manifest,
    partitions::{DetailKind, DetailRead, DetailReadParams, DetailView, PortfolioParams},
};
use operations::{
    governance::{
        GOVERNANCE_REGISTRY, GovernanceAccess, GovernanceObject as Object, Phase, governance_entry,
    },
    i18n::Locale,
};

#[test]
fn every_d3a_object_registered() {
    let names: HashSet<_> = GOVERNANCE_REGISTRY
        .iter()
        .map(|entry| entry.object.name())
        .collect();
    assert_eq!(GOVERNANCE_REGISTRY.len(), 12);
    assert_eq!(
        names,
        [
            "Profile",
            "Scheduler",
            "Workspace",
            "Integration",
            "Recovery/DeadLetter",
            "Egress/Trust",
            "Audit",
            "Model",
            "Connector",
            "Grants",
            "WorkScopeHeader/ViewerAccess",
            "Portfolio"
        ]
        .into()
    );
}

#[test]
fn unconnected_has_phase_and_public_guide() {
    for (object, phase) in [
        (Object::Profile, Phase::S6),
        (Object::Scheduler, Phase::S6),
        (Object::Workspace, Phase::S5),
        (Object::Integration, Phase::S6),
        (Object::RecoveryDeadLetter, Phase::S5),
        (Object::EgressTrust, Phase::S6),
        (Object::Model, Phase::S6),
        (Object::Connector, Phase::S6),
        (Object::WorkScopeHeaderViewerAccess, Phase::S6),
        (Object::Audit, Phase::S6),
        (Object::Grants, Phase::S3),
    ] {
        let disabled = match governance_entry(object).access {
            GovernanceAccess::Unconnected(disabled)
            | GovernanceAccess::AuditDetail { advanced: disabled }
            | GovernanceAccess::GrantsRevoke { list: disabled } => disabled,
            access => panic!("unexpected registration {access:?}"),
        };
        assert_eq!(disabled.phase, phase);
        let guide = if object == Object::RecoveryDeadLetter {
            "docs/guide/troubleshooting.md#模型fleetwork-和工作流"
        } else {
            "docs/guide/interactive-mode.md#work-工作台"
        };
        assert_eq!(disabled.doc_url, guide);
        assert_eq!(
            disabled.render(Locale::ZhCn),
            format!("未接入 · {} · {guide}", phase.as_str())
        );
        assert_eq!(
            disabled.render(Locale::En),
            format!("Unconnected · {} · {guide}", phase.as_str())
        );
    }
}

#[test]
fn no_fake_buttons() {
    for entry in GOVERNANCE_REGISTRY {
        assert_eq!(
            entry.method().is_some(),
            !matches!(entry.access, GovernanceAccess::Unconnected(_))
        );
        assert_eq!(
            entry.audit_detail("req", "id").is_ok(),
            entry.object == Object::Audit
        );
        assert_eq!(
            entry
                .portfolio(
                    "req",
                    &PortfolioParams {
                        principal_id: None,
                        page: Default::default()
                    }
                )
                .is_ok(),
            entry.object == Object::Portfolio
        );
        let revoke = entry.revoke_grant(
            "req",
            &ApprovalRevokeGrant {
                grant_id: "g1".into(),
                idempotency_key: Some("idem".into()),
            },
        );
        assert_eq!(revoke.is_ok(), entry.object == Object::Grants);
        if let Ok(request) = revoke {
            assert_eq!(request.method, "approval.revoke_grant");
        }
    }
}

#[test]
fn portfolio_readonly() {
    let entry = governance_entry(Object::Portfolio);
    assert_eq!(entry.access, GovernanceAccess::PortfolioRead);
    assert_eq!(
        manifest()["methods"][entry.method().unwrap()]["access"],
        "read"
    );
    assert!(entry.render(Locale::En).join("\n").contains("Read-only"));
}

#[test]
fn audit_detail_read_only() {
    let entry = governance_entry(Object::Audit);
    let wire = entry.audit_detail("r1", "a1").unwrap();
    let params: DetailReadParams = wire.decode_params().unwrap();
    assert_eq!(
        (wire.method.as_str(), params.kind, params.id.as_str()),
        ("detail.read", DetailKind::Audit, "a1")
    );
    assert_eq!(manifest()["methods"][&wire.method]["access"], "read");
    assert!(
        entry
            .render(Locale::En)
            .join("\n")
            .contains("Query / verify / replay: Unconnected · S6")
    );
}

#[test]
fn no_secret_values() {
    let entries = GOVERNANCE_REGISTRY
        .iter()
        .flat_map(|entry| entry.render(Locale::En))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        entries
            .lines()
            .any(|line| line.starts_with("Connector · Unconnected"))
    );
    let record = DetailRead {
        view: DetailView::Audit(serde_json::json!({
            "event_id": "audit-1", "token": "secret-value", "path": "/home/user/file",
            "inputs": {"password": "also-secret"}
        })),
        as_of_seq: 12,
        source_version: "v1".into(),
    };
    let audit = governance_entry(Object::Audit)
        .render_audit_detail(&record, Locale::En)
        .unwrap();
    assert_eq!(audit, "Audit audit-1 · sequence 12 · version v1");
    for unexpected in [
        "credential=",
        "token=",
        "/home/",
        "/tmp/",
        "href=",
        "\x1b",
        "ranking",
        "run-now",
    ] {
        assert!(!entries.contains(unexpected), "{unexpected}");
    }
}
