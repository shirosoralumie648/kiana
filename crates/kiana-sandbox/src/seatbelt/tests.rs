#![cfg(unix)]

use std::path::{Path, PathBuf};

use super::*;
use crate::{SandboxError, SandboxPolicy};

const WORKSPACE: &str = "/tmp/kiana-wp08/ws";
const PHYSICAL_WORKSPACE: &str = "/private/tmp/kiana-wp08/ws";
const MACH_DENY: &str = r#"(deny mach-lookup (xpc-service-name-prefix ""))"#;
const FCNTL_DENY: &str = "(deny system-fcntl (fcntl-command 80 110))";
const DARWIN_TIOCSTI: u64 = 0x8001_7472;

fn workspace_policy() -> SandboxPolicy {
    SandboxPolicy::workspace_write_with_roots(vec![WORKSPACE.into()])
}

fn profile(policy: &SandboxPolicy) -> SeatbeltProfile {
    super::profile::build_profile_with_scratch(
        policy,
        &SeatbeltProfileOptions::default(),
        Path::new("/"),
        None,
    )
    .unwrap()
}

fn snapshot_text(text: &str) -> String {
    let (before, unreadable) = text.split_once("; deny unreadable paths\n").unwrap();
    let (_, after) = unreadable.split_once("; end unreadable paths\n").unwrap();
    format!("{before}; deny unreadable paths\n; end unreadable paths\n{after}")
}

#[test]
fn profile_workspace_write_golden() {
    let text = profile(&workspace_policy()).text;
    assert_eq!(
        snapshot_text(&text),
        include_str!("../../tests/fixtures/seatbelt/workspace_write.sbpl")
    );

    let sections = [
        "(version 1)",
        "(deny default)",
        "(allow process-exec)",
        "(allow file-read*)",
        "(allow file-write*\n",
        "(deny file-write-unlink",
        "seatbelt_preferences_policy.sbpl",
        "seatbelt_read_only_platform_defaults.sbpl",
        r#"(allow file-read* (subpath "/Applications"))"#,
        MACH_DENY,
        "(deny file-read*\n",
        "; deny unreadable paths",
        FCNTL_DENY,
        "(deny file-ioctl",
    ];
    let offsets = sections.map(|section| text.find(section).unwrap());
    assert!(offsets.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn profile_is_deterministic() {
    let first = profile(&workspace_policy());
    let second = profile(&workspace_policy());
    assert_eq!(first.text.as_bytes(), second.text.as_bytes());
    assert_eq!(first.definitions, second.definitions);

    let roots = [PathBuf::from("/tmp/work/z"), PathBuf::from("/tmp/work/a")];
    let forward = SandboxPolicy::workspace_write_with_roots(roots.to_vec());
    let reverse = SandboxPolicy::workspace_write_with_roots(roots.into_iter().rev().collect());
    assert_eq!(profile(&forward), profile(&reverse));
}

#[test]
fn profile_read_only_golden() {
    let text = profile(&SandboxPolicy::read_only()).text;
    assert_eq!(
        snapshot_text(&text),
        include_str!("../../tests/fixtures/seatbelt/read_only.sbpl")
    );
    assert!(!text.contains(PHYSICAL_WORKSPACE));
    assert!(!text.contains("(allow file-write* (subpath \"/private/tmp\"))"));
    assert!(!text.contains("(allow file-read* file-write* (literal \"/dev/tty\"))"));
    for device in ["/dev/null", "/dev/ptmx", "/dev/ttys"] {
        assert!(text.contains(device));
    }
    assert_eq!(
        snapshot_text(&profile(&SandboxPolicy::read_only_with_network()).text),
        include_str!("../../tests/fixtures/seatbelt/read_only_network.sbpl")
    );
}

#[test]
fn network_allow_lines_track_policy() {
    for restricted in [SandboxPolicy::read_only(), workspace_policy()] {
        let off = profile(&restricted).text;
        let network_policy = restricted.with_network_access(true);
        let on = profile(&network_policy).text;

        assert_eq!(off.matches("(allow network").count(), 0);
        assert_eq!(off.matches("(allow system-socket").count(), 0);
        let start = on.find("\n(allow network-outbound)\n").unwrap();
        let preferences = on
            .find(concat!(
                "\n",
                include_str!("seatbelt_preferences_policy.sbpl")
            ))
            .unwrap();
        let network = &on[start..preferences];
        assert!(network.contains("(allow network-inbound)"));
        assert!(network.contains(include_str!("seatbelt_network_policy.sbpl")));
        assert!(network.contains("(allow system-socket"));
        assert!(network.contains("(allow mach-lookup"));
        assert!(network.contains(r#"(global-name "com.apple.TrustEvaluationAgent")"#));
        assert!(network.contains("(allow sysctl-read"));
        assert_eq!(off, format!("{}{}", &on[..start], &on[preferences..]));

        let opts = SeatbeltProfileOptions {
            network: false,
            ..Default::default()
        };
        assert_eq!(
            super::profile::build_profile_with_scratch(
                &network_policy,
                &opts,
                Path::new("/"),
                None
            )
            .unwrap()
            .text,
            off
        );
    }
}

#[test]
fn no_allow_default() {
    for policy in [
        SandboxPolicy::read_only(),
        SandboxPolicy::read_only_with_network(),
        workspace_policy(),
        SandboxPolicy::danger_full_access(),
    ] {
        let text = profile(&policy).text;
        assert!(!text.contains("(allow default)"));
        let mut rules = text.lines().filter(|line| line.starts_with('('));
        assert_eq!(rules.next(), Some("(version 1)"));
        assert_eq!(rules.next(), Some("(deny default)"));
    }
}

#[test]
fn profile_escaping_golden() {
    let roots = [
        "/tmp/ws with space",
        "/tmp/ws\"quote",
        "/tmp/ws(paren)",
        "/tmp/ws\\back",
    ];
    let policy = SandboxPolicy::workspace_write_with_roots(roots.map(PathBuf::from).to_vec());
    let text = profile(&policy).text;
    assert_eq!(
        snapshot_text(&text),
        include_str!("../../tests/fixtures/seatbelt/escaping.sbpl")
    );
    for escaped in [
        r#"(subpath "/private/tmp/ws with space")"#,
        r#"(subpath "/private/tmp/ws\"quote")"#,
        r#"(subpath "/private/tmp/ws(paren)")"#,
        r#"(subpath "/private/tmp/ws\\back")"#,
    ] {
        assert!(text.contains(escaped));
    }
}

#[test]
fn rejects_control_chars() {
    let opts = SeatbeltProfileOptions::default();
    for path in [
        "",
        "/tmp/a\nb",
        "/tmp/a\rb",
        "/tmp/a\0b",
        "/tmp/a\tb",
        "/tmp/\u{85}/../ws",
    ] {
        assert!(
            matches!(
                build_profile(&SandboxPolicy::workspace_write(path), &opts),
                Err(SeatbeltProfileError::InvalidPath { path: rejected }) if rejected == Path::new(path)
            ),
            "{path:?}"
        );
        assert!(
            matches!(
                build_profile(
                    &workspace_policy().with_read_only_subpaths(vec![path.into()]),
                    &opts
                ),
                Err(SeatbeltProfileError::InvalidPath { path: rejected }) if rejected == Path::new(path)
            ),
            "{path:?}"
        );
    }
    for path in ["relative/x", "~/ws"] {
        let error = build_profile(&SandboxPolicy::workspace_write(path), &opts).unwrap_err();
        assert!(matches!(
            &error,
            SeatbeltProfileError::NotAbsolute { path: rejected } if rejected == Path::new(path)
        ));
        let message = error.to_string();
        assert!(message.contains("Reason: Seatbelt paths must be absolute"));
        assert!(message.contains(&format!("Context: Relative policy path {path:?}")));
        assert!(message.contains("Next Action: Run `pwd -P`"));
    }
}

#[test]
fn normalizes_paths_idempotently() {
    let pairs = [
        ("/tmp/ws/", "/tmp/ws"),
        ("/tmp/a/../b", "/tmp/b"),
        ("/tmp//ws", "/tmp/ws"),
        ("/tmp/./ws", "/tmp/ws"),
        ("/tmp/a/../../ws", "/ws"),
        ("/tmp/a/..", "/tmp"),
        ("/../ws", "/ws"),
        ("/a/../../../../b", "/b"),
        ("/", "/"),
        ("//", "/"),
        ("/foo/...", "/foo/..."),
        ("/foo/bar//./../baz/.", "/foo/baz"),
    ];
    for (input, expected) in pairs {
        let normalized = normalize_seatbelt_path(Path::new(input), &[]).unwrap();
        assert_eq!(normalized, Path::new(expected), "{input}");
        assert_eq!(
            normalize_seatbelt_path(&normalized, &[]).unwrap(),
            normalized,
            "{input}"
        );
    }
}

#[test]
fn alias_table_maps_tmp() {
    let opts = SeatbeltProfileOptions::default();
    for (input, expected) in [
        ("/tmp", "/private/tmp"),
        ("/tmp/ws", "/private/tmp/ws"),
        ("/private/tmp/ws", "/private/tmp/ws"),
        ("/var/tmp", "/private/var/tmp"),
        ("/tmp-other/ws", "/tmp-other/ws"),
    ] {
        let normalized = normalize_seatbelt_path(Path::new(input), &opts.aliases).unwrap();
        assert_eq!(normalized.to_str(), Some(expected));
        assert_eq!(
            normalize_seatbelt_path(&normalized, &opts.aliases).unwrap(),
            normalized
        );
    }
}

#[test]
fn alias_cycle_reports_the_requested_path() {
    let root = std::env::current_dir().unwrap();
    let first = root.join("first");
    let second = root.join("second");
    let path = first.join("workspace");
    let error = normalize_seatbelt_path(&path, &[(first.clone(), second.clone()), (second, first)])
        .unwrap_err();
    assert!(matches!(
        &error,
        SeatbeltProfileError::AliasCycle { path: rejected } if rejected == &path
    ));
    assert!(error.to_string().contains("Next Action: Run `pwd -P`"));
}

#[test]
fn dedups_identical_subpaths() {
    let opts = SeatbeltProfileOptions {
        scratch: false,
        ..Default::default()
    };
    let policy = SandboxPolicy::workspace_write_with_roots(
        ["/tmp/ws", "/private/tmp/ws", "/tmp/ws/", "/tmp/ws/sub"]
            .map(PathBuf::from)
            .to_vec(),
    )
    .with_read_only_subpaths(
        ["/tmp/ws/.git", "/private/tmp/ws/./.git", "/tmp/ws/.git/"]
            .map(PathBuf::from)
            .to_vec(),
    );
    let result = build_profile(&policy, &opts).unwrap();
    let (write_rules, _) = result.text.split_once("(deny file-read*\n").unwrap();
    for path in [
        "/private/tmp/ws",
        "/private/tmp/ws/sub",
        "/private/tmp/ws/.git",
    ] {
        assert_eq!(
            write_rules
                .matches(&format!(r#"(subpath "{path}")"#))
                .count(),
            1
        );
    }
    assert_eq!(result.definitions.len(), 2);
}

#[cfg(unix)]
#[test]
fn writable_root_rejects_symlink_and_sensitive_rule_covers_both_paths() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let physical = root.join("private's directory");
    let alias = root.join("link");
    std::fs::create_dir(&physical).unwrap();
    std::os::unix::fs::symlink(&physical, &alias).unwrap();
    let opts = SeatbeltProfileOptions::default();

    let requested = alias.join("sub");
    let canonical = physical.join("sub");
    let invalid = SandboxPolicy::workspace_write(&requested);
    let error = build_profile(&invalid, &opts).unwrap_err();
    assert!(matches!(
        &error,
        SeatbeltProfileError::WritableRootSymlink { path, symlink, resolved: Some(resolved) }
            if path == &requested && symlink == &alias && resolved == &canonical
    ));
    let wrapped = build_command(&invalid, &opts, "example", &[]).unwrap_err();
    let SandboxError::Unavailable { reason, .. } = wrapped else {
        panic!("unexpected wrapper error: {wrapped}");
    };
    assert!(reason.contains("Reason: Seatbelt writable roots may not traverse symbolic links"));
    assert!(reason.contains(&format!(
        "Context: Writable root {requested:?} traverses {alias:?}"
    )));
    assert!(reason.contains(&format!("Canonical path {canonical:?}")));
    assert!(reason.contains("Next Action: Replace the affected writable root"));
    assert!(reason.contains(&format!(
        "`--add-dir '{}/private'\\''s directory/sub'`",
        root.display(),
    )));

    let policy = SandboxPolicy::workspace_write(root).with_unreadable_paths(vec![alias.clone()]);
    let text = build_profile(&policy, &opts).unwrap().text;
    for path in [&alias, &physical] {
        let path = normalize_seatbelt_path(path, &opts.aliases).unwrap();
        let path = path.to_str().unwrap();
        assert!(text.contains(&format!(
            "(deny file-read* file-write* (literal \"{path}\")"
        )));
        assert!(text.contains(&format!(
            "(deny network-outbound (remote unix-socket (literal \"{path}\")"
        )));
    }
}

#[cfg(unix)]
#[test]
fn writable_root_reports_an_unresolved_symlink() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let symlink = root.join("link");
    std::os::unix::fs::symlink("link", &symlink).unwrap();
    let error = build_profile(
        &SandboxPolicy::workspace_write(symlink.join("sub")),
        &SeatbeltProfileOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(
        &error,
        SeatbeltProfileError::WritableRootSymlink { symlink: path, resolved: None, .. }
            if path == &symlink
    ));
    assert!(error.to_string().contains("Run `pwd -P` there"));
}

#[cfg(unix)]
#[test]
fn writable_root_reports_a_non_directory_component() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let file = root.join("file with spaces");
    std::fs::write(&file, "fixture").unwrap();
    let requested = file.join("sub");
    let error = build_profile(
        &SandboxPolicy::workspace_write(&requested),
        &SeatbeltProfileOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(
        &error,
        SeatbeltProfileError::PathUnresolved { path, component: Some(component), source }
            if path == &requested && component == &file && source.kind() == std::io::ErrorKind::NotADirectory
    ));
    assert!(error.to_string().contains(&format!(
        "Next Action: Run `ls -ld -- '{}'`",
        file.display(),
    )));
    assert!(std::error::Error::source(&error).is_some());
}

#[cfg(unix)]
#[test]
fn unreadable_path_resolution_error_identifies_the_failing_path() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let symlink = root.join("link");
    std::os::unix::fs::symlink("link", &symlink).unwrap();
    let policy = SandboxPolicy::read_only().with_unreadable_paths(vec!["link".into()]);
    let error = super::profile::build_profile_with_scratch(
        &policy,
        &SeatbeltProfileOptions::default(),
        &root,
        None,
    )
    .unwrap_err();
    assert!(matches!(
        &error,
        SeatbeltProfileError::UnreadablePathUnresolved { cwd, .. } if cwd == &root
    ));
    assert!(error.to_string().contains(&symlink.display().to_string()));
}

#[test]
fn shared_tmp_root_is_not_a_private_scratch_exception() {
    const PRIVATE: &str = "/private/tmp/kiana-private-scratch-test";
    let policy = SandboxPolicy::workspace_write("/private/tmp");
    let text = super::profile::build_profile_with_scratch(
        &policy,
        &SeatbeltProfileOptions::default(),
        Path::new("/private/tmp"),
        Some(Path::new(PRIVATE)),
    )
    .unwrap()
    .text;
    let (before, denied) = text.split_once("(deny file-read*\n").unwrap();
    assert!(before.contains(&format!("(allow file-write* (subpath \"{PRIVATE}\"))")));
    for operation in ["file-read*", "file-write*"] {
        assert!(text.contains(&format!(
            "(deny {operation}\n  (require-all\n    (require-any (literal \"/private/tmp\") (subpath \"/private/tmp\"))\n    (require-not (require-any (literal \"{PRIVATE}\") (subpath \"{PRIVATE}\")))"
        )));
    }
    assert!(!denied.contains("(require-not (require-any (literal \"/private/tmp\")"));
}

#[test]
fn explicit_readable_path_is_exempt_from_scratch_read_deny_only() {
    let path = "/private/tmp/kiana-stdin-readable-path-test.log";
    let policy = SandboxPolicy::read_only()
        .with_readable_paths(vec!["/tmp/kiana-stdin-readable-path-test.log".into()]);
    let text = profile(&policy).text;
    let exception =
        format!("    (require-not (require-any (literal \"{path}\") (subpath \"{path}\")))\n");
    let read_start = text.find("(deny file-read*\n").unwrap();
    let read_end = read_start + text[read_start..].find("  ))\n").unwrap();
    let read_block = &text[read_start..read_end];
    assert_eq!(read_block.matches(&exception).count(), 1, "{read_block}");
    let write_start = text.find("(deny file-write*\n").unwrap();
    let write_end = write_start + text[write_start..].find("  ))\n").unwrap();
    let write_block = &text[write_start..write_end];
    assert!(!write_block.contains(&exception), "{write_block}");
}

#[test]
fn overlapping_write_rules_preserve_exclusions_and_ancestors() {
    let policy = SandboxPolicy::workspace_write_with_roots(
        [
            WORKSPACE,
            "/tmp/kiana-wp08/ws/nested",
            "/tmp/kiana-wp08/ws/nested/sub/locked",
        ]
        .map(PathBuf::from)
        .to_vec(),
    )
    .with_read_only_subpaths(vec!["/tmp/kiana-wp08/ws/nested/sub/locked".into()]);
    let SeatbeltProfile { text, definitions } = profile(&policy);
    for filter in [
        r#"(require-not (literal "/private/tmp/kiana-wp08/ws/nested/sub/locked"))"#,
        r#"(require-not (subpath "/private/tmp/kiana-wp08/ws/nested/sub/locked"))"#,
    ] {
        assert_eq!(text.matches(filter).count(), 3);
    }
    let ancestor = (
        String::from("PROTECTED_ANCESTOR_0"),
        String::from("/private/tmp/kiana-wp08/ws/nested/sub"),
    );
    assert!(definitions.contains(&ancestor));
    let ancestor_deny = text
        .find(r#"(literal (param "PROTECTED_ANCESTOR_0"))"#)
        .unwrap();
    assert!(text.rfind("(allow file-write*").unwrap() < ancestor_deny);
}

#[test]
fn always_on_denies_present() {
    #[cfg(target_os = "macos")]
    assert_eq!(DARWIN_TIOCSTI, libc::TIOCSTI);

    let workspace = tempfile::tempdir().unwrap();
    let workspace_policy = SandboxPolicy::workspace_write(workspace.path().canonicalize().unwrap());
    let ioctl_deny = format!("(deny file-ioctl (ioctl-command {DARWIN_TIOCSTI}))");
    for policy in [
        SandboxPolicy::read_only(),
        SandboxPolicy::read_only_with_network(),
        workspace_policy.clone(),
        workspace_policy.with_network_access(true),
        SandboxPolicy::danger_full_access(),
    ] {
        for opts in [
            SeatbeltProfileOptions::default(),
            SeatbeltProfileOptions {
                network: false,
                scratch: false,
                platform_defaults: false,
                aliases: vec![],
            },
        ] {
            let text = build_profile(&policy, &opts).unwrap().text;
            for rule in [MACH_DENY, FCNTL_DENY, &ioctl_deny, "(allow process-exec)"] {
                assert_eq!(text.matches(rule).count(), 1);
            }
        }
    }
}

#[test]
fn deny_rules_come_after_allows() {
    let text = profile(&workspace_policy().with_network_access(true)).text;
    let mach = text.find(MACH_DENY).unwrap();
    let fcntl = text.find(FCNTL_DENY).unwrap();
    let ioctl = format!("(deny file-ioctl (ioctl-command {DARWIN_TIOCSTI}))");
    let ioctl_offset = text.find(&ioctl).unwrap();
    assert!(text.rfind("(allow mach-lookup").unwrap() < mach);
    assert!(
        text.find(r#"(allow file-read* file-write* file-ioctl (literal "/dev/ptmx"))"#)
            .unwrap()
            < ioctl_offset
    );
    assert!(text.rfind("(allow file-ioctl").unwrap() < ioctl_offset);
    assert!(text.rfind("(allow ").unwrap() < fcntl);
    assert!(mach < fcntl && fcntl < ioctl_offset);
    assert_eq!(text.lines().last(), Some(ioctl.as_str()));
}

#[test]
fn profile_options_surface_is_closed() {
    let SeatbeltProfileOptions {
        network,
        scratch,
        platform_defaults,
        aliases,
    } = SeatbeltProfileOptions::default();
    assert!(network && scratch && platform_defaults);
    assert_eq!(
        aliases,
        [
            (PathBuf::from("/tmp"), PathBuf::from("/private/tmp")),
            (PathBuf::from("/var"), PathBuf::from("/private/var")),
        ]
    );
}

#[cfg(unix)]
#[test]
fn seatbelt_probe_executable_bits() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    assert_eq!(SEATBELT_EXECUTABLE, "/usr/bin/sandbox-exec");
    assert_eq!(
        probe_seatbelt(),
        probe_seatbelt_at(Path::new(SEATBELT_EXECUTABLE))
    );
    let directory = tempfile::tempdir().unwrap();
    let executable = directory.path().join("sandbox-exec");
    assert_eq!(probe_seatbelt_at(&executable), None);
    assert_eq!(probe_seatbelt_at(directory.path()), None);

    fs::write(&executable, "").unwrap();
    for (mode, present) in [(0o644, false), (0o755, true), (0o601, true)] {
        fs::set_permissions(&executable, fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(
            probe_seatbelt_at(&executable),
            present.then(|| executable.clone())
        );
    }
}

#[test]
fn seatbelt_args_argv_shape_is_exact() {
    let opts = SeatbeltProfileOptions::default();
    let policy = workspace_policy();
    let (program, argv) =
        build_command(&policy, &opts, "bash", &["-lc".into(), "echo hi".into()]).unwrap();
    let profile = build_profile(&policy, &opts).unwrap();
    assert_eq!(program, SEATBELT_EXECUTABLE);
    assert_eq!(
        argv,
        [
            "-p",
            &profile.text,
            "-DWRITABLE_ROOT_0=/private/tmp/kiana-wp08/ws",
            "--",
            "bash",
            "-lc",
            "echo hi",
        ]
    );
    assert!(matches!(
        build_command(&policy, &opts, "", &["echo".into()]),
        Err(SandboxError::EmptyCommand)
    ));
}

#[test]
fn seatbelt_args_definition_args_are_single_tokens() {
    let opts = SeatbeltProfileOptions::default();
    let (_, argv) = build_command(&workspace_policy(), &opts, "bash", &[]).unwrap();
    let separator = argv.iter().position(|arg| arg == "--").unwrap();
    let definitions = &argv[2..separator];
    assert_eq!(definitions.len(), 1);
    for definition in definitions {
        let (key, value) = definition
            .strip_prefix("-D")
            .unwrap()
            .split_once('=')
            .unwrap();
        assert!(!key.is_empty());
        assert!(
            key.bytes()
                .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == b'_')
        );
        assert!(!value.is_empty());
        assert!(!value.contains('=') && !value.chars().any(char::is_whitespace));
        assert!(argv[1].contains(&format!(r#"(param "{key}")"#)));
    }

    let policy = SandboxPolicy::workspace_write("/var/sp ace=more");
    let (_, argv) = build_command(&policy, &opts, "bash", &[]).unwrap();
    assert!(argv[1].contains(r#"(literal "/private/var/sp ace=more")"#));
    assert!(argv[2..].iter().all(|arg| !arg.contains("sp ace=more")));
}

#[test]
fn seatbelt_args_profile_is_not_written_to_disk() {
    let policy = SandboxPolicy::read_only();
    let opts = SeatbeltProfileOptions {
        scratch: false,
        ..Default::default()
    };
    let (_, argv) = build_command(&policy, &opts, "/bin/true", &[]).unwrap();
    // The entire profile is available as the inline argument to the executable.
    assert_eq!(
        argv,
        [
            "-p",
            &build_profile(&policy, &opts).unwrap().text,
            "--",
            "/bin/true"
        ]
    );
    assert!(argv[1].contains('\n'));
}

#[test]
fn seatbelt_args_are_not_shell_joined() {
    let opts = SeatbeltProfileOptions::default();
    let args = ["-lc", r#"echo "a b""#, "", "--", "a\nb"].map(str::to_owned);
    let (_, argv) = build_command(&workspace_policy(), &opts, "program with space", &args).unwrap();
    let separator = argv.iter().position(|arg| arg == "--").unwrap();
    assert_eq!(argv[separator + 1], "program with space");
    assert_eq!(&argv[separator + 2..], &args);
}
