//! 全局函数与工具在宿主中可以并发执行。

use super::{Arc, CodemodeTool, Mutex, Value, tool};
use tokio::sync::Notify;

/// 脚本返回会取消未完成的调用。让 echo 等第二次 attach 记下参数，
/// 这样脚本仍然不 await 它，也不用假设两个宿主任务按启动顺序运行。
pub(super) fn attach_and_echo(seen: Arc<Mutex<Vec<Value>>>) -> (CodemodeTool, CodemodeTool) {
    let recorded = Arc::new(Notify::new());
    let attach = {
        let recorded = Arc::clone(&recorded);
        tool("attach", move |args, _context| {
            let mut seen = seen.lock().expect("seen mutex");
            seen.push(args);
            if seen.len() == 2 {
                recorded.notify_one();
            }
            Box::pin(async { Ok(Value::Null) })
        })
    };
    let echo = tool("echo", move |args, _context| {
        let recorded = Arc::clone(&recorded);
        Box::pin(async move {
            recorded.notified().await;
            Ok(args)
        })
    });
    (attach, echo)
}
