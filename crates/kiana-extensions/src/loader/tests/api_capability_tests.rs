use kiana_ext_api::{ExtensionCapabilities, ExtensionCapabilityManifest};
use tokio::task::LocalSet;

use crate::ExtensionHost;
use crate::engine::EngineConfig;
use crate::loader::{js_host::JsHostConfig, load_extensions};

#[test]
fn manifest_limits_grants_without_self_authorizing() {
    let root = tempfile::tempdir().unwrap();
    let child = root.path().join("subset");
    std::fs::create_dir(&child).unwrap();
    let mut config = JsHostConfig::default();
    config.capabilities.fs_read_roots = vec![root.path().to_path_buf()];
    config.capabilities.allowed_hosts = vec!["allowed.example".into()];
    config.capabilities.timeout_ms = 100;
    let manifest = ExtensionCapabilityManifest {
        capabilities: ExtensionCapabilities {
            fs_read_roots: vec![child.clone()],
            allowed_hosts: vec!["ALLOWED.example".into(), "other.example".into()],
            shell_exec: true,
            timeout_ms: 200,
            ..Default::default()
        },
    };

    let restricted = config.restrict_to_manifest(&manifest);
    assert_eq!(
        restricted.capabilities.fs_read_roots,
        vec![child.canonicalize().unwrap()]
    );
    assert_eq!(
        restricted.capabilities.allowed_hosts,
        vec!["ALLOWED.example"]
    );
    assert_eq!(restricted.capabilities.timeout_ms, 100);
    assert!(!restricted.capabilities.shell_exec);
    assert_eq!(
        JsHostConfig::default()
            .restrict_to_manifest(&manifest)
            .capabilities,
        ExtensionCapabilities::default()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn default_extension_cannot_reach_sensitive_high_level_hosts() {
    LocalSet::new()
        .run_until(async {
            let host = ExtensionHost::new().unwrap();
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("guarded.mjs");
            std::fs::write(
                &path,
                r#"
            export default async (kiana) => {
                const outcomes = [];
                async function capture(operation) {
                    try {
                        await operation();
                        outcomes.push("allowed");
                    } catch (error) {
                        outcomes.push(error.message);
                    }
                }
                await capture(() => kiana.exec("unused", []));
                await capture(() => __kiana.promise("loader.exec", 12345));
                await capture(() => kiana.setSessionName("cannot change"));
                await capture(() => kiana.on("before_provider_request", () => {}));
                await capture(() => kiana.registerProvider("blocked", {}));
                await capture(() => kiana.getMcpServers());
                kiana.on("session_start", () => {});
                globalThis.capabilityOutcomes = JSON.stringify(outcomes);
            };
        "#,
            )
            .unwrap();
            let result = load_extensions(
                &[path.to_string_lossy().into_owned()],
                &root.path().to_string_lossy(),
                None,
                None,
            )
            .await;
            assert!(result.errors.is_empty(), "{:?}", result.errors);
            assert_eq!(result.extensions.len(), 1);
            let json: String = host
                .engine()
                .eval_script("globalThis.capabilityOutcomes", "<assert>")
                .unwrap();
            let outcomes: Vec<String> = serde_json::from_str(&json).unwrap();
            assert_eq!(outcomes.len(), 6);
            assert!(outcomes[0].contains("shell_exec"), "{outcomes:?}");
            assert!(outcomes[1].contains("authorization"), "{outcomes:?}");
            assert!(outcomes[2].contains("session_mutate"), "{outcomes:?}");
            assert!(outcomes[3].contains("provider_intercept"), "{outcomes:?}");
            assert!(outcomes[4].contains("provider_register"), "{outcomes:?}");
            assert!(outcomes[5].contains("env_read"), "{outcomes:?}");
        })
        .await;
}

#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn approved_exec_uses_generation_timeout_and_filtered_environment() {
    LocalSet::new().run_until(async {
        let root = tempfile::tempdir().unwrap();
        let mut grants = JsHostConfig::default();
        grants.capabilities.shell_exec = true;
        grants.capabilities.timeout_ms = 1_000;
        let host = ExtensionHost::with_js_host_config(EngineConfig::default(), grants).unwrap();
        let path = root.path().join("explicit.mjs");
        std::fs::write(&path, r#"
            export default async function(kiana) {
                const command = await kiana.exec("/bin/sh", ["-c", "printf 'answer:%s' \"${HOME-unset}\""]);
                globalThis.allowedOutput = command.stdout;
                try {
                    await kiana.exec("/bin/sh", ["-c", ":"], {timeout: 1001});
                } catch (error) {
                    globalThis.limitError = error.message;
                }
            }
        "#).unwrap();
        let result = load_extensions(
            &[path.to_string_lossy().into_owned()],
            &root.path().to_string_lossy(),
            None,
            None,
        ).await;
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(host.engine().eval_script::<String>("allowedOutput", "<assert>").unwrap(), "answer:unset");
        assert!(host.engine().eval_script::<String>("limitError", "<assert>")
            .unwrap().contains("timeout_ms"));
    }).await;
}
