use std::fs;
use std::path::Path;

use crate::ops_support::{Workspace, code, run};

fn filename(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.cmd")
    } else {
        name.into()
    }
}

// 空文件夹具，仅设置候选所需的元数据。
fn candidate(dir: &Path, name: &str) {
    let path = dir.join(filename(name));
    fs::File::create(&path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
}

#[test]
fn assistants_lists_cli_and_adapter_separately_without_exposing_paths() {
    let w = Workspace::new();
    let bin = w.root().join("private-bin");
    fs::create_dir(&bin).unwrap();
    candidate(&bin, "codex");
    candidate(&bin, "claude-agent-acp");
    fs::create_dir(bin.join(filename("codex-acp"))).unwrap();
    candidate(&w.cwd, "gemini");
    let nested = w.cwd.join("bin");
    fs::create_dir(&nested).unwrap();
    candidate(&nested, "claude");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(w.cwd.join("gemini"), bin.join("gemini")).unwrap();
        fs::File::create(bin.join("claude")).unwrap();
    }
    let path = std::env::join_paths([Path::new(".."), &w.cwd, &nested, &bin]).unwrap();
    candidate(w.root(), "codex-acp");
    let output = run(w
        .command()
        .env("PATH", path)
        .args(["protocol", "assistants"]));
    code(&output, 0);
    let text = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "(codex)  发现同名文件",
        "(codex-acp)  未发现",
        "(claude)  未发现",
        "(claude-agent-acp)  发现同名文件",
        "(gemini)  未发现",
        "暂不能派活",
        "版本、登录状态和 ACP 兼容性未核实，用量未知",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    assert!(!text.contains("private-bin"));
    assert!(!text.contains(w.root().to_str().unwrap()));
    assert!(output.stderr.is_empty());
    assert!(fs::read_dir(&w.agent).unwrap().next().is_none());
}

#[test]
fn assistants_help_and_invalid_arguments_never_start_a_scan() {
    let w = Workspace::new();
    let help = w.run(&["protocol", "--help"]);
    code(&help, 0);
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .contains("protocol assistants")
    );
    let invalid = w.run(&["protocol", "assistants", "--run"]);
    code(&invalid, 1);
    assert!(invalid.stdout.is_empty());
}
