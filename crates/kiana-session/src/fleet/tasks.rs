//! A shared task board with one owner per overlapping write scope.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::{Rc, Weak};

use serde::{Deserialize, Serialize};

use super::scope::{overlaps, validate_scope, within};
use super::{AgentId, Fleet, FleetError, FleetEvent, FleetInner};

/// Task definition with dependencies and a bounded write scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSpec {
    pub id: String,
    pub description: String,
    pub depends_on: Vec<String>,
    pub write_scope: Vec<String>,
}

/// Task board entry with ownership and outcome state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetTask {
    pub spec: TaskSpec,
    #[serde(default, with = "super::types::uuid_wire::optional")]
    pub owner: Option<AgentId>,
    pub completed: bool,
    pub note: Option<String>,
}

/// Shared task state used to coordinate agent ownership and dependencies.
#[derive(Debug, Clone, Default)]
pub struct TaskBoard(
    Rc<RefCell<BTreeMap<String, FleetTask>>>,
    Rc<RefCell<Weak<FleetInner>>>,
);

impl TaskBoard {
    /// Registers a task after validating its identity, dependencies, and scope.
    pub fn create(&self, spec: TaskSpec) -> Result<(), FleetError> {
        let mut board = self.0.borrow_mut();
        if spec.id.trim().is_empty()
            || spec.description.trim().is_empty()
            || board.contains_key(&spec.id)
        {
            return Err(FleetError::Invalid(format!(
                "invalid or duplicate task {:?}",
                spec.id
            )));
        }
        validate_dependencies(&board, &spec)?;
        let id = spec.id.clone();
        board.insert(
            id.clone(),
            FleetTask {
                spec,
                owner: None,
                completed: false,
                note: None,
            },
        );
        drop(board);
        if let Err(error) = self.checkpoint() {
            self.0.borrow_mut().remove(&id);
            return Err(error);
        }
        self.emit_task(id, "create", None, false);
        Ok(())
    }

    /// Claim a ready task under the named agent's current write authority.
    pub fn claim(&self, id: &str, agent: AgentId) -> Result<(), FleetError> {
        let fleet = self
            .1
            .borrow()
            .upgrade()
            .ok_or_else(|| FleetError::Invalid("task board has no active fleet".into()))?;
        Fleet(fleet).claim_task(id, agent)
    }

    pub(super) fn claim_scoped(
        &self,
        id: &str,
        agent: AgentId,
        write_scope: &[String],
    ) -> Result<Option<AgentId>, FleetError> {
        let mut board = self.0.borrow_mut();
        let task = get(&board, id)?;
        if task.completed || task.owner.is_some_and(|owner| owner != agent) {
            return Err(FleetError::Invalid(format!("task {id:?} is unavailable")));
        }
        if !within(&task.spec.write_scope, write_scope) {
            return Err(FleetError::Permission(
                "task scope exceeds agent scope".to_owned(),
            ));
        }
        if task
            .spec
            .depends_on
            .iter()
            .any(|dependency| !board[dependency].completed)
        {
            return Err(FleetError::Invalid(format!(
                "task {id:?} has unfinished dependencies"
            )));
        }
        if board.values().any(|other| {
            !other.completed
                && other.owner.is_some_and(|owner| owner != agent)
                && overlaps(&task.spec.write_scope, &other.spec.write_scope)
        }) {
            return Err(FleetError::Invalid(format!(
                "task {id:?} has a competing writer"
            )));
        }
        let task = board.get_mut(id).expect("task checked above");
        Ok(task.owner.replace(agent))
    }

    /// Edit an unclaimed task's specification. Dependency updates are checked for cycles.
    pub fn update(&self, spec: TaskSpec) -> Result<(), FleetError> {
        let mut board = self.0.borrow_mut();
        let task = get(&board, &spec.id)?;
        if task.owner.is_some() || task.completed || spec.description.trim().is_empty() {
            return Err(FleetError::Invalid(format!(
                "task {:?} cannot be edited",
                spec.id
            )));
        }
        validate_dependencies(&board, &spec)?;
        let id = spec.id.clone();
        let previous = std::mem::replace(
            &mut board.get_mut(&id).expect("task checked above").spec,
            spec,
        );
        drop(board);
        if let Err(error) = self.checkpoint() {
            self.0
                .borrow_mut()
                .get_mut(&id)
                .expect("task checked above")
                .spec = previous;
            return Err(error);
        }
        self.emit_task(id, "update", None, false);
        Ok(())
    }

    /// Updates the task note as the agent that owns the task.
    pub fn update_note(&self, id: &str, agent: AgentId, note: String) -> Result<(), FleetError> {
        self.with_owned(id, agent, |task| task.note = Some(note))?;
        self.emit_task(id.to_owned(), "note", Some(agent), false);
        Ok(())
    }

    /// Marks the task complete as the agent that owns it.
    pub fn complete(&self, id: &str, agent: AgentId, note: String) -> Result<(), FleetError> {
        self.with_owned(id, agent, |task| {
            task.completed = true;
            task.note = Some(note);
        })?;
        self.emit_task(id.to_owned(), "complete", Some(agent), true);
        Ok(())
    }

    /// Returns a snapshot of tasks currently on the board.
    pub fn list(&self) -> Vec<FleetTask> {
        self.0.borrow().values().cloned().collect()
    }

    pub(super) fn replace(&self, tasks: Vec<FleetTask>) {
        *self.0.borrow_mut() = tasks
            .into_iter()
            .map(|task| (task.spec.id.clone(), task))
            .collect();
    }

    pub(super) fn restore_claim(&self, id: &str, owner: Option<AgentId>) {
        self.0
            .borrow_mut()
            .get_mut(id)
            .expect("task checked above")
            .owner = owner;
    }

    pub(super) fn bind(&self, fleet: Weak<FleetInner>) {
        *self.1.borrow_mut() = fleet;
    }

    fn checkpoint(&self) -> Result<(), FleetError> {
        self.1
            .borrow()
            .upgrade()
            .map_or(Ok(()), |fleet| Fleet(fleet).flush_checkpoint())
    }

    fn emit_task(&self, task_id: String, action: &str, owner: Option<AgentId>, completed: bool) {
        if let Some(fleet) = self.1.borrow().upgrade() {
            Fleet(fleet).emit(FleetEvent::TaskUpdated {
                task_id,
                action: action.to_owned(),
                owner,
                completed,
            });
        }
    }

    pub(super) fn release(&self, agent: AgentId) {
        self.transfer(agent, None, &[]);
    }

    pub(super) fn transfer(&self, from: AgentId, to: Option<AgentId>, scope: &[String]) {
        for task in self.0.borrow_mut().values_mut() {
            if task.owner == Some(from) && !task.completed {
                task.owner = to.filter(|_| within(&task.spec.write_scope, scope));
            }
        }
    }

    fn with_owned(
        &self,
        id: &str,
        agent: AgentId,
        f: impl FnOnce(&mut FleetTask),
    ) -> Result<(), FleetError> {
        let mut board = self.0.borrow_mut();
        let task = board.get_mut(id).ok_or_else(|| unknown(id))?;
        if task.owner != Some(agent) || task.completed {
            return Err(FleetError::Permission(format!(
                "agent does not own active task {id:?}"
            )));
        }
        let previous = task.clone();
        f(task);
        drop(board);
        if let Err(error) = self.checkpoint() {
            self.0.borrow_mut().insert(id.to_owned(), previous);
            return Err(error);
        }
        Ok(())
    }
}

fn get<'a>(board: &'a BTreeMap<String, FleetTask>, id: &str) -> Result<&'a FleetTask, FleetError> {
    board.get(id).ok_or_else(|| unknown(id))
}

fn unknown(id: &str) -> FleetError {
    FleetError::Invalid(format!("unknown task {id:?}"))
}

fn validate_dependencies(
    board: &BTreeMap<String, FleetTask>,
    spec: &TaskSpec,
) -> Result<(), FleetError> {
    validate_scope(&spec.write_scope)?;
    let mut pending = spec
        .depends_on
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if id == spec.id {
            return Err(FleetError::Invalid(format!(
                "dependency cycle at task {id:?}"
            )));
        }
        if seen.insert(id) {
            pending.extend(get(board, id)?.spec.depends_on.iter().map(String::as_str));
        }
    }
    Ok(())
}
