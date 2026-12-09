use std::collections::{BTreeMap, BTreeSet};
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};

use kiana_policy::RuleDecision;
use kiana_policy::cedar_engine::{
    CedarConfigError, CedarEngine, CedarPrincipal, Context, Entities,
};
use kiana_policy::tool_fence::{
    BoundParameter, CallBudget, CapabilityGrant, CapabilityLedger, ParamProvenance,
    PinnedToolManifest, ToolEffect, ToolFenceError,
};
use serde_json::{Value, json};

#[test]
fn cedar_forbids_override_layered_permits() {
    let engine = CedarEngine::from_policy_text(
        r#"forbid (principal, action, resource == Document::"private");"#,
        r#"
            permit (principal is Subagent, action == Action::"read", resource is Document)
                when { context.approved };
            forbid (principal, action, resource == Document::"archived");
        "#,
        Entities::empty(),
    )
    .unwrap();
    let principal = CedarPrincipal::Subagent("worker".into());
    for (document, decision) in [
        (r#"Document::"private""#, RuleDecision::Deny),
        (r#"Document::"archived""#, RuleDecision::Deny),
        (r#"Document::"shared""#, RuleDecision::Allow),
    ] {
        let result = engine.evaluate(
            &principal,
            r#"Action::"read""#.parse().unwrap(),
            document.parse().unwrap(),
            Context::from_json_value(json!({ "approved": true }), None).unwrap(),
        );
        assert_eq!(result.decision, decision, "{document}");
        assert_eq!(result.determining_policy_ids.len(), 1);
        assert!(result.errors.is_empty());
    }
}

#[test]
fn cedar_rejects_invalid_managed_configuration_and_fails_closed_on_evaluation_error() {
    let configured = CedarEngine::from_policy_text(
        "permit (principal, action, resource);",
        "",
        Entities::empty(),
    );
    assert!(matches!(
        configured,
        Err(CedarConfigError::InvalidManagedPolicies)
    ));
    let engine = CedarEngine::from_policy_text(
        "forbid (principal, action, resource) when { context.blocked };",
        "permit (principal, action, resource);",
        Entities::empty(),
    )
    .unwrap();
    let result = engine.evaluate(
        &CedarPrincipal::LeadAgent("lead".into()),
        r#"Action::"read""#.parse().unwrap(),
        r#"Document::"shared""#.parse().unwrap(),
        Context::empty(),
    );
    assert_eq!(result.decision, RuleDecision::Deny);
    assert_eq!(result.errors.len(), 1);
}

#[test]
fn cedar_keeps_principal_types_distinct_and_denies_without_a_permit() {
    let engine = CedarEngine::from_policy_text(
        "",
        r#"permit (principal == McpServer::"catalog", action, resource);"#,
        Entities::empty(),
    )
    .unwrap();
    for (principal, decision) in [
        (
            CedarPrincipal::McpServer("catalog".into()),
            RuleDecision::Allow,
        ),
        (
            CedarPrincipal::Extension("catalog".into()),
            RuleDecision::Deny,
        ),
        (
            CedarPrincipal::LeadAgent("catalog".into()),
            RuleDecision::Deny,
        ),
        (
            CedarPrincipal::Subagent("catalog".into()),
            RuleDecision::Deny,
        ),
    ] {
        let result = engine.evaluate(
            &principal,
            r#"Action::"read""#.parse().unwrap(),
            r#"Document::"public""#.parse().unwrap(),
            Context::empty(),
        );
        assert_eq!(result.decision, decision, "{principal:?}");
    }
}

fn manifest() -> PinnedToolManifest {
    PinnedToolManifest {
        tool: "publish".into(),
        effect: ToolEffect::ExternalSideEffect,
        sensitive_keys: BTreeSet::from(["destination".into(), "record_id".into()]),
    }
}

fn grant(calls: u32) -> CapabilityGrant {
    let provenance = evidence();
    CapabilityGrant {
        id: "catalog-grant".into(),
        tool: "publish".into(),
        calls,
        bindings: arguments()
            .into_iter()
            .map(|(key, value)| {
                let binding = BoundParameter {
                    value,
                    provenance: provenance[&key].clone(),
                };
                (key, binding)
            })
            .collect(),
    }
}

fn evidence() -> BTreeMap<String, ParamProvenance> {
    BTreeMap::from([
        ("destination".into(), ParamProvenance::UserAttested),
        (
            "record_id".into(),
            ParamProvenance::ToolDerived {
                source_tool: "lookup".into(),
                field: "record_id".into(),
            },
        ),
    ])
}

fn arguments() -> BTreeMap<String, Value> {
    BTreeMap::from([
        ("destination".into(), json!("catalog")),
        ("record_id".into(), json!(37)),
    ])
}

#[test]
fn tool_fence_requires_pinned_effect_and_matching_sensitive_arguments() {
    let ledger = CapabilityLedger::new([manifest()], [grant(1)]).unwrap();
    let mut args = arguments();
    let mut provenance = evidence();
    let effect = ToolEffect::ExternalSideEffect;
    assert!(matches!(
        ledger.reserve("advertised-tool", effect, &args, &provenance),
        Err(ToolFenceError::UnknownTool)
    ));
    assert!(matches!(
        ledger.reserve("publish", ToolEffect::ReadOnly, &args, &provenance),
        Err(ToolFenceError::EffectMismatch)
    ));
    args.insert("destination".into(), json!("other-catalog"));
    assert!(matches!(
        ledger.reserve("publish", effect, &args, &provenance),
        Err(ToolFenceError::NoMatchingCapability)
    ));
    args = arguments();
    provenance.insert("destination".into(), ParamProvenance::Untrusted);
    assert!(matches!(
        ledger.reserve("publish", effect, &args, &provenance),
        Err(ToolFenceError::NoMatchingCapability)
    ));
    provenance = evidence();
    provenance.insert(
        "record_id".into(),
        ParamProvenance::ToolDerived {
            source_tool: "unrelated-tool".into(),
            field: "record_id".into(),
        },
    );
    assert!(matches!(
        ledger.reserve("publish", effect, &args, &provenance),
        Err(ToolFenceError::NoMatchingCapability)
    ));
    provenance.remove("record_id");
    assert!(matches!(
        ledger.reserve("publish", effect, &args, &provenance),
        Err(ToolFenceError::NoMatchingCapability)
    ));
    assert_eq!(
        ledger.budget("catalog-grant").unwrap(),
        CallBudget { free: 1, held: 0 }
    );
}

#[test]
fn tool_fence_rejects_capabilities_with_missing_or_untrusted_bindings() {
    let mut incomplete = grant(1);
    incomplete.bindings.remove("destination");
    assert!(matches!(
        CapabilityLedger::new([manifest()], [incomplete]),
        Err(ToolFenceError::InvalidBindings)
    ));
    let mut untrusted = grant(1);
    untrusted
        .bindings
        .get_mut("destination")
        .unwrap()
        .provenance = ParamProvenance::Untrusted;
    assert!(matches!(
        CapabilityLedger::new([manifest()], [untrusted]),
        Err(ToolFenceError::InvalidBindings)
    ));
}

#[test]
fn tool_fence_releases_cancelled_reservations_and_charges_consumed_calls() {
    let ledger = CapabilityLedger::new([manifest()], [grant(1)]).unwrap();
    let args = arguments();
    let provenance = evidence();
    let effect = ToolEffect::ExternalSideEffect;
    let reserve = || ledger.reserve("publish", effect, &args, &provenance);

    let held = reserve().unwrap();
    assert_eq!(
        ledger.budget("catalog-grant").unwrap(),
        CallBudget { free: 0, held: 1 }
    );
    assert!(matches!(reserve(), Err(ToolFenceError::BudgetExhausted)));
    held.cancel();
    assert_eq!(
        ledger.budget("catalog-grant").unwrap(),
        CallBudget { free: 1, held: 0 }
    );
    drop(reserve().unwrap());
    let dispatched = reserve().unwrap().consume().unwrap();
    assert_eq!(dispatched.tool(), "publish");
    assert_eq!(dispatched.effect(), effect);
    assert_eq!(dispatched.arguments(), &args);
    assert_eq!(
        ledger.budget("catalog-grant").unwrap(),
        CallBudget { free: 0, held: 0 }
    );
    assert!(matches!(reserve(), Err(ToolFenceError::BudgetExhausted)));
}

#[test]
fn tool_fence_cannot_overspend_a_shared_budget_concurrently() {
    let ledger = CapabilityLedger::new([manifest()], [grant(3)]).unwrap();
    let args = arguments();
    let provenance = evidence();
    let start = Barrier::new(8);
    let consumed = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                start.wait();
                match ledger.reserve(
                    "publish",
                    ToolEffect::ExternalSideEffect,
                    &args,
                    &provenance,
                ) {
                    Ok(reservation) => {
                        assert!(reservation.consume().is_ok());
                        consumed.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(error) => assert_eq!(error, ToolFenceError::BudgetExhausted),
                }
            });
        }
    });
    assert_eq!(consumed.load(Ordering::Relaxed), 3);
    assert_eq!(
        ledger.budget("catalog-grant").unwrap(),
        CallBudget { free: 0, held: 0 }
    );
}
