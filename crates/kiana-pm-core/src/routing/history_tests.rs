use super::*;

fn device(id: &str, project: &str) -> Device {
    Device {
        id: id.into(),
        name: id.into(),
        online: true,
        ceiling: Ceiling {
            projects: vec![project.into()],
            capabilities: vec![MeshCapability::Filesystem],
            ..Default::default()
        },
    }
}

fn outcomes(project: &str, device: &str, kind: TaskKind, passed: &[bool]) -> Vec<Outcome> {
    passed
        .iter()
        .map(|&passed| Outcome {
            project: project.into(),
            device: device.into(),
            kind,
            passed,
        })
        .collect()
}

#[test]
fn recommends_unique_best_only_when_every_eligible_candidate_has_enough_samples() {
    let pool = [device("a", "p"), device("b", "p")];
    let mut history = outcomes("p", "a", TaskKind::Test, &[true, true, true]);
    history.extend(outcomes("p", "b", TaskKind::Test, &[true, false, false]));
    assert_eq!(
        select_with_history(
            &pool,
            Some("p"),
            None,
            Access::Read,
            false,
            TaskKind::Test,
            &history
        )
        .unwrap()
        .device,
        "a"
    );
    assert_eq!(
        select_with_history(
            &pool,
            Some("p"),
            None,
            Access::Read,
            false,
            TaskKind::Edit,
            &history
        ),
        Err("choose_device")
    );
    assert_eq!(
        select(&pool, Some("p"), None, Access::Read, false),
        Err("choose_device")
    );
    assert_eq!(
        select_with_history(
            &pool,
            Some("p"),
            None,
            Access::Read,
            false,
            TaskKind::Test,
            &[]
        ),
        Err("choose_device")
    );
    history.pop();
    assert_eq!(
        select_with_history(
            &pool,
            Some("p"),
            None,
            Access::Read,
            false,
            TaskKind::Test,
            &history
        ),
        Err("choose_device")
    );
}

#[test]
fn equal_rates_and_multiple_projects_preserve_original_errors() {
    let pool = [device("a", "p"), device("b", "p")];
    let mut history = outcomes("p", "a", TaskKind::Edit, &[true, true, true]);
    history.extend(outcomes(
        "p",
        "b",
        TaskKind::Edit,
        &[true, true, true, true],
    ));
    assert_eq!(
        select_with_history(
            &pool,
            Some("p"),
            None,
            Access::Read,
            false,
            TaskKind::Edit,
            &history
        ),
        Err("choose_device")
    );
    let mut other = device("c", "q");
    other.ceiling.allow_write = true;
    let pool = [pool[0].clone(), pool[1].clone(), other];
    assert_eq!(
        select_with_history(
            &pool,
            None,
            None,
            Access::Read,
            false,
            TaskKind::Edit,
            &history
        ),
        Err("choose_project")
    );
}

#[test]
fn requested_device_and_permissions_override_history() {
    let mut a = device("a", "p");
    a.ceiling.allow_write = true;
    let mut b = device("b", "p");
    b.ceiling.allow_write = true;
    let mut offline = device("offline", "p");
    offline.online = false;
    let foreign = device("foreign", "q");
    let pool = [a, b, offline, foreign];
    let mut history = outcomes("p", "a", TaskKind::Edit, &[true, true, true]);
    history.extend(outcomes("p", "b", TaskKind::Edit, &[false, false, false]));
    history.extend(outcomes(
        "p",
        "offline",
        TaskKind::Edit,
        &[true, true, true],
    ));
    history.extend(outcomes(
        "p",
        "foreign",
        TaskKind::Edit,
        &[true, true, true],
    ));
    assert_eq!(
        select_with_history(
            &pool,
            Some("p"),
            Some("b"),
            Access::Write,
            false,
            TaskKind::Edit,
            &history
        )
        .unwrap()
        .device,
        "b"
    );
    assert_eq!(
        select_with_history(
            &pool,
            Some("p"),
            Some("offline"),
            Access::Read,
            false,
            TaskKind::Edit,
            &history
        ),
        Err("device_unavailable")
    );
    assert_eq!(
        select_with_history(
            &pool,
            Some("p"),
            Some("foreign"),
            Access::Read,
            false,
            TaskKind::Edit,
            &history
        ),
        Err("device_unavailable")
    );
    assert_eq!(
        select_with_history(
            &pool,
            Some("p"),
            None,
            Access::Execute,
            true,
            TaskKind::Edit,
            &history
        ),
        Err("no_eligible_device")
    );
    assert_eq!(
        select_with_history(
            &pool,
            Some("p"),
            None,
            Access::Write,
            false,
            TaskKind::Edit,
            &history
        )
        .unwrap()
        .device,
        "a"
    );
}
