use super::*;

/// 钩子类型（`Send` 足够：只在 `start` 的任务里调用一次）。
pub(in crate::remote) type Hook = Box<dyn Fn() + Send>;

/// 按启动命令的程序名匹配；只触发一次。
pub(in crate::remote) static BEFORE_SESSION_INSTALL: Mutex<Option<(String, Hook)>> =
    Mutex::new(None);

/// 按请求的 `op` 匹配，在 `begin_send` 登记 pending 之前调用；只触发一次。
pub(in crate::remote) static BEFORE_PENDING: Mutex<Option<(String, Hook)>> = Mutex::new(None);

pub(super) fn run(slot: &Mutex<Option<(String, Hook)>>, key: &str) {
    let hook = {
        let mut slot = lock(slot);
        if slot.as_ref().is_some_and(|(name, _)| name == key) {
            slot.take().map(|(_, hook)| hook)
        } else {
            None
        }
    };
    if let Some(hook) = hook {
        hook();
    }
}
