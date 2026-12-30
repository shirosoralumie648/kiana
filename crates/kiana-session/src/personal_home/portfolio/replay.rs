//! A remote offer remains spent after cancellation and normal history rotation.

use super::*;

fn receive(root: &Path, id: &str) -> Result<String> {
    queue(
        root,
        "gallery",
        "index the album",
        vec!["file:index.txt exists".into()],
        Some(id),
        vec![],
        None,
    )
}

#[test]
fn a_received_offer_outlives_ticket_rotation_and_profile_reopen() {
    for version in [3, 4, VERSION] {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let root = home.path();
        link(root, project.path(), "gallery").unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        assert_eq!(receive(root, &id).unwrap(), id);
        cancel(root, &id).unwrap();
        let file = directory(root).join("portfolio.json");
        let mut saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        saved["version"] = version.into();
        if version == 3 {
            saved.as_object_mut().unwrap().remove("consumed_offers");
        }
        let rows = saved["tickets"].as_array_mut().unwrap();
        for _ in 1..MAX_TICKETS {
            let mut other = rows[0].clone();
            other["id"] = uuid::Uuid::new_v4().to_string().into();
            rows.push(other);
        }
        let before = kiana_json::stringify(&saved);
        fs::write(&file, &before).unwrap();
        assert!(
            receive(root, &id)
                .unwrap_err()
                .contains("already been received")
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), before);
        enqueue(root, "gallery", "new ticket", vec!["file:b exists".into()]).unwrap();
        let view = inspect(root).unwrap();
        assert!(view.get("consumed_offers").is_none());
        let rows = view["tickets"].as_array().unwrap();
        assert_eq!(rows.len(), MAX_TICKETS);
        assert!(rows.iter().all(|ticket| ticket["id"] != id));
        let rotated = fs::read(&file).unwrap();
        assert!(
            receive(root, &id)
                .unwrap_err()
                .contains("already been received")
        );
        assert_eq!(fs::read(&file).unwrap(), rotated);
        let mut broken: serde_json::Value = serde_json::from_slice(&rotated).unwrap();
        let expected_version = if version == VERSION {
            VERSION
        } else {
            origin::VERSION
        };
        assert_eq!(broken["version"], expected_version);
        broken.as_object_mut().unwrap().remove("consumed_offers");
        fs::write(&file, kiana_json::stringify(&broken)).unwrap();
        assert!(inspect(root).is_err());
        assert!(receive(root, &id).is_err());
    }
}

#[test]
fn failed_import_does_not_spend_the_offer() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = home.path();
    link(root, project.path(), "gallery").unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let pending = enqueue(
        root,
        "gallery",
        "index the album",
        vec!["file:index.txt exists".into()],
    )
    .unwrap();
    assert!(receive(root, &id).unwrap_err().contains("equivalent task"));
    cancel(root, &pending).unwrap();
    assert!(receive(root, "malformed").is_err());
    assert_eq!(receive(root, &id).unwrap(), id);
}

// Prepare a claimed ticket through the portfolio transaction without starting a worker.
pub(crate) fn claim_for_team_test(root: &Path, id: &str) -> Result<()> {
    update(root, |state| {
        let ticket = state
            .tickets
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or("missing ticket")?;
        ticket.archive_receipt(None);
        ticket.state = State::Running;
        ticket.reserved_run_id = Some(crate::subagent::new_run_id().0);
        ticket.receipt = None;
        ticket.site_check = None;
        ticket.updated_at_ms = timestamp();
        Ok(())
    })
}
