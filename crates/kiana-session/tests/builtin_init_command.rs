//! 验证 `/init` 在会话中的展开、排队和用户模板覆盖。

mod common;

use common::{HarnessOptions, create_harness, faux_text_response, get_user_texts, run};
use kiana_resources::loader::PromptsResult;
use kiana_resources::prompts::{LoadPromptTemplatesOptions, load_prompt_templates};
use kiana_session::agent_session::PromptOptions;

#[tokio::test]
async fn init_expands_in_prompt_and_queued_paths() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let session = &harness.session;
        assert!(session.resource_loader().get_prompts().prompts.is_empty());
        let templates = session.prompt_templates();
        let [init] = templates.as_slice() else {
            panic!("expected one builtin template");
        };
        assert_eq!(init.name, "init");
        assert_eq!(init.file_path, "builtin:init");
        assert_eq!(init.source_info.path, "builtin:init");
        assert_eq!(init.source_info.source, "builtin");
        assert!(init.argument_hint.is_none());
        assert!(
            init.content
                .starts_with("Please analyze this codebase and create an AGENTS.md file")
        );
        assert!(init.content.contains("What to add:"));
        assert!(init.content.contains("# AGENTS.md"));

        harness.set_responses(vec![faux_text_response("ok")]);
        session
            .prompt("/init".into(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(get_user_texts(&harness), [init.content.as_str()]);

        session.steer("/init".into(), None, None).await.unwrap();
        assert_eq!(session.get_steering_messages(), [init.content.as_str()]);
        session.clear_queue();

        session.follow_up("/init".into(), None, None).await.unwrap();
        assert_eq!(session.get_follow_up_messages(), [init.content.as_str()]);
        harness.set_responses(vec![faux_text_response("ok"); 2]);
        session
            .prompt("start next turn".into(), PromptOptions::default())
            .await
            .unwrap();
        session.wait_for_idle().await;
        assert_eq!(
            get_user_texts(&harness),
            [
                init.content.as_str(),
                "start next turn",
                init.content.as_str()
            ]
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn user_init_template_overrides_builtin_and_unknown_commands_unchanged() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let session = &harness.session;
        let builtin = session.prompt_templates().remove(0);
        harness.set_responses(vec![faux_text_response("ok"); 4]);
        for (input, options) in [
            ("/init foo bar", PromptOptions::default()),
            ("/initialize", PromptOptions::default()),
            ("/initx", PromptOptions::default()),
            (
                "/init",
                PromptOptions {
                    expand_prompt_templates: Some(false),
                    ..Default::default()
                },
            ),
        ] {
            session.prompt(input.into(), options).await.unwrap();
        }
        assert_eq!(
            get_user_texts(&harness),
            [builtin.content.as_str(), "/initialize", "/initx", "/init"]
        );

        harness.cleanup();
        drop(harness);

        let temp_dir = tempfile::tempdir().unwrap();
        let agent_dir = temp_dir.path().join("agent");
        let prompts = agent_dir.join("prompts");
        std::fs::create_dir_all(&prompts).unwrap();
        std::fs::write(prompts.join("init.md"), "USER INIT").unwrap();
        let loaded = load_prompt_templates(LoadPromptTemplatesOptions {
            cwd: temp_dir.path().to_string_lossy().into_owned(),
            agent_dir: agent_dir.to_string_lossy().into_owned(),
            prompt_paths: Vec::new(),
            include_defaults: true,
        });
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp_dir),
            prompts: Some(PromptsResult {
                prompts: loaded.templates,
                diagnostics: loaded.diagnostics,
            }),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        let templates = session.prompt_templates();
        let [init] = templates.as_slice() else {
            panic!("expected one user template");
        };
        assert_eq!(init.name, "init");
        assert_eq!(init.content, "USER INIT");
        harness.set_responses(vec![faux_text_response("ok")]);
        session
            .prompt("/init".into(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(get_user_texts(&harness), ["USER INIT"]);
        harness.cleanup();
    })
    .await;
}
