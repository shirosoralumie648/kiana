use super::*;

#[test]
fn a_blocking_job_rejected_by_a_closed_runtime_releases_its_cache_slot() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let closed_handle = runtime.handle().clone();
    drop(runtime);

    let temp =
        std::env::temp_dir().join(format!("kiana-abandoned-load-{}.wasm", std::process::id()));
    let slot = slot_for(Some(&temp));
    {
        let _entered = closed_handle.enter();
        begin_load(Some(temp.clone()), Arc::clone(&slot));
    }

    let next_runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    next_runtime.block_on(async {
        let mut result = slot.result.subscribe();
        let failure = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            result.wait_for(Option::is_some),
        )
        .await
        .expect("the rejected job must publish an error")
        .unwrap();
        assert_eq!(
            failure.as_ref().unwrap().as_ref().unwrap_err().message,
            "QuickJS compilation did not start"
        );
        drop(failure);
        assert!(!Arc::ptr_eq(&slot, &slot_for(Some(&temp))));
        let retry = load_quickjs_wasm(Some(&temp))
            .await
            .expect_err("missing wasm file");
        assert!(retry.message.starts_with("ENOENT:"));
    });
}

/// 等到某路径的第 `want` 次 `compile()` 已经开始（钩子在 sleep 之前记录路径）。
async fn wait_until_compiling(path: &Path, want: usize) {
    for _ in 0..2000 {
        if test_hooks::count_for(path) >= want {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    panic!("compile did not start: {:?}", path);
}

// 并发调用同一路径只编译一次（TS 缓存的是 Promise，并发调用共享同一次读取+编译）；
// 失败时并发调用者共享同一次尝试，失败后槽位被摘掉，下一次调用重新编译。
//
// 重叠是**确定**制造的：先放一个调用者进去，等它进入 `compile()`（钩子里的 300 ms
// 延迟保证窗口很宽），再放其余调用者。用 barrier 会依赖任务调度时机。
#[tokio::test]
async fn cache_is_promise_equivalent_for_success_and_failure() {
    use std::sync::atomic::Ordering;

    let dir = std::env::temp_dir().join(format!("kiana-codemode-cache-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    test_hooks::DELAY_MS.store(300, Ordering::SeqCst);

    let path = dir.join("tiny.wasm");
    std::fs::write(&path, b"\0asm\x01\0\0\0").unwrap();

    let first = {
        let path = path.clone();
        tokio::spawn(async move { load_quickjs_wasm(Some(&path)).await })
    };
    wait_until_compiling(&path, 1).await;
    assert!(
        !first.is_finished(),
        "the current-thread runtime advances during compilation"
    );
    first.abort();
    assert!(
        first
            .await
            .expect_err("first waiter cancelled")
            .is_cancelled()
    );
    let mut tasks = Vec::new();
    for _ in 0..3 {
        let path = path.clone();
        tasks.push(tokio::spawn(
            async move { load_quickjs_wasm(Some(&path)).await },
        ));
    }
    for task in tasks {
        assert!(task.await.expect("task").is_ok());
    }
    assert_eq!(
        test_hooks::count_for(&path),
        1,
        "concurrent success shares one compile"
    );

    assert!(load_quickjs_wasm(Some(&path)).await.is_ok());
    assert_eq!(test_hooks::count_for(&path), 1);

    let missing = dir.join("missing-concurrent.wasm");
    let first = {
        let missing = missing.clone();
        tokio::spawn(async move { load_quickjs_wasm(Some(&missing)).await })
    };
    wait_until_compiling(&missing, 1).await;
    let mut tasks = vec![first];
    for _ in 0..2 {
        let missing = missing.clone();
        tasks.push(tokio::spawn(async move {
            load_quickjs_wasm(Some(&missing)).await
        }));
    }
    for task in tasks {
        let error = task.await.expect("task").expect_err("missing file");
        assert_eq!(
            error.message,
            format!(
                "ENOENT: no such file or directory, open '{}'",
                missing.display()
            )
        );
    }
    assert_eq!(
        test_hooks::count_for(&missing),
        1,
        "one attempt for three callers"
    );

    // 失败已从缓存摘除：下一次调用重新尝试（TS 的 `modules.delete`）。
    assert!(load_quickjs_wasm(Some(&missing)).await.is_err());
    assert_eq!(test_hooks::count_for(&missing), 2);

    test_hooks::DELAY_MS.store(0, Ordering::SeqCst);
    std::fs::remove_dir_all(&dir).ok();
}

// 一次失败的调用不能删掉别的调用者已经存好的成功槽位（`evict` 的 ptr_eq 保护）。
#[test]
fn a_failed_cell_never_evicts_a_stored_success() {
    let key = Path::new("/kiana-test/evict-race/quickjs.wasm");
    let success = slot_for(Some(key));
    let module = compile_quickjs_wasm(None).expect("embedded quickjs.wasm compiles");
    success.result.send_replace(Some(Ok(module)));

    // 另一个（更早的、编译失败的）调用者拿着不同的槽位来摘槽。
    let stale = Slot::default();
    evict(Some(key), &stale);
    assert!(
        slot_for(Some(key)).result.borrow().is_some(),
        "a stale failure must not evict the stored success"
    );

    // 自己的槽位才会被摘掉。
    evict(Some(key), &success);
    assert!(slot_for(Some(key)).result.borrow().is_none());
    assert!(
        success.result.borrow().is_some(),
        "existing holders keep the value"
    );
}

#[tokio::test]
async fn a_path_replacement_is_reloaded_in_the_same_process() {
    let dir = std::env::temp_dir().join(format!(
        "kiana-codemode-cache-replacement-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("source.wasm");
    let replacement = dir.join("replacement");
    let valid = b"\0asm\x01\0\0\0";
    std::fs::write(&path, valid).unwrap();
    let original = load_quickjs_wasm(Some(&path)).await.unwrap();
    std::fs::write(&replacement, b"invalid!").unwrap();
    std::fs::rename(&replacement, &path).unwrap();
    assert!(load_quickjs_wasm(Some(&path)).await.is_err());
    std::fs::write(&path, valid).unwrap();
    let rebuilt = load_quickjs_wasm(Some(&path)).await.unwrap();
    assert!(!Arc::ptr_eq(&original.module(), &rebuilt.module()));
    std::fs::remove_dir_all(&dir).unwrap();
}
