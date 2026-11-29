use kiana_interactive::workbench::operations;

use kiana_session_core::work_protocol::{
    commands::{WorkCommand, WorkCommandRequest},
    errors::ErrorCode,
    partitions::{BudgetNode, BudgetSnapshot, BudgetThreshold},
};
use operations::{
    WriteTarget,
    budget::{
        BudgetAction, BudgetDetails, BudgetPanel, LedgerAmounts, RESERVATION_TTL_MS,
        RemainingSource, VERIFICATION_RESERVE_PERCENT,
    },
    i18n::Locale,
};

fn snapshot() -> BudgetSnapshot {
    fn node(id: &str, used: u64, limit: u64, children: Vec<BudgetNode>) -> BudgetNode {
        BudgetNode {
            budget_id: id.into(),
            used_micro_usd: used,
            limit_micro_usd: Some(limit),
            threshold: BudgetThreshold::for_usage(used, Some(limit)).into(),
            children,
        }
    }
    BudgetSnapshot {
        work_uid: "w1".into(),
        root: node(
            "root",
            8_000,
            10_000,
            vec![node("run", 5_000, 10_000, vec![])],
        ),
    }
}

fn blocked() -> BudgetDetails<'static> {
    BudgetDetails {
        blocked: true,
        ..BudgetDetails::default()
    }
}

#[test]
fn micro_usd_integer() {
    let budget = snapshot();
    let output = BudgetPanel::new(Some(&budget), blocked()).render(Locale::En);
    assert!(output.contains("used 8000 / limit 10000"));
    assert!(output.contains("Warning: 0.5"));
    assert!(output.contains("Warning: 0.8"));
    assert!(!output.contains("8000.0"));
    assert_eq!(
        BudgetPanel::new(None, blocked()).render(Locale::En),
        "Unknown"
    );
}

#[test]
fn tightest_ancestor() {
    let budget = snapshot();
    let mut details = blocked();
    details.amounts.insert(
        "root",
        LedgerAmounts {
            verification_reserve_micro_usd: 1_500,
            in_flight_micro_usd: 500,
            settled_micro_usd: 8_100,
        },
    );
    let panel = BudgetPanel::new(Some(&budget), details);
    let remaining = panel.effective_remaining("run").unwrap();
    assert_eq!(
        (remaining.micro_usd, remaining.budget_id, remaining.source),
        (1_400, "root", RemainingSource::SettledAndInFlight)
    );
    assert!(panel.effective_remaining("missing").is_none());
}

#[test]
fn reserve_15() {
    let budget = snapshot();
    let mut details = blocked();
    details.amounts.insert(
        "root",
        LedgerAmounts {
            verification_reserve_micro_usd: 1_500,
            in_flight_micro_usd: 200,
            settled_micro_usd: 7_800,
        },
    );
    let panel = BudgetPanel::new(Some(&budget), details);
    let text = panel.render(Locale::En);
    assert_eq!(VERIFICATION_RESERVE_PERCENT, 15);
    assert!(panel.can_quote_reservation("root", 500));
    assert!(!panel.can_quote_reservation("root", 501));
    assert!(!panel.can_quote_reservation("run", 1));
    assert!(text.contains("15% (protected): 1500 μUSD"));
    assert!(text.contains("In flight 200 μUSD · settled 7800 μUSD"));
    assert!(text.contains("Release reservation: Unconnected · S5"));
    assert!(!text.contains("Attention"));
}

#[test]
fn degradation_0_6() {
    let budget = snapshot();
    for level in 0..=7 {
        let panel = BudgetPanel::new(
            Some(&budget),
            BudgetDetails {
                degradation: Some(level),
                ..blocked()
            },
        );
        let expected = if level <= 6 {
            level.to_string()
        } else {
            "Unknown".into()
        };
        assert!(
            panel
                .render(Locale::En)
                .contains(&format!("Budget degradation: {expected}"))
        );
    }
}

#[test]
fn reservation_ttl_120s() {
    assert_eq!(RESERVATION_TTL_MS, 120_000);
    let budget = snapshot();
    assert!(
        BudgetPanel::new(Some(&budget), blocked())
            .render(Locale::En)
            .contains("reservation TTL 120s")
    );
}

#[test]
fn budget_blocked_actions() {
    let mut budget = snapshot();
    budget.work_uid = "w1".into();
    let target = WriteTarget {
        work_uid: "w1",
        revision: 7,
        owner_epoch: 2,
    };
    let panel = BudgetPanel::new(Some(&budget), blocked());
    for (action, command, amount) in [
        (
            BudgetAction::TemporaryTopUp,
            WorkCommand::BudgetTopupTemporary,
            Some(1),
        ),
        (
            BudgetAction::PermanentTopUp,
            WorkCommand::BudgetTopupPermanent,
            Some(2),
        ),
        (
            BudgetAction::AcceptPartial,
            WorkCommand::BudgetAcceptPartial,
            None,
        ),
        (BudgetAction::Wait, WorkCommand::BudgetWait, None),
    ] {
        let confirmation = panel.prepare(target, action).unwrap();
        assert_eq!(confirmation.target(), target);
        if action == BudgetAction::AcceptPartial {
            assert!(confirmation.label(Locale::En).contains("Unverified"));
        }
        let wire = confirmation.confirm("r1", "idem", amount).unwrap();
        assert_eq!(wire.method, "work.command");
        let params: WorkCommandRequest = wire.decode_params().unwrap();
        assert_eq!(params.command, command);
        assert_eq!(params.expected_revision, Some(7));
        assert_eq!(params.expected_owner_epoch, Some(2));
        assert_eq!(params.idempotency_key, "idem");
        assert_eq!(params.payload["amount_micro_usd"].as_u64(), amount);
        panel.prepare(target, action).unwrap().cancel();
    }
    assert_eq!(
        panel
            .prepare(target, BudgetAction::TemporaryTopUp)
            .unwrap()
            .confirm("r2", "idem", Some(0)),
        Err(ErrorCode::InvalidParams)
    );
    assert_eq!(panel.effective_remaining("root").unwrap().micro_usd, 2_000);
    let normal = BudgetPanel::new(Some(&budget), BudgetDetails::default());
    assert!(normal.action_labels(Locale::En).is_empty());
    assert_eq!(
        normal.prepare(target, BudgetAction::Wait).err(),
        Some(ErrorCode::CapabilityDenied)
    );
}

#[test]
fn exhausted_cancelled_partial() {
    let mut budget = snapshot();
    budget.root.used_micro_usd = 10_000;
    budget.root.threshold = BudgetThreshold::Exhausted.into();
    let panel = BudgetPanel::new(
        Some(&budget),
        BudgetDetails {
            exhausted_partial: true,
            ..blocked()
        },
    );
    assert_eq!(panel.effective_remaining("run").unwrap().micro_usd, 0);
    let output = panel.render(Locale::En);
    assert!(output.contains("Cancelled{BudgetExhausted} · Partial"));
    assert!(!output.contains("Failed"));
}
