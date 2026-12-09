use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use futures::FutureExt;

use crate::engine::{JsEngine, JsError};
use crate::runner::{self, ExtensionErrorListener};

thread_local! {
    static RUNNING: RefCell<HashSet<usize>> = RefCell::default();
    static ERROR_LISTENERS: RefCell<HashMap<usize, ExtensionErrorListener>> = RefCell::default();
}

struct DriverRegistration(usize);

impl Drop for DriverRegistration {
    fn drop(&mut self) {
        let _ = RUNNING.try_with(|running| running.borrow_mut().remove(&self.0));
        let _ = ERROR_LISTENERS.try_with(|listeners| listeners.borrow_mut().remove(&self.0));
    }
}

pub(crate) fn start(engine: &Rc<JsEngine>) {
    let id = Rc::as_ptr(engine) as usize;
    if tokio::runtime::Handle::try_current().is_err()
        || RUNNING.with(|running| running.borrow().contains(&id))
    {
        return;
    }
    let Some(local) = runner::ensure_extension_local() else {
        return;
    };
    RUNNING.with(|running| running.borrow_mut().insert(id));
    let registration = DriverRegistration(id);
    let engine = Rc::downgrade(engine);
    local.spawn_local(async move {
        let _registration = registration;
        let Some(initial) = engine.upgrade() else {
            return;
        };
        let mut activity = initial.subscribe_activity();
        let shutdown = initial.shutdown_token();
        drop(initial);
        while !shutdown.is_cancelled() {
            let deadline = {
                let Some(engine) = engine.upgrade() else {
                    return;
                };
                // The activity receiver owns the wakeup; never retain an engine
                // reference or a completion receiver borrow across an idle wait.
                let _ = engine.pump_completions().now_or_never();
                engine.fire_due_timers();
                engine.pump_jobs();
                engine.run_gc_if_needed();
                for error in engine.take_errors() {
                    report_error(id, error);
                }
                engine.next_timer_deadline()
            };
            tokio::select! {
                _ = shutdown.cancelled() => break,
                changed = activity.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
                _ = async {
                    match deadline {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending().await,
                    }
                } => {}
            }
        }
    });
}

pub(crate) fn unregister(engine: &Rc<JsEngine>) {
    let id = Rc::as_ptr(engine) as usize;
    let _ = ERROR_LISTENERS.try_with(|listeners| listeners.borrow_mut().remove(&id));
}

pub(crate) fn set_error_listener(engine: &Rc<JsEngine>, listener: ExtensionErrorListener) {
    let id = Rc::as_ptr(engine) as usize;
    ERROR_LISTENERS.with(|listeners| listeners.borrow_mut().insert(id, listener));
}

fn report_error(id: usize, error: JsError) {
    let listener = ERROR_LISTENERS.with(|listeners| listeners.borrow().get(&id).cloned());
    if let Some(listener) = listener {
        listener(kiana_ext_api::types::ExtensionError {
            extension_path: String::new(),
            event: error.kind.as_str().into(),
            error: error.message,
            stack: error.stack,
        });
    } else {
        tracing::warn!(kind = error.kind.as_str(), error = %error.message, "Extension runtime error");
    }
}

/// Wait for ready work without taking the completion receiver away from another
/// waiter. Each consumer subscribes before its first Promise state check.
pub(crate) async fn wait_for_work(
    engine: &JsEngine,
    activity: &mut tokio::sync::watch::Receiver<u64>,
) -> bool {
    let shutdown = engine.shutdown_token();
    let deadline = engine.next_timer_deadline();
    tokio::select! {
        biased;
        _ = shutdown.cancelled() => false,
        changed = activity.changed() => changed.is_ok(),
        _ = async {
            match deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        } => true,
    }
}
