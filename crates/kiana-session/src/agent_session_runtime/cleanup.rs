use super::*;

impl Drop for AgentSessionRuntime {
    fn drop(&mut self) {
        let session = self.session();
        session.cancel_telemetry();
        session.close_remote_tools();
    }
}
