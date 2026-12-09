use kiana_agent_core::{AgentContext, AgentMessage};
use kiana_ai::types::{Message, Model, SystemContent, SystemMessage, SystemRole};
use kiana_ai::utils::estimate::estimate_text_tokens;
use kiana_ai::utils::text::get_system_message_text;
use kiana_resources::system_prompt::DYNAMIC_BOUNDARY;
use kiana_session::cockpit_projection::{
    CacheLedgerSnapshot, CacheMissCount, CacheMissReason, ContextXRay,
};
use kiana_tui::text::strip_terminal_sequences;

use crate::cockpit::inspector_drawer::{ContextSummary, InspectorDrawer, InspectorView};
use crate::workbench::operations::i18n::Locale;

const EN_LAYERS: [(&str, &str); 7] = [
    ("Mode contract", "Operating rules for the selected mode."),
    (
        "Evidence & cockpit contract",
        "Shared rules for grounding claims in evidence and recording decisions.",
    ),
    (
        "Tools, rules & docs",
        "Visible tools, their usage rules, and built-in documentation guidance.",
    ),
    (
        "Role & steering",
        "Role instructions, workflow constraints, addenda, and the output language rule.",
    ),
    (
        "Project context",
        "Instructions and rules that apply to the project.",
    ),
    ("Skill catalog", "Available skills and when to use them."),
    (
        "Workspace, memory & plan",
        "Working directory, Git status, memory, planning details, and relevant paths.",
    ),
];

const ZH_LAYERS: [(&str, &str); 7] = [
    ("模式契约", "当前模式的运行规则。"),
    ("证据与驾驶舱契约", "各角色共用的证据引用与决策记录规则。"),
    ("工具、规则与文档", "可见工具、工具使用规则及内置文档指引。"),
    (
        "角色与纠偏约束",
        "角色指令、工作流约束、补充指令和输出语言规则。",
    ),
    ("项目上下文", "适用于当前项目的指令和规则。"),
    ("技能目录", "可用技能及其触发条件。"),
    (
        "工作区、记忆与计划",
        "工作目录、Git 状态、记忆、计划详情及相关路径。",
    ),
];

const CONTRACT: &str = "Execute the **English** contract verbatim.";
const LANGUAGE_BODY: &str =
    "<output_language>\nUse the user's language for explanations.\n</output_language>";
const WORKSPACE_BODY: &str = "  Preserve  spaces and `GoalContract`.  \n\n";

fn drawer(ledger: Option<CacheLedgerSnapshot>) -> (InspectorDrawer, String) {
    let system = SystemMessage {
        role: SystemRole::System,
        content: SystemContent::Text(String::new()),
        sections: Some(
            [
                ("mode_contract", CONTRACT),
                ("truth_and_cockpit", "Ground claims in evidence."),
                ("rules", "Use the tools carefully."),
                (DYNAMIC_BOUNDARY, DYNAMIC_BOUNDARY),
                ("addendum", "Keep the requests in order."),
                ("output_language", LANGUAGE_BODY),
                ("project_context", "Use the project guide."),
                ("skills", "Follow the relevant guide."),
                ("memory", WORKSPACE_BODY),
            ]
            .map(|(key, text)| (key.to_owned(), Some(text.to_owned())))
            .into_iter()
            .collect(),
        ),
        tools_added: None,
        tools_removed: None,
        timestamp: 0,
    };
    let raw_system_prompt = get_system_message_text(&system);
    let context = AgentContext {
        messages: vec![AgentMessage::Standard(Message::System(system))],
        tools: None,
    };
    let mut report = ContextXRay::from_request(&context, &Model::default());
    report.cache_ledger = ledger;
    let mut drawer = InspectorDrawer::default();
    drawer.select(InspectorView::Context);
    drawer.context = Some(ContextSummary {
        report,
        has_cache_usage: ledger.is_some(),
        raw_system_prompt: raw_system_prompt.clone(),
    });
    (drawer, raw_system_prompt)
}

fn render_drawer(drawer: &mut InspectorDrawer, locale: Locale) -> String {
    drawer
        .render(115, 64, locale)
        .iter()
        .map(|line| strip_terminal_sequences(line))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn both_surfaces_localize_seven_layers_and_the_output_language_slot() {
    let (mut drawer, _) = drawer(None);
    for (locale, layers, prefix, suffix, output, unit) in [
        (
            Locale::En,
            EN_LAYERS,
            "Cached prefix",
            "Dynamic suffix",
            "4e · Output language",
            "tokens",
        ),
        (
            Locale::ZhCn,
            ZH_LAYERS,
            "缓存前缀",
            "动态后缀",
            "4e · 输出语言",
            "令牌",
        ),
    ] {
        let document = drawer.context_document(locale);
        let rendered = render_drawer(&mut drawer, locale);
        for surface in [document.as_str(), rendered.as_str()] {
            let mut previous = 0;
            for (index, (title, description)) in layers.iter().enumerate() {
                let badge = if index < 3 { prefix } else { suffix };
                let layer = surface[previous..]
                    .find(title)
                    .unwrap_or_else(|| panic!("missing layer {title:?} in {locale:?}\n{surface}"))
                    + previous;
                let desc = surface[layer..].find(description).unwrap_or_else(|| {
                    panic!("missing description {description:?} in {locale:?}\n{surface}")
                }) + layer;
                assert!(
                    surface[layer..desc].contains(badge),
                    "{title}: missing {badge:?}"
                );
                previous = desc;
            }
            let role = surface.find(layers[3].0).unwrap();
            let project = surface.find(layers[4].0).unwrap();
            let output_row = surface[role..project]
                .lines()
                .find(|line| line.contains(output))
                .expect("4e under layer four before project context");
            let tokens = estimate_text_tokens(LANGUAGE_BODY);
            assert!(
                output_row.contains(&format!("{output} · {tokens} {unit}")),
                "{output_row}"
            );
        }
    }
}

#[test]
fn both_surfaces_show_counts_and_latest_for_all_four_causes_in_both_locales() {
    let causes = [
        (
            CacheMissReason::NormalSuffixGrowth,
            "Normal suffix growth",
            "正常新增后缀",
        ),
        (
            CacheMissReason::CompactionRepay,
            "Cache rebuild after compaction",
            "压缩重付",
        ),
        (
            CacheMissReason::UpstreamTtlExpired,
            "Upstream cache TTL expired",
            "上游 TTL 过期",
        ),
        (
            CacheMissReason::ModelOrPrefixChanged,
            "Model or prefix changed",
            "模型或前缀变更",
        ),
    ];
    for (latest, en_latest, zh_latest) in causes {
        let (mut drawer, _) = drawer(Some(CacheLedgerSnapshot {
            latest_reason: Some(latest),
            normal_suffix_growth: CacheMissCount {
                requests: 2,
                tokens: 11,
            },
            compaction_repay: CacheMissCount {
                requests: 3,
                tokens: 22,
            },
            upstream_ttl_expired: CacheMissCount {
                requests: 4,
                tokens: 33,
            },
            model_or_prefix_changed: CacheMissCount {
                requests: 5,
                tokens: 44,
            },
        }));
        for (locale, latest_text) in [
            (Locale::En, format!("Latest cause · {en_latest}")),
            (Locale::ZhCn, format!("最近一次原因 · {zh_latest}")),
        ] {
            let document = drawer.context_document(locale);
            let rendered = render_drawer(&mut drawer, locale);
            for surface in [document.as_str(), rendered.as_str()] {
                assert!(surface.contains(&latest_text), "{surface}");
                for ((_, en, zh), (requests, tokens)) in
                    causes.iter().zip([(2, 11), (3, 22), (4, 33), (5, 44)])
                {
                    let row = match locale {
                        Locale::ZhCn => format!("{zh} · {requests} 次请求 · {tokens} 未缓存令牌"),
                        _ => format!("{en} · {requests} requests · {tokens} uncached tokens"),
                    };
                    assert!(surface.contains(&row), "{surface}");
                }
            }
        }
    }
}

#[test]
fn the_raw_english_prompt_survives_both_locales_and_drawer_expansion() {
    for locale in [Locale::En, Locale::ZhCn] {
        let (mut drawer, raw) = drawer(None);
        assert!(raw.ends_with(WORKSPACE_BODY));
        assert!(
            drawer
                .context_document(locale)
                .ends_with(&format!("\n{raw}"))
        );
        assert!(!render_drawer(&mut drawer, locale).contains(CONTRACT));
        assert!(drawer.handle_input("\r"));
        let expanded = render_drawer(&mut drawer, locale);
        assert!(expanded.contains(CONTRACT), "{expanded}");
        for line in LANGUAGE_BODY.lines() {
            assert!(expanded.contains(line), "{expanded}");
        }
        assert!(
            expanded.contains(WORKSPACE_BODY.lines().next().unwrap()),
            "{expanded}"
        );
        assert!(drawer.handle_input("\r"));
        assert!(!render_drawer(&mut drawer, locale).contains(CONTRACT));
    }
}
