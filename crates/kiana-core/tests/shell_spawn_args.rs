use std::path::Path;

use kiana_core::shell::{
    CommandTransport, ComposeShellScriptOptions, ShellConfig, compose_shell_script, shell_argv,
    shell_quote,
};

fn bash_config(args: &[&str], command_transport: Option<CommandTransport>) -> ShellConfig {
    ShellConfig {
        shell: "bash".to_string(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        command_transport,
    }
}

#[test]
fn argv_login_flag_maps_c_to_lc() {
    let config = bash_config(&["-c"], None);
    let (args, diagnostics) = shell_argv(&config, true);
    assert_eq!(args, vec!["-lc".to_string()]);
    assert!(diagnostics.is_empty());

    let config = bash_config(&["-c", "-c"], Some(CommandTransport::Argv));
    let (args, diagnostics) = shell_argv(&config, true);
    assert_eq!(args, vec!["-lc".to_string(), "-c".to_string()]);
    assert!(diagnostics.is_empty());
}

#[test]
fn argv_login_without_login_keeps_c() {
    let config = bash_config(&["-c"], None);
    let (args, diagnostics) = shell_argv(&config, false);
    assert_eq!(args, vec!["-c".to_string()]);
    assert!(diagnostics.is_empty());
}

#[test]
fn argv_login_stdin_transport_keeps_s_with_diagnostic() {
    let config = bash_config(&["-s"], Some(CommandTransport::Stdin));
    let (args, diagnostics) = shell_argv(&config, true);
    assert_eq!(args, vec!["-s".to_string()]);
    assert_eq!(
        diagnostics,
        vec!["shell.login is not supported on the legacy WSL stdin transport".to_string()]
    );
}

#[test]
fn argv_login_without_c_token_prepends_l() {
    let config = bash_config(&["-o", "pipefail"], None);
    let (args, diagnostics) = shell_argv(&config, true);
    assert_eq!(
        args,
        vec!["-l".to_string(), "-o".to_string(), "pipefail".to_string()]
    );
    assert!(diagnostics.is_empty());
}

#[test]
fn script_compose_starts_with_source() {
    let script = compose_shell_script(
        "echo hi",
        &ComposeShellScriptOptions {
            snapshot_path: Some(Path::new("/tmp/snap.sh")),
            extglob_guard: false,
        },
    );
    assert_eq!(script, "source '/tmp/snap.sh' 2>/dev/null || true\necho hi");
    assert_eq!(shell_quote(""), "''");
    assert_eq!(
        shell_quote("/tmp/a's snapshot.sh"),
        "'/tmp/a'\\''s snapshot.sh'"
    );
}

#[test]
fn script_compose_orders_source_prefix_command() {
    let user_command = "echo hi";
    let command = format!("export A=1\n{user_command}");
    let script = compose_shell_script(
        &command,
        &ComposeShellScriptOptions {
            snapshot_path: Some(Path::new("/tmp/snap.sh")),
            extglob_guard: true,
        },
    );
    let source = script.find("source ").unwrap();
    let extglob = script.find("shopt -u extglob").unwrap();
    let prefix = script.find("export A=1").unwrap();
    let user = script.find(user_command).unwrap();
    assert!(source < extglob && extglob < prefix && prefix < user);
    assert_eq!(
        script,
        "source '/tmp/snap.sh' 2>/dev/null || true\nshopt -u extglob 2>/dev/null || true\nexport A=1\necho hi"
    );
}
