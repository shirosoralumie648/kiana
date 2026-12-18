//! Short-lived local invitations. A visitor can suggest a lesson OR run an
//! explicitly selected document flow. Only the owner may commit a change,
//! review output or release a result. All invitations disappear with the host.
use super::*;
use kiana_session::personal_home::team::{
    Action, Board, Change, Office, Resource, Role, Status, Team, Trigger,
};
use kiana_session::subagent::result::sha256_hex;
use serde::{Deserialize, Serialize};
use std::time::Instant;

mod guest;

const LIFETIME: Duration = Duration::from_secs(2 * 3600);
const DENIED: &str = "协作邀请已失效。";
const STALE: &str = "工作状态已更新，请关闭窗口并重新核对。";
type Result<T> = std::result::Result<T, &'static str>;

fn key() -> String {
    Uuid::new_v4().simple().to_string()
}
fn digest(secret: &str) -> String {
    sha256_hex(secret.as_bytes())
}

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Mentor,
    Flow,
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Manage {
    Create {
        team: String,
        kind: Kind,
        target: String,
        label: String,
        uses: u8,
        #[serde(default)]
        include_knowledge: bool,
    },
    Revoke {
        id: String,
    },
    Decide {
        id: String,
        submission: String,
        accept: bool,
    },
    Release {
        id: String,
        run: String,
        step: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    revision: u64,
    command: Manage,
}

/// The visitor cannot name a member, change tools, remove existing knowledge,
/// change the mentor's identity or submit a complete team definition.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Lesson {
    duty: String,
    standard: String,
    resource: Option<Resource>,
}
impl Lesson {
    fn revise(&self, g: &Grant) -> Result<Role> {
        let mut p = g.team.role(&g.target).map_err(|_| DENIED)?.clone();
        p.duty.clone_from(&self.duty);
        p.standard.clone_from(&self.standard);
        p.mentor.clone_from(&g.label);
        if let Some(r) = &self.resource {
            p.knowledge.push(r.clone());
        }
        p.validate()
            .map_err(|_| "请核对职责、交付标准和新增资料的名称或长度。")?;
        Ok(p)
    }
}

struct Grant {
    id: String,
    hash: String,
    until: Instant,
    kind: Kind,
    target: String,
    label: String,
    title: String,
    team: Team,
    include_knowledge: bool,
    remaining: u8,
    lesson: Option<(String, Lesson)>,
    runs: Vec<SharedRun>,
}
struct SharedRun {
    request: String,
    id: String,
    released: Option<String>,
}

#[derive(Default)]
pub(super) struct Grants(Vec<Grant>);

impl Grants {
    fn prune(&mut self, b: &Board) {
        self.0
            .retain(|g| Instant::now() < g.until && b.team(&g.team.id).is_ok_and(|t| *t == g.team));
    }
    pub(super) fn owner(&mut self, b: &Board) -> Value {
        self.prune(b);
        json!(self.0.iter().map(|g|{
            json!({"id":g.id,"kind":g.kind,"team":g.team.id,"target":g.target,"title":g.title,
                "label":g.label,"remaining":g.remaining,"includeKnowledge":g.include_knowledge,
                "suggestion":g.lesson.as_ref().map(|(id,v)|json!({"id":id,"lesson":v})),
                "runs":g.runs.iter().map(|r|json!({"id":r.id,"released":r.released})).collect::<Vec<_>>()})
        }).collect::<Vec<_>>())
    }

    fn change(&mut self, office: &Office, b: &Board, edit: Edit) -> Result<Value> {
        self.prune(b);
        if edit.revision != b.revision && !matches!(edit.command, Manage::Revoke { .. }) {
            return Err(STALE);
        }
        match edit.command {
            Manage::Create {
                team,
                kind,
                target,
                label,
                uses,
                include_knowledge,
            } => {
                if self.0.len() >= 12
                    || label.is_empty()
                    || label.len() > 96
                    || label.trim() != label
                    || label.chars().any(char::is_control)
                {
                    return Err("请填写简短的受邀人称呼。一个工作台最多 12 个邀请。");
                }
                let team = b.team(&team).map_err(|_| STALE)?;
                let title = match kind {
                    Kind::Mentor if uses == 1 => {
                        team.role(&target).map_err(|_| STALE)?.name.clone()
                    }
                    Kind::Flow if (1..=3).contains(&uses) && !include_knowledge => {
                        let f = team.flow(&target).map_err(|_| STALE)?;
                        if f.trigger != Trigger::Manual
                            || f.steps.iter().any(|s| !s.project.is_empty())
                        {
                            return Err("只能分享手动触发的纯文字流程。");
                        }
                        f.name.clone()
                    }
                    _ => return Err("请核对邀请类型、资料和可用次数。"),
                };
                let secret = format!("{}{}", key(), key());
                let id = key();
                self.0.push(Grant {
                    id: id.clone(),
                    hash: digest(&secret),
                    until: Instant::now() + LIFETIME,
                    team: team.clone(),
                    title,
                    kind,
                    label,
                    target,
                    include_knowledge,
                    remaining: uses,
                    lesson: None,
                    runs: vec![],
                });
                Ok(json!({"id":id,"secret":secret,"seconds":LIFETIME.as_secs()}))
            }
            Manage::Revoke { id } => {
                self.0.retain(|g| g.id != id);
                Ok(json!({"ok":true}))
            }
            Manage::Decide {
                id,
                submission,
                accept,
            } => {
                let g = self
                    .0
                    .iter()
                    .find(|g| g.id == id && g.kind == Kind::Mentor)
                    .ok_or(DENIED)?;
                let (_, lesson) = g
                    .lesson
                    .as_ref()
                    .filter(|(key, _)| *key == submission)
                    .ok_or(STALE)?;
                if accept {
                    let mut team = g.team.clone();
                    let member = team
                        .roles
                        .iter_mut()
                        .find(|p| p.id == g.target)
                        .ok_or(STALE)?;
                    *member = lesson.revise(g)?;
                    office
                        .apply(Change {
                            revision: b.revision,
                            command: Action::SaveTeam { team },
                        })
                        .map_err(|_| "未能采用建议，请核对成员资料、项目和团队版本。")?;
                }
                self.0.retain(|g| g.id != id);
                Ok(json!({"ok":true}))
            }
            Manage::Release { id, run, step } => {
                let g = self
                    .0
                    .iter_mut()
                    .find(|g| g.id == id && g.kind == Kind::Flow)
                    .ok_or(DENIED)?;
                let record = g.runs.iter_mut().find(|r| r.id == run).ok_or(DENIED)?;
                let r = b.run(&run).map_err(|_| STALE)?;
                if !step.is_empty()
                    && (r.status() != Status::Completed
                        || !r
                            .stages
                            .iter()
                            .any(|s| s.id == step && s.output().is_some()))
                {
                    return Err("只能分享已完成任务中的一份有效交付。");
                }
                record.released = (!step.is_empty()).then_some(step);
                Ok(json!({"ok":true}))
            }
        }
    }

    fn matching(&self, hash: &str) -> Option<usize> {
        self.0
            .iter()
            .position(|g| constant_time_eq(hash, &g.hash) && Instant::now() < g.until)
    }
}

fn response(result: Result<Value>) -> Response<ServerBody> {
    match result {
        Ok(v) => json_status(StatusCode::OK, &v),
        Err(DENIED) => text_response(StatusCode::UNAUTHORIZED, DENIED),
        Err(msg) => json_status(StatusCode::CONFLICT, &json!({"problem":msg})),
    }
}

impl Desk {
    pub(super) fn manage_grants(&self, bytes: &[u8]) -> Response<ServerBody> {
        let Ok(edit) = serde_json::from_slice::<Edit>(bytes) else {
            return text_response(StatusCode::BAD_REQUEST, "请核对协作设置。");
        };
        let Ok(b) = self.office.board() else {
            return response(Err(STALE));
        };
        response(self.grants.borrow_mut().change(&self.office, &b, edit))
    }

    pub(super) fn guest_hash(&self, token: &str) -> Option<String> {
        if token.len() != 64 {
            return None;
        }
        let hash = digest(token);
        self.grants.borrow().matching(&hash).map(|_| hash)
    }

    pub(super) fn visit(&self, hash: &str, bytes: Option<&[u8]>) -> Response<ServerBody> {
        let Ok(b) = self.office.board() else {
            return response(Err(DENIED));
        };
        let mut grants = self.grants.borrow_mut();
        // Check again after awaiting the request body. The owner may revoke
        // access, change a role or close the desk while a POST is in flight.
        grants.prune(&b);
        let Some(i) = grants.matching(hash) else {
            return response(Err(DENIED));
        };
        let grant = &mut grants.0[i];
        if let Some(bytes) = bytes {
            return response(grant.submit(&self.office, &b, bytes));
        }
        response(grant.preview(&b))
    }
}
