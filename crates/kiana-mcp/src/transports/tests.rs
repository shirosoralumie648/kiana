use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

#[test]
fn emit_message_calls_listeners_in_registration_order() {
    let events = TransportEvents::new();
    let calls = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let first = Arc::clone(&calls);
    let _a = events.on_message(move |_| {
        first.lock().unwrap().push("a");
        Ok(())
    });
    let second = Arc::clone(&calls);
    let _b = events.on_message(move |_| {
        second.lock().unwrap().push("b");
        Ok(())
    });
    events
        .emit_message(&json!({"jsonrpc":"2.0","method":"m"}))
        .unwrap();
    assert_eq!(*calls.lock().unwrap(), vec!["a", "b"]);
}

#[test]
fn unsubscribe_takes_effect_immediately_even_mid_emit() {
    // TS 的 `Set` 迭代语义（§30.3）：迭代期间删除尚未访问的监听器 → 不会被调用。
    let events = TransportEvents::new();
    let called = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let slot: Arc<Mutex<Option<Subscription>>> = Arc::new(Mutex::new(None));

    let first_calls = Arc::clone(&called);
    let first_slot = Arc::clone(&slot);
    let _first = events.on_message(move |_| {
        first_calls.lock().unwrap().push("first");
        if let Some(second) = first_slot.lock().unwrap().as_ref() {
            second.unsubscribe();
        }
        Ok(())
    });

    let second_calls = Arc::clone(&called);
    let second = events.on_message(move |_| {
        second_calls.lock().unwrap().push("second");
        Ok(())
    });
    *slot.lock().unwrap() = Some(second.clone());

    events.emit_message(&json!({})).unwrap();
    assert_eq!(*called.lock().unwrap(), vec!["first"]);
    assert!(second.is_unsubscribed());
}

#[test]
fn listener_errors_propagate_and_stop_the_loop() {
    // §30.4：TS 的 `emitError`/`emitMessage` 不 try/catch，异常中断后续监听器并抛给调用方。
    let events = TransportEvents::new();
    let called = Arc::new(AtomicUsize::new(0));
    let _failing = events.on_message(|_| Err(McpTransportError::new("listener boom")));
    let after = Arc::clone(&called);
    let _after = events.on_message(move |_| {
        after.fetch_add(1, AtomicOrdering::SeqCst);
        Ok(())
    });
    let error = events.emit_message(&json!({})).unwrap_err();
    assert_eq!(error.to_string(), "listener boom");
    assert_eq!(called.load(AtomicOrdering::SeqCst), 0);
}

/// 回归测试（评审 finding #6）：V8 的 `Set` 迭代会访问**迭代期间新增**的监听器
/// （实测 `["a","b","late"]`）。旧实现用 emit 开始时的 id 快照，新增的要等下一次 emit。
#[test]
fn listeners_added_during_an_emit_run_in_the_same_emit() {
    let events = Arc::new(TransportEvents::new());
    let called = Arc::new(Mutex::new(Vec::<&'static str>::new()));

    let first_calls = Arc::clone(&called);
    let late_events = Arc::clone(&events);
    let _first = events.on_message(move |_| {
        first_calls.lock().unwrap().push("a");
        let late_calls = Arc::clone(&first_calls);
        late_events.on_message(move |_| {
            late_calls.lock().unwrap().push("late");
            Ok(())
        });
        Ok(())
    });
    let second_calls = Arc::clone(&called);
    let _second = events.on_message(move |_| {
        second_calls.lock().unwrap().push("b");
        Ok(())
    });

    events.emit_message(&json!({})).unwrap();
    assert_eq!(*called.lock().unwrap(), vec!["a", "b", "late"]);
}

/// 回归测试（评审 finding #6）：监听器删掉自己时，游标不能跳过紧跟其后的那个。
#[test]
fn a_listener_that_removes_itself_does_not_skip_its_successor() {
    let events = Arc::new(TransportEvents::new());
    let called = Arc::new(Mutex::new(Vec::<&'static str>::new()));

    let self_slot: Arc<Mutex<Option<Subscription>>> = Arc::new(Mutex::new(None));
    let first_calls = Arc::clone(&called);
    let first_slot = Arc::clone(&self_slot);
    let first = events.on_message(move |_| {
        first_calls.lock().unwrap().push("a");
        if let Some(subscription) = first_slot.lock().unwrap().as_ref() {
            subscription.unsubscribe();
        }
        Ok(())
    });
    *self_slot.lock().unwrap() = Some(first);

    let second_calls = Arc::clone(&called);
    let _second = events.on_message(move |_| {
        second_calls.lock().unwrap().push("b");
        Ok(())
    });

    events.emit_message(&json!({})).unwrap();
    assert_eq!(*called.lock().unwrap(), vec!["a", "b"]);
}

#[test]
fn emit_close_fires_at_most_once() {
    let events = TransportEvents::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let _listener = events.on_close(move || {
        counter.fetch_add(1, AtomicOrdering::SeqCst);
        Ok(())
    });
    events.emit_close().unwrap();
    events.emit_close().unwrap();
    assert_eq!(calls.load(AtomicOrdering::SeqCst), 1);
    assert!(events.close_emitted());
    // close 之后新增的监听器不会再被调用（emitClose 已经用掉唯一一次）。
    let late = Arc::new(AtomicUsize::new(0));
    let late_counter = Arc::clone(&late);
    let _late = events.on_close(move || {
        late_counter.fetch_add(1, AtomicOrdering::SeqCst);
        Ok(())
    });
    events.emit_close().unwrap();
    assert_eq!(late.load(AtomicOrdering::SeqCst), 0);
}

#[test]
fn error_listeners_receive_the_normalized_error() {
    let events = TransportEvents::new();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&seen);
    let _listener = events.on_error(move |error| {
        sink.lock().unwrap().push(error.name().to_owned());
        Ok(())
    });
    events
        .emit_error(&McpTransportError::network("socket hang up"))
        .unwrap();
    assert_eq!(*seen.lock().unwrap(), vec!["TypeError"]);
}

#[test]
fn send_options_report_aborts() {
    let token = CancellationToken::new();
    let options = McpTransportSendOptions::with_signal(Some(token.clone()));
    assert!(!options.is_aborted());
    token.cancel();
    assert!(options.is_aborted());
    assert!(!McpTransportSendOptions::none().is_aborted());
}
