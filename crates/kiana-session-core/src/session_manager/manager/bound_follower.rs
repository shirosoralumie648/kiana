//! Bound takeover decisions held against the current writer's selection.

use std::path::Path;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

use super::super::SessionManagerError;
use super::SessionManager;
use crate::session_writer_lease::{
    SessionWriterLease, SessionWriterLeaseError,
    bound::{BoundRequest, BoundSelection, pending_under_gate, reject_under_gate},
};

/// A selection-bound request that may be waited on without borrowing a session.
#[doc(hidden)]
pub struct BoundTakeoverPlan {
    path: Option<String>,
    session_id: String,
    expected: BoundSelection,
}

/// A lease acquired by a worker but not yet committed to a session.
#[doc(hidden)]
pub struct PreparedBoundTakeover {
    lease: Option<SessionWriterLease>,
    expected: BoundSelection,
    path: Option<String>,
}

impl BoundTakeoverPlan {
    /// Wait for the bound lease. Dropping the returned value releases the lease.
    pub fn wait(
        self,
        timeout: Duration,
        cancel: Option<&CancellationToken>,
    ) -> Result<PreparedBoundTakeover, SessionManagerError> {
        self.wait_inner(timeout, cancel, || {})
    }

    fn wait_inner(
        self,
        timeout: Duration,
        cancel: Option<&CancellationToken>,
        after_acquired: impl FnOnce(),
    ) -> Result<PreparedBoundTakeover, SessionManagerError> {
        let mut after_acquired = Some(after_acquired);
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(SessionManagerError::SessionFileConflict {
                path: self.path.clone().unwrap_or_default(),
                reason: "bound takeover cancelled before request".into(),
            });
        }
        let Some(path) = self.path.clone() else {
            return Ok(PreparedBoundTakeover {
                lease: None,
                expected: self.expected,
                path: None,
            });
        };
        let expected = self.expected;
        let mut request = BoundRequest::publish(Path::new(&path), &expected)?;
        let deadline = Instant::now() + timeout;
        loop {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                request
                    .finish(Duration::from_millis(250))
                    .map_err(|error| SessionManagerError::SessionFileConflict {
                        path: path.clone(),
                        reason: format!("bound takeover cancellation uncertain: {error}"),
                    })?;
                return Err(SessionManagerError::SessionFileConflict {
                    path,
                    reason: "bound takeover cancelled; writer ownership may have changed".into(),
                });
            }
            let rejected =
                request
                    .rejected()
                    .map_err(|error| SessionManagerError::SessionFileConflict {
                        path: path.clone(),
                        reason: format!("bound takeover decision uncertain: {error}"),
                    })?;
            if rejected {
                request
                    .finish(Duration::from_millis(250))
                    .map_err(|error| SessionManagerError::SessionFileConflict {
                        path: path.clone(),
                        reason: format!("bound takeover cancellation uncertain: {error}"),
                    })?;
                return Err(SessionManagerError::SessionFileConflict {
                    path,
                    reason: "writer rejected a changed selection or shared lease".into(),
                });
            }
            match SessionWriterLease::acquire_fresh_for_session(
                Path::new(&path),
                Some(&self.session_id),
            ) {
                Ok(lease) => {
                    if cancel.is_some_and(CancellationToken::is_cancelled) {
                        drop(lease);
                        request
                            .finish(Duration::from_millis(250))
                            .map_err(|error| SessionManagerError::SessionFileConflict {
                                path: path.clone(),
                                reason: format!("bound takeover cancellation uncertain: {error}"),
                            })?;
                        return Err(SessionManagerError::SessionFileConflict {
                            path, reason: "bound takeover cancelled after lease acquisition; writer ownership may have changed".into(),
                        });
                    }
                    after_acquired.take().expect("single acquisition")();
                    if cancel.is_some_and(CancellationToken::is_cancelled) {
                        drop(lease);
                        request
                            .finish(Duration::from_millis(250))
                            .map_err(|error| SessionManagerError::SessionFileConflict {
                                path: path.clone(),
                                reason: format!("bound takeover cancellation uncertain: {error}"),
                            })?;
                        return Err(SessionManagerError::SessionFileConflict {
                            path, reason: "bound takeover cancelled after lease acquisition; writer ownership may have changed".into(),
                        });
                    }
                    request
                        .finish(Duration::from_millis(250))
                        .map_err(|error| SessionManagerError::SessionFileConflict {
                            path: path.clone(),
                            reason: format!("bound takeover cancellation uncertain: {error}"),
                        })?;
                    return Ok(PreparedBoundTakeover {
                        lease: Some(lease),
                        expected,
                        path: Some(path),
                    });
                }
                Err(SessionWriterLeaseError::Busy { .. }) if Instant::now() < deadline => {
                    std::thread::sleep(
                        Duration::from_millis(20)
                            .min(deadline.saturating_duration_since(Instant::now())),
                    );
                }
                Err(error) => {
                    request
                        .finish(Duration::from_millis(250))
                        .map_err(|finish| SessionManagerError::SessionFileConflict {
                            path: path.clone(),
                            reason: format!("bound takeover cancellation uncertain: {finish}"),
                        })?;
                    return Err(SessionManagerError::SessionFileConflict {
                        path,
                        reason: format!(
                            "bound takeover did not complete; writer ownership may have changed: {error}"
                        ),
                    });
                }
            }
        }
    }
}

impl SessionManager {
    /// Mark a read-only session for the host to check after constructing its runtime.
    #[doc(hidden)]
    pub fn request_startup_bound_takeover(&mut self) -> Result<(), SessionManagerError> {
        if !self.read_only {
            return Err(SessionManagerError::SessionFileConflict {
                path: self.session_file.clone().unwrap_or_default(),
                reason: "startup bound takeover requires a read-only session".into(),
            });
        }
        self.startup_bound_takeover = true;
        Ok(())
    }

    /// Consume a host's one-shot startup intent; this is never persisted.
    #[doc(hidden)]
    pub fn take_startup_bound_takeover(&mut self) -> bool {
        std::mem::take(&mut self.startup_bound_takeover)
    }

    pub(super) fn bound_selection(&self) -> BoundSelection {
        let context = self.build_session_context();
        let (provider, model_id) = context
            .model
            .map(|model| (model.provider, model.model_id))
            .unwrap_or_default();
        BoundSelection {
            session_id: self.session_id.clone(),
            provider,
            model_id,
            thinking: context.thinking_level,
            leaf_id: self.get_leaf_id_json(),
        }
    }

    /// Capture the already validated session view without publishing a request.
    #[doc(hidden)]
    pub fn plan_bound_takeover(&self) -> Result<BoundTakeoverPlan, SessionManagerError> {
        if !self.read_only {
            return Err(SessionManagerError::SessionFileConflict {
                path: self.session_file.clone().unwrap_or_default(),
                reason: "bound takeover requires a read-only session".into(),
            });
        }
        Ok(BoundTakeoverPlan {
            path: if self.persist {
                self.session_file.clone()
            } else {
                None
            },
            session_id: self.session_id.clone(),
            expected: self.bound_selection(),
        })
    }

    /// Commit only on the caller thread after its async wait has completed.
    #[doc(hidden)]
    pub fn commit_bound_takeover(
        &mut self,
        prepared: PreparedBoundTakeover,
    ) -> Result<(), SessionManagerError> {
        let current_path = if self.persist {
            self.session_file.clone()
        } else {
            None
        };
        if !self.read_only
            || current_path != prepared.path
            || self.bound_selection() != prepared.expected
        {
            return Err(SessionManagerError::SessionFileConflict {
                path: self.session_file.clone().unwrap_or_default(),
                reason:
                    "bound takeover state changed before commit; writer ownership may have changed"
                        .into(),
            });
        }
        match prepared.lease {
            Some(lease) => self.finish_writer_upgrade(lease, Some(&prepared.expected)),
            None => {
                self.read_only = false;
                Ok(())
            }
        }
    }

    /// Synchronous helper for callers that explicitly accept blocking.
    #[doc(hidden)]
    pub fn upgrade_to_writer_bound(
        &mut self,
        timeout: Duration,
    ) -> Result<(), SessionManagerError> {
        if !self.read_only {
            return Ok(());
        }
        let prepared = self.plan_bound_takeover()?.wait(timeout, None)?;
        self.commit_bound_takeover(prepared)
    }

    /// Whether a live bound request is currently pending.
    #[doc(hidden)]
    pub fn has_bound_takeover_request(&self) -> Result<bool, SessionManagerError> {
        let Some(path) = self.session_file.as_deref() else {
            return Ok(false);
        };
        Ok(pending_under_gate(Path::new(path))?.is_some())
    }

    /// Process a bound request only when the caller has excluded local activity.
    /// Returns true only after this manager actually releases its writer lease.
    #[doc(hidden)]
    pub fn poll_bound_takeover_request(&mut self) -> Result<Option<bool>, SessionManagerError> {
        if self.read_only {
            return Ok(None);
        }
        let Some(path) = self.session_file.clone() else {
            return Ok(None);
        };
        let Some((_gate, id, expected)) = pending_under_gate(Path::new(&path))? else {
            return Ok(None);
        };
        let Some(isolation) = self
            .writer_lease
            .as_ref()
            .and_then(|lease| lease.isolate_if_unique())
        else {
            reject_under_gate(Path::new(&path), &id)?;
            return Ok(Some(false));
        };
        let observed_identity = self.file_identity.clone();
        let checked = self.verify_current_file_identity().and_then(|()| {
            self.with_refreshed_writer(|manager| {
                manager.verify_current_file_identity()?;
                if manager.file_identity != observed_identity {
                    return Err(SessionManagerError::SessionFileConflict {
                        path: path.clone(),
                        reason: "session file changed while deciding takeover".into(),
                    });
                }
                if manager.bound_selection() != expected {
                    return Ok(false);
                }
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&path)?
                    .sync_all()?;
                Ok::<bool, SessionManagerError>(true)
            })
        });
        match checked {
            Ok(true) => {
                let lease = self.writer_lease.take().expect("isolated writer lease");
                isolation.commit();
                drop(lease);
                self.read_only = true;
                Ok(Some(true))
            }
            Ok(false) => {
                reject_under_gate(Path::new(&path), &id)?;
                Ok(Some(false))
            }
            Err(error) => {
                reject_under_gate(Path::new(&path), &id)?;
                Err(error)
            }
        }
    }
}

#[cfg(test)]
#[path = "bound_follower_tests.rs"]
mod tests;
