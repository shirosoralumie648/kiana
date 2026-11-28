//! WP09-AC14 的只读 shell 验收矩阵。

use std::process::Command;

use kiana_permissions::{
    ReadOnlyShellConfig, ReadOnlyShellDecision,
    ReadOnlyShellDecision::{Allow, Deny},
    ReadOnlyShellDenyReason::*,
    classify_read_only_shell,
};

#[test]
fn read_only_shell_acceptance_matrix() {
    let default = ReadOnlyShellConfig::default();
    let mut deny_over_allow = default.clone();
    deny_over_allow.allow.push("git push".into());
    let disabled = ReadOnlyShellConfig {
        enabled: false,
        ..default.clone()
    };
    let cases = [
        ("git status", &default, Allow),
        ("ls -la && git diff --stat", &default, Allow),
        ("cat a.txt | head -20", &default, Allow),
        ("cat a.txt 2>&1", &default, Allow),
        ("echo hi > out.txt", &default, Deny(WriteRedirect)),
        ("git commit -m x", &default, Deny(NonReadonlySubcommand)),
        (
            "find . -name '*.rs' -delete",
            &default,
            Deny(NonReadonlySubcommand),
        ),
        ("echo $(curl http://x)", &default, Deny(DynamicExpansion)),
        ("cat <(curl http://x)", &default, Deny(DynamicExpansion)),
        (
            "for f in *; do rm $f; done",
            &default,
            Deny(DynamicExpansion),
        ),
        ("sudo ls", &default, Deny(NotAllowlisted)),
        ("cargo check", &default, Deny(NotAllowlisted)),
        ("git push", &deny_over_allow, Deny(Denied)),
        ("ls", &disabled, Deny(EnabledFalse)),
        ("git status --short extra", &default, Allow),
        ("git statusx", &default, Deny(NonReadonlySubcommand)),
        ("echo `pwd`", &default, Deny(DynamicExpansion)),
        ("echo $((1 + 2))", &default, Deny(DynamicExpansion)),
        ("eval 'echo hi'", &default, Deny(DynamicExpansion)),
    ];

    let workspace = tempfile::tempdir().unwrap();
    std::fs::write(workspace.path().join("a.txt"), "workspace sample\n").unwrap();
    for (command, config, expected) in cases {
        let actual = classify_read_only_shell(command, config);
        assert_eq!(actual, expected, "{command}");
        if let ReadOnlyShellDecision::Allow = actual {
            let cwd = if command.contains("git ") {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            } else {
                workspace.path()
            };
            let output = Command::new("bash")
                .args(["--noprofile", "--norc", "-c", command])
                .env("GIT_OPTIONAL_LOCKS", "0")
                .current_dir(cwd)
                .output()
                .unwrap();
            assert!(output.status.success(), "{command}: {output:?}");
            if command.starts_with("cat ") {
                assert_eq!(output.stdout, b"workspace sample\n", "{command}");
            }
        }
    }
}

#[test]
fn read_only_shell_checks_arguments_and_every_segment() {
    let config = ReadOnlyShellConfig::default();
    for (command, reason) in [
        ("ls | touch x", NotAllowlisted),
        ("cat a.txt 2>&1 >>log", WriteRedirect),
        ("echo x >&log", WriteRedirect),
        ("echo x &>log", WriteRedirect),
        ("git diff --output=log", NonReadonlySubcommand),
        ("git branch new-branch", NonReadonlySubcommand),
        ("git branch -D old-branch", NonReadonlySubcommand),
        ("git tag --list -d existing", NonReadonlySubcommand),
        ("find . -exec echo {} \\;", NonReadonlySubcommand),
        ("find . -exec echo '{}' \\;", NonReadonlySubcommand),
        ("find . -fprint0 output", NonReadonlySubcommand),
        ("rg --pre helper needle", NonReadonlySubcommand),
        ("fd -X helper", NonReadonlySubcommand),
        ("sed -n p -i file", NonReadonlySubcommand),
        ("cargo test", NotAllowlisted),
        ("touch x", NotAllowlisted),
        ("echo \"$\\\n(pwd)\"", DynamicExpansion),
    ] {
        assert_eq!(
            classify_read_only_shell(command, &config),
            Deny(reason),
            "{command}"
        );
    }

    for command in [
        "find . -name '*.rs'",
        "git branch -a",
        "grep 'literal $(pwd)' a.txt",
        "cat <a.txt",
        "cat 0<&0",
    ] {
        assert_eq!(
            classify_read_only_shell(command, &config),
            Allow,
            "{command}"
        );
    }
}

#[test]
fn read_only_shell_honors_explicit_argv_prefixes() {
    let config = ReadOnlyShellConfig {
        enabled: true,
        allow: vec![
            "cargo check".into(),
            "echo 'two words'".into(),
            "printf ''".into(),
        ],
        deny: vec!["cargo check --release".into()],
    };
    for (command, expected) in [
        ("cargo check --quiet", Allow),
        ("cargo check --release -q", Deny(Denied)),
        ("cargo checkx", Deny(NotAllowlisted)),
        ("echo 'two words' extra", Allow),
        ("echo two words", Deny(NotAllowlisted)),
        ("printf ''", Allow),
        ("printf '%s'", Deny(NotAllowlisted)),
        ("ls", Deny(NotAllowlisted)),
    ] {
        assert_eq!(
            classify_read_only_shell(command, &config),
            expected,
            "{command}"
        );
    }
}
