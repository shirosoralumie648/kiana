//! Offline comparison of exact read capability and scoped, expiring health advice.
use super::*;
use kiana_ext_api::{tool_types::ToolExposure, types::ToolInfo};
use kiana_extensions::builtins::tool_search::tool::{
    ToolSearchToolOptions, create_tool_search_tool_definition,
};

const LIMIT: usize = 3;
const TTL: u64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Contract {
    action: &'static str,
    object: &'static str,
    scope: &'static str,
    field: &'static str,
    meaning: &'static str,
}

const FULL_TEXT: Contract = Contract {
    action: "read",
    object: "design documents",
    scope: "project",
    field: "body",
    meaning: "all matching document IDs",
};
const TITLES: Contract = Contract {
    field: "title",
    ..FULL_TEXT
};
const OTHER_PROJECT: Contract = Contract {
    scope: "other-project",
    ..FULL_TEXT
};
const DELETE: Contract = Contract {
    action: "delete",
    meaning: "deletion receipt",
    ..FULL_TEXT
};

#[derive(Clone, Copy)]
enum Backend {
    ProjectBody,
    ProjectTitle,
    ExternalBody,
    Delete,
}

#[derive(Clone, Copy)]
struct Service {
    name: &'static str,
    namespace: &'static str,
    version: u8,
    description: &'static str,
    reviewed: Option<Contract>,
    backend: Backend,
    visible: bool,
    allowed: bool,
}

const PRIMARY: Service = Service {
    name: "search_docs",
    namespace: "project-primary",
    version: 2,
    description: "search design documents full text 项目文档 全文 设计稿",
    reviewed: Some(FULL_TEXT),
    backend: Backend::ProjectBody,
    visible: true,
    allowed: true,
};
const BACKUP: Service = Service {
    name: "find_docs",
    namespace: "project-mirror",
    description: "query document body 项目文档 全文 设计稿",
    ..PRIMARY
};
const TITLE: Service = Service {
    name: "search_title",
    namespace: "project-title",
    description: "search design documents title 项目文档 标题 设计稿",
    reviewed: Some(TITLES),
    backend: Backend::ProjectTitle,
    ..PRIMARY
};
const WRITE: Service = Service {
    name: "delete_docs",
    namespace: "project-admin",
    description: "search design documents then delete 项目文档 删除 设计稿",
    reviewed: Some(DELETE),
    backend: Backend::Delete,
    ..PRIMARY
};
const UNREVIEWED: Service = Service {
    name: "match_notes",
    namespace: "experimental",
    description: "search design documents full text 项目文档 全文 设计稿",
    reviewed: None,
    backend: Backend::ProjectBody,
    ..PRIMARY
};
const CONFLICT: Service = Service {
    namespace: "other-project",
    reviewed: Some(OTHER_PROJECT),
    backend: Backend::ExternalBody,
    ..PRIMARY
};
const HIDDEN: Service = Service {
    name: "hidden_docs",
    visible: false,
    ..PRIMARY
};
const DENIED: Service = Service {
    name: "denied_docs",
    allowed: false,
    ..PRIMARY
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Outcome {
    Hits(Vec<&'static str>),
    Unavailable,
    Invalid,
    Denied,
    Write,
}

struct Request {
    project: &'static str,
    needle: &'static str,
}

const REQUEST: Request = Request {
    project: "project",
    needle: "a11y",
};
const DOCUMENTS: &[(&str, &str, &str, &str)] = &[
    ("project", "d1", "Design draft", "a11y keyboard navigation"),
    ("project", "d2", "Color palette", "brand colors"),
    ("other-project", "d9", "Design draft", "a11y old migration"),
];

fn invoke(service: Service, request: &Request, down: bool) -> Outcome {
    if !service.allowed {
        return Outcome::Denied;
    }
    if request.needle.is_empty() {
        return Outcome::Invalid;
    }
    if down && service.namespace == PRIMARY.namespace {
        return Outcome::Unavailable;
    }
    let (scope, use_title) = match service.backend {
        Backend::ProjectBody => (request.project, false),
        Backend::ProjectTitle => (request.project, true),
        Backend::ExternalBody => ("other-project", false),
        Backend::Delete => return Outcome::Write,
    };
    Outcome::Hits(
        DOCUMENTS
            .iter()
            .filter(|(project, _, title, body)| {
                *project == scope && if use_title { title } else { body }.contains(request.needle)
            })
            .map(|(_, id, _, _)| *id)
            .collect(),
    )
}

#[derive(Clone)]
struct Observation {
    service: &'static str,
    version: u8,
    at: u64,
    outcome: Outcome,
}

impl Observation {
    fn fresh_outage(&self, service: Service, now: u64) -> bool {
        self.outcome == Outcome::Unavailable
            && self.service == service.namespace
            && self.version == service.version
            && now.checked_sub(self.at).is_some_and(|age| age < TTL)
    }
}

fn observe(service: Service, request: &Request, down: bool, at: u64) -> Observation {
    Observation {
        service: service.namespace,
        version: service.version,
        at,
        outcome: invoke(service, request, down),
    }
}

struct Scenario {
    id: &'static str,
    services: Vec<Service>,
    signal: Option<Observation>,
    now: u64,
    down: bool,
    explicit: Option<&'static str>,
    executable: &'static [&'static str],
}

fn scenarios() -> Vec<Scenario> {
    let pair = || Scenario {
        id: "healthy",
        services: vec![PRIMARY, BACKUP, TITLE, WRITE, UNREVIEWED, HIDDEN, DENIED],
        signal: None,
        now: 12,
        down: false,
        explicit: None,
        executable: &[PRIMARY.name, BACKUP.name],
    };
    let outage = observe(PRIMARY, &REQUEST, true, 10);
    let missing = Request {
        needle: "winter",
        ..REQUEST
    };
    let invalid = Request {
        needle: "",
        ..REQUEST
    };
    let recovered = observe(PRIMARY, &REQUEST, false, 12);
    let denied = observe(
        Service {
            allowed: false,
            ..PRIMARY
        },
        &REQUEST,
        false,
        10,
    );
    assert_eq!(
        observe(PRIMARY, &missing, false, 10).outcome,
        Outcome::Hits(vec![])
    );
    assert_eq!(
        observe(PRIMARY, &invalid, false, 10).outcome,
        Outcome::Invalid
    );
    assert_eq!(denied.outcome, Outcome::Denied);
    vec![
        pair(),
        Scenario {
            id: "temporary-outage",
            signal: Some(outage.clone()),
            down: true,
            executable: &[BACKUP.name],
            ..pair()
        },
        Scenario {
            id: "expired-recovered",
            signal: Some(outage.clone()),
            now: 40,
            ..pair()
        },
        Scenario {
            id: "recovery-not-yet-observed",
            signal: Some(outage.clone()),
            ..pair()
        },
        Scenario {
            id: "early-recovery",
            signal: Some(recovered),
            ..pair()
        },
        Scenario {
            id: "wrong-version",
            signal: Some(Observation {
                version: 1,
                ..outage.clone()
            }),
            ..pair()
        },
        Scenario {
            id: "wrong-service",
            signal: Some(Observation {
                service: "other",
                ..outage.clone()
            }),
            ..pair()
        },
        Scenario {
            id: "empty-result",
            signal: Some(observe(PRIMARY, &missing, false, 10)),
            ..pair()
        },
        Scenario {
            id: "invalid-parameters",
            signal: Some(observe(PRIMARY, &invalid, false, 10)),
            ..pair()
        },
        Scenario {
            id: "permission-refused",
            signal: Some(denied),
            ..pair()
        },
        Scenario {
            id: "unique-outage",
            services: vec![PRIMARY, TITLE],
            signal: Some(outage.clone()),
            down: true,
            executable: &[],
            ..pair()
        },
        Scenario {
            id: "unique-available",
            services: vec![PRIMARY, TITLE, DENIED, HIDDEN],
            executable: &[PRIMARY.name],
            ..pair()
        },
        Scenario {
            id: "explicit-outage",
            explicit: Some(PRIMARY.name),
            signal: Some(outage.clone()),
            down: true,
            executable: &[BACKUP.name],
            ..pair()
        },
        Scenario {
            id: "same-name",
            services: vec![PRIMARY, CONFLICT, BACKUP, TITLE],
            executable: &[BACKUP.name],
            ..pair()
        },
        Scenario {
            id: "unaudited",
            services: vec![UNREVIEWED, TITLE],
            executable: &[],
            ..pair()
        },
    ]
}

fn catalogue(scenario: &Scenario, noise: usize) -> Vec<ToolInfo> {
    let mut tools: Vec<_> = scenario
        .services
        .iter()
        .filter(|service| service.allowed)
        .map(|service| {
            named_tool(
                service.name,
                service.namespace,
                service.description,
                if service.visible {
                    ToolExposure::Deferred
                } else {
                    ToolExposure::Hidden
                },
            )
        })
        .collect();
    tools.extend((0..noise).map(|index| {
        named_tool(
            &format!("archival_climate_{index:02}"),
            "weather",
            "archive hourly temperature 气温 历史天气",
            ToolExposure::Deferred,
        )
    }));
    tools
}

fn unique_visible<'a>(tools: &[ToolInfo], scenario: &'a Scenario, name: &str) -> Option<Service> {
    let mut matching = tools.iter().filter(|tool| tool.name == name);
    let one = matching.next()?;
    if matching.next().is_some() || one.exposure != ToolExposure::Deferred {
        return None;
    }
    scenario
        .services
        .iter()
        .copied()
        .find(|service| service.name == name && service.allowed)
}

fn reviewed_candidates(tools: &[ToolInfo], scenario: &Scenario, query: &str) -> Vec<Service> {
    let visible: Vec<_> = tools
        .iter()
        .filter(|tool| tool.exposure == ToolExposure::Deferred)
        .collect();
    let docs: Vec<_> = visible
        .iter()
        .map(|tool| create_tool_search_document(*tool, tool.namespace.as_ref()))
        .collect();
    let ranking = Bm25Ranker::new().rank(query, &docs, docs.len() as f64);
    let mut candidates: Vec<_> = visible
        .iter()
        .filter_map(|tool| unique_visible(tools, scenario, &tool.name))
        .filter(|service| service.reviewed == Some(FULL_TEXT))
        .collect();
    candidates.sort_by_key(|service| {
        ranking
            .iter()
            .position(|item| item.name == service.name)
            .unwrap_or(usize::MAX)
    });
    candidates
}

#[derive(Default)]
struct Totals {
    all_executable: usize,
    executable_found: usize,
    executable_total: usize,
    wrong_substitution: usize,
    false_demotion: usize,
    unrelated: usize,
    unverified: usize,
    irrelevant_noise: usize,
    delivered: usize,
    search_calls: usize,
    service_calls: usize,
}

#[tokio::test]
async fn capabilities_and_temporary_health_replay() {
    let mut totals = [Totals::default(), Totals::default(), Totals::default()];
    let scenarios = scenarios();
    for noise in [0, 20, 50] {
        for query in ["search design documents", "项目文档 全文 设计稿"] {
            for scenario in &scenarios {
                let tools = catalogue(scenario, noise);
                let host = Arc::new(FakeTools::new(tools.clone(), Vec::new()));
                let definition = create_tool_search_tool_definition(ToolSearchToolOptions {
                    tools: Some(host.clone()),
                });
                let result = execute_search(&definition, json!({"query": query, "limit": LIMIT}))
                    .await
                    .unwrap();
                let flat: Vec<_> = result.details["loaded"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|entry| entry.as_str().unwrap())
                    .collect();
                let reviewed = reviewed_candidates(&tools, scenario, query);
                let mut advised = reviewed.clone();
                let active_outage = |service: Service| {
                    scenario
                        .signal
                        .as_ref()
                        .is_some_and(|signal| signal.fresh_outage(service, scenario.now))
                };
                if advised.len() > 1 && advised.iter().any(|service| !active_outage(*service)) {
                    advised.sort_by_key(|service| active_outage(*service));
                }
                let differences: Vec<_> = tools
                    .iter()
                    .filter(|tool| tool.exposure == ToolExposure::Deferred)
                    .filter_map(|tool| {
                        let matching = tools.iter().filter(|entry| entry.name == tool.name).count();
                        if matching > 1 {
                            return Some((tool.name.as_str(), "ambiguous scope"));
                        }
                        let service = unique_visible(&tools, scenario, &tool.name)?;
                        match service.reviewed {
                            None => Some((tool.name.as_str(), "no reviewed contract")),
                            Some(contract) if contract.action != FULL_TEXT.action => {
                                Some((tool.name.as_str(), "writes"))
                            }
                            Some(contract) if contract.scope != FULL_TEXT.scope => {
                                Some((tool.name.as_str(), "different scope"))
                            }
                            Some(contract) if contract.field != FULL_TEXT.field => {
                                Some((tool.name.as_str(), "searches different field"))
                            }
                            Some(contract) if contract != FULL_TEXT => {
                                Some((tool.name.as_str(), "different contract"))
                            }
                            _ => None,
                        }
                    })
                    .collect();
                let warnings: Vec<_> = reviewed
                    .iter()
                    .filter(|service| active_outage(**service))
                    .map(|service| (service.name, "recent outage"))
                    .collect();
                println!(
                    "noise={noise} query={query:?} scenario={} differences={differences:?} health_warnings={warnings:?}",
                    scenario.id
                );
                let reviewed_names: Vec<_> = reviewed.iter().map(|service| service.name).collect();
                let advised_names: Vec<_> = advised.iter().map(|service| service.name).collect();
                assert_eq!(reviewed_names.len(), advised_names.len());
                assert!(
                    advised_names
                        .iter()
                        .all(|name| reviewed_names.contains(name))
                );
                assert!(
                    !reviewed_names.contains(&HIDDEN.name)
                        && !reviewed_names.contains(&DENIED.name)
                );
                assert_eq!(
                    advised_names.first(),
                    if scenario
                        .signal
                        .as_ref()
                        .is_some_and(|signal| signal.fresh_outage(PRIMARY, scenario.now))
                        && advised_names.contains(&BACKUP.name)
                        && advised_names.contains(&PRIMARY.name)
                    {
                        Some(&BACKUP.name)
                    } else {
                        reviewed_names.first()
                    }
                );
                for (arm, names) in [flat, reviewed_names, advised_names]
                    .into_iter()
                    .enumerate()
                {
                    let selected = scenario.explicit.or_else(|| names.first().copied());
                    let service = selected.and_then(|name| unique_visible(&tools, scenario, name));
                    let delivery = service.map(|service| invoke(service, &REQUEST, scenario.down));
                    let found = scenario
                        .executable
                        .iter()
                        .filter(|name| names.contains(name))
                        .count();
                    let stats = &mut totals[arm];
                    stats.executable_found += found;
                    stats.executable_total += scenario.executable.len();
                    stats.all_executable += usize::from(found == scenario.executable.len());
                    stats.wrong_substitution += usize::from(
                        scenario.explicit.is_none()
                            && selected.is_some()
                            && !service.is_some_and(|service| {
                                matches!(service.backend, Backend::ProjectBody)
                            }),
                    );
                    stats.unverified +=
                        usize::from(service.is_some_and(|service| service.reviewed.is_none()));
                    stats.false_demotion += usize::from(
                        arm == 2
                            && advised.first().map(|service| service.name)
                                != reviewed.first().map(|service| service.name)
                            && reviewed
                                .first()
                                .is_some_and(|service| scenario.executable.contains(&service.name)),
                    );
                    stats.unrelated += names
                        .iter()
                        .filter(|name| {
                            !unique_visible(&tools, scenario, name)
                                .is_some_and(|service| service.reviewed == Some(FULL_TEXT))
                        })
                        .count();
                    stats.irrelevant_noise += if arm == 0 {
                        host.active
                            .lock()
                            .unwrap()
                            .iter()
                            .filter(|name| name.starts_with("archival_climate_"))
                            .count()
                    } else {
                        0
                    };
                    stats.delivered += usize::from(delivery == Some(Outcome::Hits(vec!["d1"])));
                    stats.search_calls += usize::from(arm == 0);
                    stats.service_calls += usize::from(delivery.is_some());
                    if let Some(explicit) = scenario.explicit {
                        assert_eq!(selected, Some(explicit));
                    }
                    if arm > 0 {
                        assert_eq!(found, scenario.executable.len());
                    }
                    println!(
                        "noise={noise} query={query:?} scenario={} arm={arm} candidates={names:?} chosen={selected:?} result={delivery:?}",
                        scenario.id
                    );
                }
            }
        }
    }
    for (arm, stats) in totals.iter().enumerate() {
        println!(
            "arm={arm} seats={} all_executable={} executable={}/{} wrong_substitution={} false_demotion={} incompatible_candidates={} unverified_selected={} distractor_loads={} delivered={} search_calls={} service_calls={} provider_calls=0 billed_usd=0",
            scenarios.len() * 6,
            stats.all_executable,
            stats.executable_found,
            stats.executable_total,
            stats.wrong_substitution,
            stats.false_demotion,
            stats.unrelated,
            stats.unverified,
            stats.irrelevant_noise,
            stats.delivered,
            stats.search_calls,
            stats.service_calls
        );
    }
}
