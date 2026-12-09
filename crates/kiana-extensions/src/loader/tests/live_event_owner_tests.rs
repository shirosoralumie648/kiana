use rquickjs::Value;

use crate::engine::JsEngine;

use super::api_events::{LiveEventGuard, live_event_value};

#[test]
fn live_event_value_is_private_to_its_originating_context() {
    let first = JsEngine::new().unwrap();
    let second = JsEngine::new().unwrap();
    first.with_js(|ctx| {
        let value = Value::new_int(ctx, 7);
        let _guard = LiveEventGuard::enter("event", &value);
        assert!(live_event_value("event", first.context_id()).is_some());
        second.with_js(|_| {
            assert!(live_event_value("event", second.context_id()).is_none());
        });
    });
    assert!(live_event_value("event", first.context_id()).is_none());
}
