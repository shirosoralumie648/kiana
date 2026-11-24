//! `/tasks` 面板的命令层（`tui-panels-design.md` §6）。
//!
//! 打开面板时异步拉取本会话的后台任务记录（`AgentSession::list_background_tasks`），
//! 再挂载 [`TasksDialog`]。取消、刷新都走 `spawn_local`：
//!
//! - `c` 只对未进入终态的任务发起取消请求。命令层异步回填取消结果并刷新快照；
//! - `r` 重新拉取快照，组件按 task id 保留选中行；
//! - 面板关闭后异步结果通过 `Weak`/`Rc` 槽位丢弃，不会操作已卸载的组件。
//!
//! manager 未启用（continuity 关闭）时快照是 [`TasksDialogSnapshot::disabled`]，面板显示
//! `Background tasks are not enabled for this session.`；拉取失败保留 `load_error`。

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use kiana_session::AgentSession;

use crate::components::panel_opening::PanelOpening;
use crate::components::tasks_dialog::{
    TasksDialog, TasksDialogCallbacks, TasksDialogOptions, TasksDialogSnapshot, TasksNotice,
    load_tasks_snapshot, read_output_tail,
};

use super::super::InteractiveMode;
use super::{SelectorCreation, SelectorFocus};

/// 对话框的共享槽位（构造后由刷新/取消回调回填）。
type DialogSlot = Rc<RefCell<Weak<RefCell<TasksDialog>>>>;

impl InteractiveMode {
    /// 打开 `/tasks` 面板：先异步取快照，再挂载选择器。
    pub(crate) fn show_tasks_selector(&mut self) {
        let session = self.session();
        let session_id = session.session_id();
        let weak = self.downgrade();
        tokio::task::spawn_local(async move {
            // The session handle can also change identity before this task is first polled.
            if session.session_id() != session_id {
                return;
            }
            let snapshot = load_snapshot(&session).await;
            if let Some(inner) = weak.upgrade() {
                let mut mode = InteractiveMode { inner };
                if session.session_id() == session_id && mode.session().session_id() == session_id {
                    mode.mount_tasks_selector(session, snapshot);
                }
            }
        });
    }

    /// 用已取好的快照挂载对话框。
    fn mount_tasks_selector(&mut self, session: AgentSession, snapshot: TasksDialogSnapshot) {
        let weak = self.downgrade();
        self.show_selector(move |mode, done| {
            let slot: DialogSlot = Rc::new(RefCell::new(Weak::new()));
            let refresh_generation = Rc::new(Cell::new(0));

            let callbacks = TasksDialogCallbacks {
                on_cancel: {
                    let session = session.clone();
                    let slot = Rc::clone(&slot);
                    let weak = weak.clone();
                    let refresh_generation = Rc::clone(&refresh_generation);
                    Box::new(move |record| {
                        let task_id = record.task_id.clone();
                        let session = session.clone();
                        let slot = Rc::clone(&slot);
                        let weak = weak.clone();
                        let refresh_generation = Rc::clone(&refresh_generation);
                        tokio::task::spawn_local(async move {
                            let result = session.cancel_background_task(&task_id).await;
                            let message = match result {
                                Ok(true) => None,
                                Ok(false) => Some(TasksNotice::info(format!(
                                    "Could not cancel task {task_id}."
                                ))),
                                Err(error) => Some(TasksNotice::error(error.to_string())),
                            };
                            {
                                let Some(dialog) = slot.borrow().upgrade() else {
                                    return;
                                };
                                if let Some(message) = message {
                                    dialog.borrow_mut().set_notice(Some(message));
                                }
                            }
                            refresh_tasks_dialog(&session, &slot, &refresh_generation).await;
                            if let Some(inner) = weak.upgrade() {
                                InteractiveMode { inner }.request_render();
                            }
                        });
                        Ok(true)
                    })
                },
                on_refresh: {
                    let session = session.clone();
                    let slot = Rc::clone(&slot);
                    let weak = weak.clone();
                    let refresh_generation = Rc::clone(&refresh_generation);
                    Box::new(move || {
                        let session = session.clone();
                        let slot = Rc::clone(&slot);
                        let weak = weak.clone();
                        let refresh_generation = Rc::clone(&refresh_generation);
                        tokio::task::spawn_local(async move {
                            refresh_tasks_dialog(&session, &slot, &refresh_generation).await;
                            if let Some(inner) = weak.upgrade() {
                                InteractiveMode { inner }.request_render();
                            }
                        });
                    })
                },
                on_close: Box::new(move || done.finish()),
                // 输出查看是同步的只读读取（32 KiB 尾部）；文件较大也只 seek 尾部，
                // 不阻塞本地任务循环，因此不需要 spawn_local。
                on_load_output: Box::new(|record| {
                    read_output_tail(&record.output_path).map_err(|error| error.to_string())
                }),
            };

            let translator = mode.inner.borrow().render_core_host.translator();
            let dialog = Rc::new(RefCell::new(
                TasksDialog::with_translator(
                    TasksDialogOptions {
                        snapshot,
                        callbacks,
                    },
                    translator,
                )
                .with_deferred_cancel(),
            ));
            dialog.borrow_mut().set_opening(PanelOpening::start(
                super::super::reduced_motion(),
                mode.request_render_callback(),
            ));
            *slot.borrow_mut() = Rc::downgrade(&dialog);
            SelectorCreation {
                component: kiana_tui::layout_node::shared(Rc::clone(&dialog)),
                focus: SelectorFocus::Component,
                dispose: None,
            }
        });
    }
}

/// 并发刷新时只应用最近开始的读取；错误时保留面板已有任务和选择。
async fn refresh_tasks_dialog(session: &AgentSession, slot: &DialogSlot, generation: &Cell<u64>) {
    let current = generation.get() + 1;
    generation.set(current);
    let mut snapshot = load_snapshot(session).await;
    if generation.get() == current
        && let Some(dialog) = slot.borrow().upgrade()
    {
        let mut dialog = dialog.borrow_mut();
        if let Some(error) = snapshot.load_error.take() {
            snapshot = dialog.snapshot().clone().with_load_error(error);
        }
        dialog.set_snapshot(snapshot);
    }
}

/// 拉取一份任务快照；区分“manager 未启用”与“读取失败”。
async fn load_snapshot(session: &AgentSession) -> TasksDialogSnapshot {
    if session.background_task_manager().is_none() {
        return TasksDialogSnapshot::disabled();
    }
    load_tasks_snapshot(|| {
        let session = session.clone();
        async move {
            session
                .list_background_tasks()
                .await
                .map(Some)
                .map_err(|error| error.to_string())
        }
    })
    .await
}
