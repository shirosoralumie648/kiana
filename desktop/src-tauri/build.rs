fn main() {
    println!("cargo:rerun-if-env-changed=TARGET");
    if let Ok(target) = std::env::var("TARGET") {
        println!("cargo:rustc-env=KIANA_DESKTOP_TARGET={target}");
    }
    #[cfg(feature = "tauri-runtime")]
    {
        // 在 Tauri v2 ACL 层显式注册全部 17 条 IPC 命令，确保 mini 窗口能力清单生效。
        const COMMANDS: &[&str] = &[
            "focus_use",
            "inbox_read",
            "inbox_ack",
            "attention_claim",
            "attention_response",
            "detail_read",
            "approval_decide",
            "notify_ack",
            "work_command",
            "settings_describe",
            "settings_apply",
            "evidence_open",
            "approval_decide_batch",
            "host_status",
            "host_restart",
            "logs_tail",
            "schema_get",
        ];
        tauri_build::try_build(
            tauri_build::Attributes::new()
                .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
        )
        .expect("failed to run tauri-build");
    }
}
