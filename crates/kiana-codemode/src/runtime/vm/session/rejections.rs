use super::Session;
use crate::runtime::protocol::WorkerToHostMessage;
use crate::types::CodemodeOutputItem;

impl Session {
    pub(super) fn post_rejection_warnings(&mut self) {
        let state = self.store.data_mut();
        let rejections = std::mem::take(&mut state.rejections);
        state.reported_rejections += rejections.len();
        for rejection in rejections {
            // A Proxy could run its own traps during inspection. Only ask the prelude to
            // describe ordinary values, and keep the generic warning if inspection fails.
            let reason = rejection.reason;
            let detail = if reason == 0 {
                "an unavailable reason".to_string()
            } else if self
                .exports
                .qjs_is_proxy
                .call(&mut self.store, reason)
                .is_ok_and(|is_proxy| is_proxy == 0)
            {
                match self.exports.call(
                    &mut self.store,
                    self.describe_rejection,
                    self.api,
                    &[reason],
                ) {
                    Ok(value) => {
                        let detail = self.exports.to_string(&mut self.store, value);
                        self.exports.free(&mut self.store, value);
                        detail
                    }
                    Err(_) => "an unavailable reason".to_string(),
                }
            } else {
                "an object".to_string()
            };
            self.exports.free(&mut self.store, rejection.promise);
            self.exports.free(&mut self.store, reason);
            self.post(WorkerToHostMessage::Output {
                item: CodemodeOutputItem::console(format!(
                    "Warning: Unhandled Promise rejection: {detail}. Await the promise or attach a rejection handler."
                )),
            });
        }
    }
}
