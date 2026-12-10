use std::path::PathBuf;
use std::process::{Command, Output};

use kiana_extensions::host_runtime::{default_js_host_config, host_handle, initialize_with_config};

const PROBE_ARGS: &str = "KIANA_TEST_SETTINGS_PROBE_ARGS";

pub(super) fn command() -> Command {
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command.args([
        "--exact",
        "settings_probe::embedded_child",
        "--ignored",
        "--nocapture",
        "--color",
        "never",
    ]);
    command
}

pub(super) fn set_args(command: &mut Command, args: &[&str]) {
    command.env(
        PROBE_ARGS,
        serde_json::to_string(args).expect("serialize settings probe args"),
    );
}

pub(super) fn strip_harness_output(output: &mut Output) {
    // The child exits directly with the app status, leaving only the test runner's opening line.
    const BANNER: &[u8] = b"\nrunning 1 test\n";
    if output.stdout.starts_with(BANNER) {
        output.stdout.drain(..BANNER.len());
    }
}

#[test]
#[ignore = "subprocess entry point for settings probes"]
fn embedded_child() {
    let Ok(args) = std::env::var(PROBE_ARGS) else {
        return;
    };
    let args: Vec<String> = serde_json::from_str(&args).expect("parse probe args");
    let cwd = std::env::current_dir().expect("probe workspace");
    let agent_dir =
        PathBuf::from(std::env::var_os("KIANA_CODING_AGENT_DIR").expect("probe agent dir"));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("probe runtime");
    let local = tokio::task::LocalSet::new();
    let code = local.block_on(&runtime, async {
        let host = host_handle();
        let mut config = default_js_host_config(Some(&cwd), Some(&agent_dir));
        // Only the isolated probe can observe effective settings through getSettings().
        config.capabilities.env_read = true;
        initialize_with_config(&mut host.borrow_mut(), config).expect("probe extension host");

        let code = kiana_coding_agent::main(args, None).await;
        kiana_coding_agent::Output::process().flush().await;
        code
    });
    drop(local);
    runtime.shutdown_background();
    std::process::exit(code);
}
