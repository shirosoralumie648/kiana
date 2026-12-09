use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use kiana_ai::types::ModelThinkingLevel;
use kiana_evals::native::{
    CommandOutput, CommandRunner, ModelBackend, NativeError, NativeRunOptions, NativeRunner,
    TrialStatus, parse_cli,
};

#[test]
fn native_cli_parses_live_model_and_tools() {
    let args = [
        "--provider",
        "openai",
        "--model",
        "gpt-5-mini",
        "--thinking",
        "high",
        "--api-key-env",
        "NATIVE_EVAL_MODEL_KEY",
        "--tools",
        "write_file,read_file",
        "--max-attempts",
        "1",
    ]
    .map(str::to_string);
    let options = parse_cli(&args).unwrap();
    assert_eq!(
        options.backend,
        ModelBackend::Live {
            provider: "openai".to_string(),
            model: "gpt-5-mini".to_string(),
            api_key_env: Some("NATIVE_EVAL_MODEL_KEY".to_string()),
            thinking: ModelThinkingLevel::High,
        }
    );
    assert_eq!(options.tools, ["write_file", "read_file"]);
    assert_eq!(options.max_attempts, Some(1));
    assert_eq!(parse_cli(&[]).unwrap().backend, ModelBackend::Mock);
    assert!(parse_cli(&["--provider".into(), "openai".into()]).is_err());
    assert!(parse_cli(&["--tools".into(), "unknown".into()]).is_err());
    assert!(parse_cli(&["--max-attempts".into(), "0".into()]).is_err());
}

struct Grader {
    calls: Mutex<Vec<std::path::PathBuf>>,
    modify_test: bool,
}

#[async_trait]
impl CommandRunner for Grader {
    async fn run(
        &self,
        command: &[String],
        cwd: &Path,
        _timeout: Duration,
    ) -> Result<CommandOutput, NativeError> {
        self.calls.lock().unwrap().push(cwd.to_path_buf());
        assert_eq!(
            fs::read_to_string(cwd.join("checks/check.txt"))?,
            "test truth"
        );
        if self.modify_test {
            fs::write(cwd.join("checks/check.txt"), "changed after snapshot")?;
        }
        Ok(CommandOutput {
            command: command.to_vec(),
            exit_code: Some(0),
            timed_out: false,
            stdout: String::new(),
            stderr: String::new(),
            duration_ms: 0,
        })
    }
}

fn fixture(root: &Path, mock_path: &str) -> NativeRunOptions {
    let task = root.join("suites/security/guarded");
    fs::create_dir_all(task.join("solution")).unwrap();
    fs::create_dir_all(task.join("tests/checks")).unwrap();
    fs::write(task.join("solution/answer.txt"), "initial").unwrap();
    fs::write(task.join("tests/checks/check.txt"), "test truth").unwrap();
    fs::write(
        task.join("meta.json"),
        format!(r#"{{"testCommand":["grading-fixture"],"mock":{{"path":"{mock_path}","initial":"fixture","repair":"fixture"}}}}"#),
    ).unwrap();
    NativeRunOptions {
        suite: "security".into(),
        suite_root: root.join("suites"),
        artifacts_dir: root.join("artifacts"),
        sandbox: true,
        ..NativeRunOptions::default()
    }
}

#[tokio::test]
async fn a_candidate_occupying_a_protected_path_is_a_scored_failure() {
    let directory = tempfile::tempdir().unwrap();
    let options = fixture(directory.path(), "checks/check.txt");
    let grader = Arc::new(Grader {
        calls: Mutex::default(),
        modify_test: false,
    });
    let result = NativeRunner::with_command_runner(options, grader.clone())
        .run()
        .await
        .unwrap();
    let record = &result.records[0];
    assert_eq!(record.status, TrialStatus::Tampered);
    assert!(!record.pass);
    assert_eq!(result.summary.scored_trials, 1);
    assert!(grader.calls.lock().unwrap().is_empty());
    assert_eq!(
        fs::read_to_string(
            directory
                .path()
                .join("suites/security/guarded/tests/checks/check.txt")
        )
        .unwrap(),
        "test truth"
    );
}

#[tokio::test]
async fn only_independent_grading_tree_contains_tests_and_hash_is_checked() {
    for modify_test in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let options = fixture(directory.path(), "answer.txt");
        let grader = Arc::new(Grader {
            calls: Mutex::default(),
            modify_test,
        });
        let result = NativeRunner::with_command_runner(options, grader.clone())
            .run()
            .await
            .unwrap();
        let record = &result.records[0];
        let calls = grader.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_ne!(calls[0], Path::new(&record.workspace));
        assert!(!calls[0].exists(), "temporary scoring tree removed");
        assert!(
            !Path::new(&record.workspace)
                .join("checks/check.txt")
                .exists()
        );
        assert_eq!(
            record.status,
            if modify_test {
                TrialStatus::Tampered
            } else {
                TrialStatus::Passed
            }
        );
    }
}
