use super::*;
use std::time::Duration;

#[tokio::test]
async fn synchronous_launcher_panic_reports_failure_and_settles_serve() {
    let messages = Arc::new(Mutex::new(Vec::new()));
    let exchange: CodemodeRemoteExchange = {
        let messages = Arc::clone(&messages);
        Arc::new(move |batch| {
            messages.lock().unwrap().extend(batch);
            Box::pin(async { CodemodeRemoteReply::Null })
        })
    };
    let fake_launcher = |_, _| -> VmLauncher { Arc::new(|_, _| panic!("launch fixture")) };
    let wasm = crate::wasm::load_quickjs_wasm(None)
        .await
        .expect("wasm fixture");
    tokio::time::timeout(
        Duration::from_secs(3),
        serve_remote(
            CodemodeRemoteRequest {
                data: VmStartData {
                    code: "return 1;".to_owned(),
                    tools: Vec::new(),
                    globals: Vec::new(),
                    memory_limit_bytes: None,
                    store: Default::default(),
                    deterministic: None,
                },
                interrupt_budget: None,
            },
            exchange,
            CodemodeServeOptions {
                wasm,
                max_interrupt_budget: None,
                max_memory_limit_bytes: None,
            },
            None,
            fake_launcher,
        ),
    )
    .await
    .expect("a launcher panic must settle the serve future");
    let messages = messages.lock().unwrap();
    assert!(matches!(
        messages.as_slice(),
        [CodemodeRemoteMessage::Failure { error }]
            if error.kind == CodemodeErrorKind::Sandbox && error.message == "launch fixture"
    ));
}
