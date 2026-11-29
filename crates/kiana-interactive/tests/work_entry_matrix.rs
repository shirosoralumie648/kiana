use kiana_interactive::workbench::operations;

use std::collections::HashSet;

use operations::governance::{
    DesktopClassification, EntryId, EntryLocation, EntryState, Phase, STAGE_CROSS_REFERENCE,
    StageNumbering, StageTarget, WORK_ENTRY_MATRIX, WP24_AC52_STAGES,
};

#[test]
fn all_m30_p_ids_present() {
    let ids: Vec<_> = WORK_ENTRY_MATRIX
        .iter()
        .filter_map(|row| match row.id {
            EntryId::M30(id) => Some(id),
            EntryId::M31(_) => None,
        })
        .collect();
    assert_eq!(ids, (1..=18).collect::<Vec<_>>());
}

#[test]
fn all_m31_p_ids_present() {
    let ids: Vec<_> = WORK_ENTRY_MATRIX
        .iter()
        .filter_map(|row| match row.id {
            EntryId::M31(id) => Some(id),
            EntryId::M30(_) => None,
        })
        .collect();
    assert_eq!(ids, (1..=19).collect::<Vec<_>>());
    let qualified: HashSet<_> = WORK_ENTRY_MATRIX
        .iter()
        .map(|row| row.id.to_string())
        .collect();
    assert_eq!(qualified.len(), 37);
    assert!(
        qualified
            .iter()
            .all(|id| id.len() == 7 && id.starts_with("M3"))
    );
}

#[test]
fn no_third_state() {
    let unconnected = WORK_ENTRY_MATRIX
        .iter()
        .filter_map(|row| match row.state {
            EntryState::Connected(_) => None,
            EntryState::Unconnected(_) => Some(row.id),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        unconnected,
        [EntryId::M30(17), EntryId::M31(16), EntryId::M31(17)]
    );
    for row in &WORK_ENTRY_MATRIX {
        assert!(!row.object.trim().is_empty());
        if row.id == EntryId::M30(16) {
            assert!(matches!(row.contract, Some(EntryState::Unconnected(_))));
            assert_eq!(row.state, EntryState::Connected(&[34]));
        } else {
            assert!(row.contract.is_none());
        }
    }
}

#[test]
fn unconnected_has_phase_and_doc() {
    for row in &WORK_ENTRY_MATRIX {
        for state in [Some(row.state), row.contract].into_iter().flatten() {
            if let EntryState::Unconnected(unconnected) = state {
                assert!(matches!(unconnected.phase, Phase::S4 | Phase::S6));
                let (path, anchor) = unconnected.doc_url.split_once('#').unwrap();
                assert!(path.contains("WP21-") || path.contains("31-desktop"));
                assert!(!anchor.is_empty());
                if let EntryLocation::Terminal { phase, .. } = row.location {
                    assert_eq!(unconnected.phase, phase);
                }
            }
        }
    }
}

#[test]
fn tui_cells_have_wp15_ac() {
    let verifier = include_str!("../../../scripts/check_work_entry_matrix.py");
    for row in &WORK_ENTRY_MATRIX {
        if let EntryState::Connected(acs) = row.state {
            assert!(!acs.is_empty());
            assert!(
                acs.iter()
                    .all(|ac| verifier.contains(&format!("### WP15-AC{ac:02} ")))
            );
        }
        let surface = match row.location {
            EntryLocation::Terminal { surface, .. } | EntryLocation::Desktop { surface, .. } => {
                surface
            }
        };
        assert!(!surface.is_empty() && !surface.contains("TODO"));
    }
}

#[test]
fn desktop_pointer_resolves() {
    let expected: &[&[u8]] = &[
        &[1],
        &[],
        &[6],
        &[6],
        &[7],
        &[8],
        &[3],
        &[3],
        &[13],
        &[4, 5],
        &[12],
        &[9],
        &[10],
        &[11],
        &[14],
        &[],
        &[6],
        &[18],
        &[15],
    ];
    for (row, targets) in WORK_ENTRY_MATRIX
        .iter()
        .filter(|row| matches!(row.id, EntryId::M31(_)))
        .zip(expected)
    {
        let EntryLocation::Desktop {
            classification,
            tui_pointers,
            ..
        } = row.location
        else {
            panic!("desktop location missing")
        };
        assert_eq!(
            tui_pointers,
            targets
                .iter()
                .map(|index| EntryId::M30(*index))
                .collect::<Vec<_>>()
        );
        assert!(
            tui_pointers
                .iter()
                .all(|id| WORK_ENTRY_MATRIX.iter().any(|entry| entry.id == *id))
        );
        if classification == DesktopClassification::DesktopOnly {
            assert!(matches!(row.state, EntryState::Unconnected(_)));
        }
    }
}

#[test]
fn stage_numbers_in_allowed_sets() {
    let expected = [
        (StageNumbering::M30, 1, 6),
        (StageNumbering::M31, 1, 7),
        (StageNumbering::Wp22, 0, 11),
        (StageNumbering::Wp23, 1, 16),
        (StageNumbering::Wp24, 1, 13),
        (StageNumbering::Wp15, 1, 6),
    ];
    for (mapping, (numbering, first, count)) in STAGE_CROSS_REFERENCE.iter().zip(expected) {
        assert_eq!(
            (
                mapping.numbering,
                mapping.first_stage,
                mapping.targets.len()
            ),
            (numbering, first, count)
        );
        for target in mapping.targets {
            match target {
                StageTarget::M30(phases) => assert!(!phases.is_empty()),
                StageTarget::DesktopStages(stages) => {
                    assert!(stages.iter().all(|stage| (1..=7).contains(stage)))
                }
                _ => {}
            }
        }
    }
}

#[test]
fn wp24_ac52_means_m30() {
    use Phase::*;
    assert_eq!(WP24_AC52_STAGES, StageTarget::M30(&[S2, S3, S4, S5, S6]));
}
