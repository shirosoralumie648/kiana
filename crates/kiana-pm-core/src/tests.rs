mod cancellation;
mod criteria;
mod planning;
mod proposals;
mod routing_receipts;
use super::*;
use futures::executor::block_on;
use kiana_protocol::mesh_sync::relay::{
    MeshCapability, MeshTaskStatus,
    work::{WorkMessage, WorkState},
};
use std::cell::RefCell;

#[derive(Default)]
struct Memory(RefCell<Desk>);
impl Store for Memory {
    type Failure = ();
    async fn load(&self) -> Result<Desk, ()> {
        Ok(self.0.borrow().clone())
    }
    async fn save(&self, state: &Desk) -> Result<(), ()> {
        self.0.replace(state.clone());
        Ok(())
    }
}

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

fn say(id: &str, text: &str) -> Request {
    serde_json::from_value(json!({"id":id,"action":{"type":"message","text":text}})).unwrap()
}

#[test]
fn devices_are_explicit_and_capability_bounded() {
    let a = device("laptop", "docs");
    let b = device("desktop", "docs");
    let c = device("builder", "website");
    let pool = [a, b, c];
    assert_eq!(
        select(&pool, None, None, Access::Read, false),
        Err("choose_project")
    );
    assert_eq!(
        select(&pool, Some("docs"), None, Access::Read, false),
        Err("choose_device")
    );
    assert_eq!(
        select(&pool, Some("docs"), Some("laptop"), Access::Read, false)
            .unwrap()
            .name,
        "laptop"
    );
    assert!(select(&pool, Some("docs"), Some("builder"), Access::Read, false).is_err());
    assert!(select(&pool, Some("docs"), Some("desktop"), Access::Write, false).is_err());
    assert!(select(&pool, Some("docs"), None, Access::Execute, true).is_err());
    assert_eq!(
        select(&pool, Some("website"), None, Access::Read, false)
            .unwrap()
            .name,
        "builder"
    );
}

#[test]
fn one_request_one_ticket_and_no_stale_verdict() {
    block_on(async {
        let store = Memory::default();
        let devices = [device("runner", "gallery")];
        let cmd = say("read", "@gallery 请检查 README.md 是否存在");
        let (s, frames) = apply(&store, &devices, cmd.clone(), 1).await.unwrap();
        assert_eq!(frames.len(), 1);
        let id = &s.tickets[0].task_id;
        assert_eq!(s.tickets[0].acceptance_criteria, ["file:README.md exists"]);
        assert_eq!(
            apply(&store, &devices, cmd, 2).await.unwrap().0.revision,
            s.revision
        );
        let running = WorkMessage::TaskStatus {
            ticket_id: "local".into(),
            project: "gallery".into(),
            state: WorkState::Running,
        }
        .frame(id)
        .unwrap();
        assert_eq!(
            receive(&store, "wrong", &running, 3).await.unwrap_err(),
            Error::Conflict
        );
        let status = receive(&store, "runner", &running, 4).await.unwrap();
        assert_eq!(
            receive(&store, "runner", &running, 5)
                .await
                .unwrap()
                .revision,
            status.revision
        );
        let frame = Frame::TaskResult {
            task_id: id.clone(),
            status: MeshTaskStatus::Completed,
            output: Some(
                json!({"ticketId":"local","state":"accepted","receipt":{"checks":"passed","untrustedText":"SECRET"}}),
            ),
            error_message: None,
        };
        let done = receive(&store, "runner", &frame, 6).await.unwrap();
        assert_eq!(done.tickets[0].state, State::NeedsReview);
        assert!(!kiana_json::stringify_native(&done.snapshot(&devices)).contains("SECRET"));
        assert_eq!(
            receive(&store, "runner", &frame, 7).await.unwrap().revision,
            done.revision
        );
    })
}

#[test]
fn split_explicit_steps_and_advance_time_without_execution() {
    block_on(async {
        let store = Memory::default();
        let pool = [device("a", "docs"), device("b", "site")];
        let cmd = say("both", "@docs 检查说明\n@site 核对交付");
        let (_, out) = apply(&store, &pool, cmd, 0).await.unwrap();
        assert_eq!(out.len(), 2);
        let (done, cancelled) = advance(&store, 3_600_001).await.unwrap();
        assert_eq!(cancelled.len(), 2);
        assert!(done.tickets.iter().all(|t| t.state == State::NeedsReview));
        assert!(advance(&store, 3_600_002).await.unwrap().1.is_empty());
        assert_eq!(
            done.snapshot(&pool)["tools"],
            json!([
                "list_projects",
                "dispatch_project",
                "check_progress",
                "verify_submission",
                "ask_user"
            ])
        );
    })
}
