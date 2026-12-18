//! 析构时取消遥测并关闭远端工具。异步关闭流程仍须由持有运行时的调用方等待。

use super::*;

impl Drop for AgentSessionRuntime {
    fn drop(&mut self) {
        let session = self.session();
        session.cancel_telemetry();
        session.close_remote_tools();
    }
}
