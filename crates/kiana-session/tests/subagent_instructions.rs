//! 验证子代理从父会话的资源快照继承项目指令，以及定义中的继承开关。

use crate::common;

use common::{HarnessOptions, create_harness, run};
use kiana_ext_api::system_prompt::ContextFile;
use kiana_session::agent_definition::{
    AgentDefinition, AgentDefinitionSource, builtin_agent_definitions, parse_markdown_definition,
};

const HEADER: &str = "Project-specific instructions and guidelines:";
const RULE: &str = "PROJECT RULE 42";

fn parent_with_instructions() -> HarnessOptions {
    HarnessOptions {
        agents_files: Some(vec![ContextFile {
            path: "/repo/AGENTS.md".into(),
            content: RULE.into(),
        }]),
        ..Default::default()
    }
}

fn builtin(name: &str) -> AgentDefinition {
    builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == name)
        .unwrap_or_else(|| panic!("missing builtin agent {name}"))
}

#[tokio::test]
async fn subagent_system_prompt_includes_parent_project_context() {
    run(async {
        let harness = create_harness(parent_with_instructions()).await;
        let parent = harness.session.subagent_parent_context();
        let context = parent.project_context.as_deref().expect("project context");
        assert_eq!(
            context,
            format!("{HEADER}\n\n<project_instructions path=\"/repo/AGENTS.md\">\n{RULE}\n</project_instructions>")
        );
        let debug = format!("{parent:?}");
        assert!(debug.contains("project_context: true"));
        assert!(!debug.contains(RULE));

        let runtime = harness
            .session
            .prepare_subagent(builtin("general-purpose"), Default::default())
            .expect("prepare general-purpose");
        assert!(runtime.system_prompt().ends_with(&format!("\n\n{context}")));
        harness.cleanup();

        let harness = create_harness(HarnessOptions::default()).await;
        let parent = harness.session.subagent_parent_context();
        assert!(parent.project_context.is_none());
        assert!(format!("{parent:?}").contains("project_context: false"));
        let runtime = harness
            .session
            .prepare_subagent(builtin("general-purpose"), Default::default())
            .expect("prepare general-purpose without instructions");
        assert!(!runtime.system_prompt().contains(HEADER));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn omit_claude_md_subagents_exclude_project_context() {
    run(async {
        let harness = create_harness(parent_with_instructions()).await;
        // 审查要对照项目规则，所以 reviewer 会带上项目指令（#395）。
        let builtins = [("explore", true), ("plan", true), ("reviewer", false)]
            .into_iter()
            .map(|(name, omit)| (builtin(name), omit));
        let custom = [false, true].into_iter().map(|omit| {
            let definition = parse_markdown_definition(
                &format!(
                    "---\ndescription: Test instruction inheritance\nomitClaudeMd: {omit}\n---\nCustom agent instructions."
                ),
                "custom",
                AgentDefinitionSource::Project,
                None,
            )
            .expect("parse custom agent definition");
            (definition, omit)
        });
        for (definition, omit) in builtins.chain(custom) {
            let runtime = harness
                .session
                .prepare_subagent(definition, Default::default())
                .expect("prepare subagent");
            let name = &runtime.definition().name;
            let prompt = runtime.system_prompt();
            assert_eq!(runtime.omit_claude_md(), omit, "{name}");
            assert_eq!(prompt.contains(HEADER), !omit, "{name}");
            assert_eq!(prompt.contains(RULE), !omit, "{name}");
        }
        harness.cleanup();
    })
    .await;
}
