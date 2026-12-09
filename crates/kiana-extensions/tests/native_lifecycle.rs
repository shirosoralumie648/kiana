#![cfg(any(unix, feature = "webassembly"))]

use kiana_extensions::ExtensionHost;

#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use kiana_extensions::{EngineConfig, loader::js_host::JsHostConfig};

#[cfg(unix)]
fn trusted_host() -> ExtensionHost {
    ExtensionHost::with_js_host_config(
        EngineConfig::default(),
        JsHostConfig::trusted_compatibility(),
    )
    .expect("install host")
}

#[cfg(unix)]
#[test]
fn watchdog_excludes_synchronous_host_io() {
    let host = trusted_host();
    let finished = host
        .engine()
        .eval_script_error::<bool>(
            r#"
            const result = JSON.parse(__kiana_host.spawnSync(
                JSON.stringify({ command: "/bin/sh", args: ["-c", "sleep 0.2"], options: {} })
            ));
            let checks = 0;
            for (let i = 0; i < 50000; i++) checks += 1;
            result.status === 0 && checks === 50000
            "#,
            "<sync-host-io>",
        )
        .expect("host time must not consume the JS watchdog budget");
    assert!(finished);
}

#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn repeated_generations_stop_watchers_listeners_and_child_processes() {
    let can_listen = match std::net::TcpListener::bind(("127.0.0.1", 0)) {
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => false,
        Err(error) => panic!("loopback listener probe failed: {error}"),
    };
    tokio::task::LocalSet::new()
        .run_until(async {
            for _ in 0..3 {
                let directory = tempfile::tempdir().expect("watch directory");
                let host = trusted_host();
                let engine = host.engine();
                let path = directory.path().to_str().expect("UTF-8 watch directory");
                engine
                    .with_js(|ctx| {
                        ctx.globals().set("watchPath", path)?;
                        ctx.globals().set("canListen", can_listen)
                    })
                    .expect("publish watch path");
                let runtime = engine.runtime().weak();
                engine
                    .eval_script_error::<()>(
                        r#"
                        let stdout = "";
                        globalThis.resources = Promise.all([
                            __kiana.promise("watch", {path: watchPath, onEvent() {}}),
                            canListen
                                ? __kiana.promise("net.listen", { host: "127.0.0.1", port: 0, onEvent() {} })
                                : {port: 0},
                            __kiana.promise("child.spawn", {
                                command: "/bin/sh",
                                args: ["-c", "sleep 30 & worker=$!; printf '%s\\n' \"$worker\"; wait"],
                                options: {},
                                onEvent(event) {
                                    if (event.type !== "stdout") return;
                                    stdout += Buffer.from(event.b64, "base64").toString();
                                    if (stdout.includes("\n")) globalThis.descendant = Number(stdout.trim());
                                }
                            }),
                        ]).then(([, listener, child]) => {
                            globalThis.port = listener.port;
                            globalThis.childPid = child.pid;
                        }, error => { globalThis.resourceError = String(error); });
                        "#,
                        "<active-native-resources>",
                    )
                    .expect("start native resources");
                let (port, pid, descendant) = tokio::time::timeout(Duration::from_secs(4), async {
                    loop {
                        if let Some(error) = engine
                            .eval_script::<Option<String>>("globalThis.resourceError", "<resource-error>")
                            .expect("read resource error")
                        {
                            panic!("native resource failed: {error}");
                        }
                        let port = engine
                            .eval_script::<Option<u16>>("globalThis.port", "<port>")
                            .expect("read port");
                        let pid = engine
                            .eval_script::<Option<i32>>("globalThis.childPid", "<pid>")
                            .expect("read pid");
                        let descendant = engine
                            .eval_script::<Option<i32>>("globalThis.descendant", "<descendant>")
                            .expect("read descendant");
                        if let (Some(port), Some(pid), Some(descendant)) = (port, pid, descendant) {
                            break (port, pid, descendant);
                        }
                        tokio::task::yield_now().await;
                    }
                }).await.expect("native resources start before timeout");
                assert!(pid > 1 && descendant > 1);
                // Both IDs come from the test's managed child.
                assert_eq!(unsafe { libc::getpgid(descendant) }, pid);
                drop(host);
                tokio::time::timeout(Duration::from_secs(4), async {
                    while runtime.try_ref().is_some() {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("host tasks released their anchored QuickJS runtime");
                if can_listen {
                    std::net::TcpListener::bind(("127.0.0.1", port))
                        .expect("generation released its listener");
                }
                // The signal-zero existence check is restricted to the child started above.
                assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
                assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
                #[cfg(target_os = "linux")]
                tokio::time::timeout(Duration::from_secs(2), async {
                    while let Ok(stat) = std::fs::read_to_string(format!("/proc/{descendant}/stat")) {
                        if stat.rsplit_once(") ").is_some_and(|(_, tail)| tail.starts_with('Z')) {
                            break;
                        }
                        tokio::task::yield_now().await;
                    }
                }).await.expect("descendant stopped with the process group");
            }
        })
        .await;
}

#[cfg(feature = "webassembly")]
#[test]
fn wasm_function_imports_unregister_when_the_instance_is_garbage_collected() {
    for _ in 0..3 {
        let host = ExtensionHost::new().expect("install host");
        let engine = host.engine();
        let baseline = engine.persistent_slot_count();
        engine
            .eval_script_error::<()>(
                r#"
                globalThis.instance = new WebAssembly.Instance(
                    new WebAssembly.Module(new Uint8Array([
                        0,97,115,109,1,0,0,0, 1,5,1,96,0,1,127,
                        2,7,1,1,109,1,102,0,0, 3,2,1,0,
                        7,7,1,3,114,117,110,0,1, 10,6,1,4,0,16,0,11
                    ])),
                    { m: { f: () => 42 } }
                );
                "#,
                "<instantiate-import>",
            )
            .expect("WASM import is registered");
        assert_eq!(engine.persistent_slot_count(), baseline + 1);
        assert_eq!(
            engine
                .eval_script::<i32>("instance.exports.run()", "<call-import>")
                .unwrap(),
            42,
        );
        engine
            .eval_script::<()>("instance = null", "<release-instance>")
            .unwrap();
        engine.run_gc();
        assert_eq!(engine.persistent_slot_count(), baseline);
    }
}
