use std::collections::BTreeSet;

use kiana_session::work_d0::intent::{
    Constraint, GoalContract, IntentChange, IntentEdit, IntentError, SummarizerProjection,
    Tombstone, VersionedClause,
};
use kiana_session::work_d0::{ClauseId, ConfirmationRef, IntentRevision, canonical_json_string};
use serde::{Deserialize, Serialize};
use serde_json::json;

fn id(value: &str) -> ClauseId {
    ClauseId::new(value).unwrap()
}

fn clause(name: &str, text: &str) -> VersionedClause {
    VersionedClause::Clause {
        id: id(name),
        text: text.into(),
    }
}

fn must_not(name: &str, text: &str) -> VersionedClause {
    VersionedClause::MustNot {
        id: id(name),
        text: text.into(),
    }
}

fn change(expected: u64, confirmation: &str, edit: IntentEdit) -> IntentChange {
    IntentChange {
        expected: IntentRevision(expected),
        confirmation: ConfirmationRef(confirmation.into()),
        edit,
    }
}

fn commit(contract: &mut GoalContract, edit: IntentEdit) {
    let expected = contract.revision();
    let next = expected.next().unwrap();
    let confirmation = format!("confirm-{}", next.0);
    assert_eq!(
        contract.apply_change(change(expected.0, &confirmation, edit)),
        Ok(next)
    );
}

fn canonical(value: &impl Serialize) -> String {
    canonical_json_string(&serde_json::to_value(value).unwrap())
}

#[test]
fn work_d0_intent_add_delete_replace_advance_revision_and_record_tombstones() {
    let mut contract = GoalContract::default();
    assert_eq!(contract.revision(), IntentRevision::ZERO);

    commit(
        &mut contract,
        IntentEdit::Add {
            clause: clause("draft", "Draft the output"),
        },
    );
    commit(
        &mut contract,
        IntentEdit::Add {
            clause: must_not("protect-config", "Keep the config"),
        },
    );
    assert_eq!(
        contract.clauses()[&id("draft")].introduced_at,
        IntentRevision(1)
    );
    assert_eq!(
        contract.must_not()[&id("protect-config")].introduced_at,
        IntentRevision(2)
    );

    commit(
        &mut contract,
        IntentEdit::Replace {
            target: id("draft"),
            next: must_not("protect-state", "Keep the state"),
        },
    );
    commit(
        &mut contract,
        IntentEdit::Replace {
            target: id("protect-config"),
            next: clause("output", "Write the output"),
        },
    );
    assert!(!contract.clauses().contains_key(&id("draft")));
    assert!(!contract.must_not().contains_key(&id("protect-config")));
    assert_eq!(
        contract.must_not()[&id("protect-state")].introduced_at,
        IntentRevision(3)
    );
    assert_eq!(
        contract.clauses()[&id("output")].introduced_at,
        IntentRevision(4)
    );

    for target in ["protect-state", "output"] {
        commit(&mut contract, IntentEdit::Delete { target: id(target) });
    }
    assert_eq!(contract.revision(), IntentRevision(6));
    assert!(contract.clauses().is_empty());
    assert!(contract.must_not().is_empty());
    assert_eq!(
        contract.retired_ids(),
        &BTreeSet::from([
            id("draft"),
            id("protect-config"),
            id("protect-state"),
            id("output")
        ])
    );
    assert_eq!(contract.tombstones().len(), 4);
    for (retired, at, replaced_by) in [
        ("draft", 3, Some("protect-state")),
        ("protect-config", 4, Some("output")),
        ("protect-state", 5, None),
        ("output", 6, None),
    ] {
        assert_eq!(
            contract.tombstones()[&id(retired)],
            Tombstone {
                retired: id(retired),
                at: IntentRevision(at),
                replaced_by: replaced_by.map(id),
            }
        );
    }
}

#[test]
fn work_d0_intent_rejects_stale_revision_replay_and_retired_id_reuse() {
    let mut contract = GoalContract::default();
    commit(
        &mut contract,
        IntentEdit::Add {
            clause: clause("original", "Original"),
        },
    );
    let serialized = canonical(&contract);
    let mut contract: GoalContract =
        serde_json::from_value(kiana_json::parse(&serialized).unwrap()).unwrap();
    let before = contract.clone();
    let delete = IntentEdit::Delete {
        target: id("original"),
    };
    let invalid_replace = IntentEdit::Replace {
        target: id("original"),
        next: must_not("invalid", " \n\t"),
    };
    for (input, error) in [
        (
            change(0, "confirm-2", delete.clone()),
            IntentError::RevisionMismatch {
                expected: IntentRevision(0),
                actual: IntentRevision(1),
            },
        ),
        (
            change(1, " \t", delete.clone()),
            IntentError::MissingConfirmation,
        ),
        (
            change(1, "confirm-1", delete.clone()),
            IntentError::ReplayedConfirmation,
        ),
        (
            change(1, "confirm-2", invalid_replace),
            IntentError::InvalidClauseText,
        ),
        (
            change(
                1,
                "confirm-2",
                IntentEdit::Delete {
                    target: ClauseId(" original".into()),
                },
            ),
            IntentError::InvalidClauseId,
        ),
        (
            change(
                1,
                "confirm-2",
                IntentEdit::Replace {
                    target: id("original"),
                    next: VersionedClause::Clause {
                        id: ClauseId(String::new()),
                        text: "Replacement".into(),
                    },
                },
            ),
            IntentError::InvalidClauseId,
        ),
    ] {
        assert_eq!(contract.apply_change(input), Err(error));
        assert_eq!(contract, before);
    }
    commit(&mut contract, delete.clone());
    let before = contract.clone();
    assert_eq!(
        contract.apply_change(change(2, "confirm-3", delete)),
        Err(IntentError::TargetNotFound(id("original")))
    );
    assert_eq!(
        contract.apply_change(change(
            2,
            "confirm-3",
            IntentEdit::Add {
                clause: must_not("original", "Attempted reuse"),
            },
        )),
        Err(IntentError::RetiredClauseIdReused(id("original")))
    );
    assert_eq!(contract, before);
}

#[test]
fn work_d0_intent_shared_id_space_between_clauses_and_must_not() {
    let mut contract = GoalContract::default();
    for clause in [clause("ordinary", "Goal"), must_not("constraint", "Limit")] {
        commit(&mut contract, IntentEdit::Add { clause });
    }
    let before = contract.clone();
    for (edit, name) in [
        (
            IntentEdit::Add {
                clause: must_not("ordinary", "Limit"),
            },
            "ordinary",
        ),
        (
            IntentEdit::Add {
                clause: clause("constraint", "Goal"),
            },
            "constraint",
        ),
        (
            IntentEdit::Replace {
                target: id("ordinary"),
                next: must_not("ordinary", "Same ID as target"),
            },
            "ordinary",
        ),
        (
            IntentEdit::Replace {
                target: id("ordinary"),
                next: must_not("constraint", "Active ID from the other map"),
            },
            "constraint",
        ),
    ] {
        assert_eq!(
            contract.apply_change(change(2, "confirm-3", edit)),
            Err(IntentError::DuplicateClauseId(id(name)))
        );
        assert_eq!(contract, before);
    }
}

#[test]
fn work_d0_intent_must_not_verbatim_projection_never_leaks_canary_to_summarizer_input_or_recovery()
{
    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct RecoveryFixture {
        input: SummarizerProjection,
    }

    let raw = " \t保留 MUST_NOT_CANARY\r\n\"verbatim\" ";
    let mut contract = GoalContract::default();
    for clause in [
        must_not("z-restricted-id", raw),
        must_not("a-restricted-id", "Another constraint"),
        clause("ordinary-id", "ORDINARY_RAW_CANARY"),
    ] {
        commit(&mut contract, IntentEdit::Add { clause });
    }

    let projection = contract.project_must_not_verbatim();
    let ids: Vec<_> = projection
        .constraints
        .iter()
        .map(|item| item.id.as_str())
        .collect();
    assert_eq!(ids, ["a-restricted-id", "z-restricted-id"]);
    assert_eq!(projection.constraints[1].text().as_bytes(), raw.as_bytes());
    let serialized = kiana_json::parse(&canonical(&projection)).unwrap();
    assert_eq!(serialized["constraints"][1]["text"], raw);
    assert!(
        serde_json::from_value::<Constraint>(json!({
            "id": "blank", "text": " \t", "introducedAt": 1,
        }))
        .is_err()
    );

    let input = contract.summarizer_input_projection();
    let input_json = canonical(&input);
    let fixture = RecoveryFixture { input };
    let fixture_json = canonical(&fixture);
    let recovered: RecoveryFixture =
        serde_json::from_value(kiana_json::parse(&fixture_json).unwrap()).unwrap();
    assert_eq!(recovered, fixture);
    for payload in [
        input_json.as_str(),
        fixture_json.as_str(),
        &canonical(&recovered),
    ] {
        for forbidden in [
            "MUST_NOT_CANARY",
            "ORDINARY_RAW_CANARY",
            "restricted-id",
            "ordinary-id",
        ] {
            assert!(!payload.contains(forbidden));
        }
    }
    assert_eq!(input_json, r#"{"revision":3}"#);
    assert_eq!(fixture_json, r#"{"input":{"revision":3}}"#);
    assert!(
        serde_json::from_value::<RecoveryFixture>(json!({
            "input": { "revision": 3, "mustNot": [raw] },
        }))
        .is_err()
    );
}

#[test]
fn work_d0_intent_canonical_json_is_deterministic() {
    let mut contract = GoalContract::default();
    for (name, confirmation) in [("z", "second"), ("a", "first")] {
        contract
            .apply_change(change(
                contract.revision().0,
                confirmation,
                IntentEdit::Add {
                    clause: clause(name, name),
                },
            ))
            .unwrap();
    }
    let encoded = canonical(&contract);
    assert_eq!(
        encoded,
        concat!(
            r#"{"revision":2,"clauses":{"a":{"id":"a","text":"a","introducedAt":2},"#,
            r#""z":{"id":"z","text":"z","introducedAt":1}},"mustNot":{},"tombstones":{},"#,
            r#""retiredIds":[],"usedConfirmations":["first","second"]}"#,
        )
    );
    let restored: GoalContract =
        serde_json::from_value(kiana_json::parse(&encoded).unwrap()).unwrap();
    assert_eq!(restored, contract);
    assert_eq!(canonical(&restored), encoded);
}
