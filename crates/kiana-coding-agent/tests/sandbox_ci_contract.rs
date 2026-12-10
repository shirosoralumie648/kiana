use std::fs;
use std::path::Path;
#[cfg(not(target_os = "macos"))]
use std::process::Command;

#[test]
fn ci_sandbox_gate_workflow_runs_sandbox_tests() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let workflow = fs::read_to_string(repo.join(".github/workflows/gate-check.yml"))
        .expect("read gate workflow");
    let (_, verify) = workflow
        .split_once("\n  verify:\n")
        .expect("Linux verify job");
    let (linux, macos) = verify
        .split_once("\n  verify-seatbelt-macos:\n")
        .expect("macOS Seatbelt job");
    let (linux_steps, verify_record) = linux
        .split_once("VERIFY_COMMAND:")
        .expect("recorded Linux verification command");

    let nextest = "cargo nextest run --locked";
    let live = format!("{nextest} -p kiana-sandbox --test seatbelt_live");
    let linux_live = format!("{live} --no-tests=pass");
    let crates = "-p kiana-sandbox -p kiana-config";
    for (section, name) in [
        (linux_steps, "Linux steps"),
        (verify_record, "VERIFY_COMMAND"),
    ] {
        let (_, packages) = section
            .split_once(&format!("{nextest} --tests "))
            .unwrap_or_else(|| panic!("{name} must run the locked integration tests"));
        let (packages, _) = packages.split_once("--profile").expect("nextest profile");
        assert!(packages.contains(crates), "{name} must test both crates");
        assert!(
            section.contains(&linux_live),
            "{name} must allow zero live tests"
        );
    }
    for expected in [
        "runs-on: macos-15",
        &format!("run: {live}"),
        &format!("run: {nextest} {crates}"),
    ] {
        assert!(
            macos.lines().any(|line| line.trim() == expected),
            "macOS job is missing {expected:?}"
        );
    }

    let script = repo.join("scripts/verify-seatbelt-macos.sh");
    let metadata = fs::metadata(&script).expect("find local Seatbelt verification script");
    assert!(metadata.is_file(), "{script:?} must be a file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        assert_ne!(
            metadata.permissions().mode() & 0o111,
            0,
            "{script:?} must be executable"
        );
    }
    #[cfg(not(target_os = "macos"))]
    {
        let output = Command::new("bash")
            .arg(&script)
            .current_dir(&repo)
            .output()
            .expect("run local Seatbelt verification script");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("skipped"),
            "{output:?}"
        );
    }
}
