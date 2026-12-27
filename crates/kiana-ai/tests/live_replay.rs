//! 真模型返回的离线回放测试（普通测试，平时 CI 就会跑）。
//!
//! 回放通过 `StreamOptions.fetch` 把录好的响应喂给真实解析器；不访问网络、不需要密钥。
//! 样例目录是 `tests/fixtures/live-recordings/`，离线播种样例标 `source: "offline-fixture"`，
//! 维护者跑真模型工作流后追加的样例标 `source: "live"`。

use std::collections::HashSet;
use std::path::PathBuf;

use crate::live::{Fixture, load_fixtures, replay_case};

fn recordings_dir() -> PathBuf {
    PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/live-recordings"
    ))
}

#[tokio::test]
async fn replays_all_recorded_cases() {
    let fixtures = load_fixtures(&recordings_dir()).expect("读取回放样例");
    assert!(
        fixtures.len() >= 20,
        "回放样例至少 20 条，实际 {} 条",
        fixtures.len()
    );
    let mut errors = Vec::new();
    for fixture in &fixtures {
        if let Err(error) = replay_case(fixture).await {
            errors.push(error);
        }
    }
    assert!(
        errors.is_empty(),
        "回放失败（{} / {} 条）：\n{}",
        errors.len(),
        fixtures.len(),
        errors.join("\n")
    );
}

#[tokio::test]
async fn corrupted_field_fails_replay() {
    let fixtures = load_fixtures(&recordings_dir()).expect("读取回放样例");
    let original = fixtures
        .iter()
        .find(|fixture| fixture.case == "anthropic_text_basic")
        .expect("缺少 anthropic_text_basic 样例");
    replay_case(original).await.expect("原始样例应回放成功");

    let mut mutated: Fixture = original.clone();
    assert!(
        mutated.response.body.contains("text_delta"),
        "anthropic_text_basic 的响应体应包含 text_delta"
    );
    mutated.response.body = mutated
        .response
        .body
        .replace("text_delta", "text_delta_broken");
    let result = replay_case(&mutated).await;
    assert!(
        result.is_err(),
        "改坏 text_delta 字段后回放必须失败，实际仍通过"
    );
}

#[test]
fn replay_fixtures_have_required_metadata() {
    let fixtures = load_fixtures(&recordings_dir()).expect("读取回放样例");
    let mut seen_cases = HashSet::new();
    for fixture in &fixtures {
        assert_eq!(
            fixture.schema_version, 1,
            "{}: schema_version 必须为 1",
            fixture.case
        );
        assert!(!fixture.case.trim().is_empty(), "样例缺少 case");
        assert!(
            fixture.source == "live" || fixture.source == "offline-fixture",
            "{}: source 只能是 live 或 offline-fixture，实际 {:?}",
            fixture.case,
            fixture.source
        );
        assert!(
            !fixture.recorded_at.trim().is_empty(),
            "{}: 缺少 recorded_at",
            fixture.case
        );
        assert!(
            seen_cases.insert(fixture.case.clone()),
            "样例名重复：{}",
            fixture.case
        );
        let model =
            kiana_ai::compat::get_model(&fixture.provider, &fixture.model).unwrap_or_else(|| {
                panic!(
                    "{}: 目录里找不到模型 {}/{}",
                    fixture.case, fixture.provider, fixture.model
                )
            });
        assert_eq!(
            model.api, fixture.api,
            "{}: fixture api {} 与目录 api {} 不一致",
            fixture.case, fixture.api, model.api
        );
    }
}
