use std::time::{Duration, Instant};

use super::*;

const SCALAR: &str = r#"(module
    (func (export "answer") (param i32) (result i32) local.get 0 i32.const 2 i32.add)
    (func (export "spin") (loop br 0))
)"#;

fn manifest(wat: &str) -> WasmPluginManifest {
    WasmPluginManifest::new(WasmPluginSource::Bytes(wat.as_bytes().to_vec()))
}

fn pool(manifest: WasmPluginManifest, slots: usize) -> WasmPluginPool {
    let host = WasmPluginHost::new().unwrap();
    WasmPluginPool::new(host.compile(manifest).unwrap(), slots).unwrap()
}

async fn wait_until_full(pool: &WasmPluginPool) {
    tokio::time::timeout(Duration::from_secs(1), async {
        while pool.slots.available_permits() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn calls_wat_exports_from_multiple_workers() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<WasmPluginHost>();
    send_sync::<CompiledWasmPlugin>();
    send_sync::<WasmPluginPool>();
    send_sync::<WasmCancelHandle>();

    let pool = pool(manifest(SCALAR), 2);
    let calls = (0..16)
        .map(|number| {
            let pool = pool.clone();
            tokio::spawn(async move { pool.call::<_, i32>("answer", number).await.unwrap() })
        })
        .collect::<Vec<_>>();
    for (number, call) in calls.into_iter().enumerate() {
        assert_eq!(call.await.unwrap(), number as i32 + 2);
    }
}

#[tokio::test]
async fn epoch_timeout_interrupts_guest_and_releases_slot() {
    let pool = pool(
        WasmPluginManifest {
            timeout_ms: 75,
            ..manifest(SCALAR)
        },
        1,
    );
    let started = Instant::now();
    let result = pool.call::<_, ()>("spin", ()).await;
    assert!(
        matches!(result, Err(WasmPluginError::TimedOut)),
        "{result:?}"
    );
    assert!(started.elapsed() >= Duration::from_millis(75));
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(pool.call::<_, i32>("answer", 40).await.unwrap(), 42);
}

#[test]
fn timeout_includes_waiting_for_a_tokio_blocking_worker() {
    let pool = pool(
        WasmPluginManifest {
            timeout_ms: 50,
            ..manifest(SCALAR)
        },
        1,
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    let (release, block) = std::sync::mpsc::channel();
    let blocker = runtime.spawn_blocking(move || block.recv());
    let result = runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_millis(500),
            pool.call::<_, i32>("answer", 40),
        )
        .await
    });
    release.send(()).unwrap();
    runtime.block_on(blocker).unwrap().unwrap();
    assert!(
        matches!(result, Ok(Err(WasmPluginError::TimedOut))),
        "{result:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn handle_cancels_only_its_guest_and_waiters() {
    let pool = pool(
        WasmPluginManifest {
            timeout_ms: 2_000,
            ..manifest(SCALAR)
        },
        2,
    );
    let cancel = pool.cancel_handle();
    let cancel_neighbor = pool.cancel_handle();
    let started = Instant::now();
    let spin = tokio::spawn({
        let pool = pool.clone();
        let cancel = cancel.clone();
        async move { pool.call_with_cancel::<_, ()>("spin", (), &cancel).await }
    });
    let neighbor = tokio::spawn({
        let pool = pool.clone();
        let cancel = cancel_neighbor.clone();
        async move { pool.call_with_cancel::<_, ()>("spin", (), &cancel).await }
    });
    wait_until_full(&pool).await;
    let waiting = tokio::spawn({
        let pool = pool.clone();
        let cancel = cancel.clone();
        async move { pool.call_with_cancel::<_, i32>("answer", 40, &cancel).await }
    });
    std::thread::spawn(move || cancel.cancel()).join().unwrap();
    assert!(matches!(
        spin.await.unwrap(),
        Err(WasmPluginError::Cancelled)
    ));
    assert!(matches!(
        waiting.await.unwrap(),
        Err(WasmPluginError::Cancelled)
    ));
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(pool.call::<_, i32>("answer", 40).await.unwrap(), 42);
    assert!(!neighbor.is_finished());
    cancel_neighbor.cancel();
    assert!(matches!(
        neighbor.await.unwrap(),
        Err(WasmPluginError::Cancelled)
    ));
}

#[tokio::test]
async fn dropping_a_call_cancels_its_worker_and_releases_the_slot() {
    let pool = pool(manifest(SCALAR), 1);
    let spin = tokio::spawn({
        let pool = pool.clone();
        async move { pool.call::<_, ()>("spin", ()).await }
    });
    wait_until_full(&pool).await;
    spin.abort();
    assert!(spin.await.unwrap_err().is_cancelled());
    let answer = tokio::time::timeout(
        Duration::from_millis(500),
        pool.call::<_, i32>("answer", 40),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(answer, 42);
}

#[tokio::test]
async fn epoch_bounds_guest_start_functions() {
    let wat = "(module (func $start (loop br 0)) (start $start) (func (export \"call\")))";
    let pool = pool(
        WasmPluginManifest {
            timeout_ms: 50,
            ..manifest(wat)
        },
        1,
    );
    let result = pool.call::<_, ()>("call", ()).await;
    assert!(
        matches!(result, Err(WasmPluginError::TimedOut)),
        "{result:?}"
    );
}

#[tokio::test]
async fn store_limits_deny_initial_and_grown_memory_over_the_cap() {
    let growth = pool(
        WasmPluginManifest {
            max_memory_pages: 1,
            ..manifest(
                r#"(module (memory 1) (func (export "grow") (result i32) i32.const 1 memory.grow))"#,
            )
        },
        1,
    );
    let error = growth.call::<_, i32>("grow", ()).await.unwrap_err();
    assert!(error.to_string().contains("memory"), "{error}");
    let initial = pool(
        WasmPluginManifest {
            max_memory_pages: 1,
            ..manifest(r#"(module (memory 2) (func (export "start")))"#)
        },
        1,
    );
    let error = initial.call::<_, ()>("start", ()).await.unwrap_err();
    assert!(error.to_string().contains("memory"), "{error}");
}

#[tokio::test]
async fn imports_see_read_only_config_and_only_explicit_file_names() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("example.txt");
    std::fs::write(&file, b"ok").unwrap();
    let mut manifest = manifest(
        r#"(module
        (import "kiana" "config_get" (func $config (param i32 i32 i32 i32) (result i32)))
        (import "kiana" "file_read" (func $file (param i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (data (i32.const 0) "name")
        (data (i32.const 16) "file")
        (data (i32.const 32) "other")
        (func (export "config") (result i32)
            (drop (call $config (i32.const 0) (i32.const 4) (i32.const 256) (i32.const 16)))
            (i32.load8_u (i32.const 256)))
        (func (export "file") (result i32)
            (drop (call $file (i32.const 16) (i32.const 4) (i32.const 256) (i32.const 16)))
            (i32.load8_u (i32.const 256)))
        (func (export "denied") (result i32)
            (call $file (i32.const 32) (i32.const 5) (i32.const 256) (i32.const 16))))"#,
    );
    manifest.config.insert("name".into(), "Ada".into());
    manifest.allowed_paths.insert("file".into(), file.clone());
    let pool = pool(manifest, 1);
    std::fs::write(file, b"changed").unwrap();
    assert_eq!(
        pool.call::<_, i32>("config", ()).await.unwrap(),
        i32::from(b'A')
    );
    assert_eq!(
        pool.call::<_, i32>("file", ()).await.unwrap(),
        i32::from(b'o')
    );
    let error = pool.call::<_, i32>("denied", ()).await.unwrap_err();
    assert!(error.to_string().contains("file is not allowed"), "{error}");
}

#[tokio::test]
async fn http_import_denies_unlisted_hosts_before_network_io() {
    let pool = pool(
        manifest(
            r#"(module
        (import "kiana" "http_get" (func $get (param i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (data (i32.const 0) "https://example.com")
        (func (export "run") (result i32)
            (call $get (i32.const 0) (i32.const 19) (i32.const 256) (i32.const 16))))"#,
        ),
        1,
    );
    let error = pool.call::<_, i32>("run", ()).await.unwrap_err();
    assert!(
        error.to_string().contains("HTTP host is not allowed"),
        "{error}"
    );
}
