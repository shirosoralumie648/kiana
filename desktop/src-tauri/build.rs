fn main() {
    println!("cargo:rerun-if-env-changed=TARGET");
    if let Ok(target) = std::env::var("TARGET") {
        println!("cargo:rustc-env=KIANA_DESKTOP_TARGET={target}");
    }
    #[cfg(feature = "tauri-runtime")]
    {
        // Register native IPC commands with the main window capability.
        const COMMANDS: &[&str] = &[
            "get_daemon_endpoint",
            "pick_folder",
            "host_status",
            "host_restart",
            "logs_tail",
            "get_sync_status",
            "verify_update_package",
            "save_diagnostics_bundle",
        ];
        tauri_build::try_build(
            tauri_build::Attributes::new()
                .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
        )
        .expect("failed to run tauri-build");
    }
}
