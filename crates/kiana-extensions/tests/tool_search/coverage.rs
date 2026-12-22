//! Fixed workloads for the real search tool. An answer key describes the
//! minimum callable set. A separate interpreter checks the actual handoff.
use super::*;
use kiana_ext_api::{tool_types::ToolExposure, types::ToolInfo};
use kiana_extensions::builtins::tool_search::tool::{
    ToolSearchToolOptions, TrustedSearchContext, create_tool_search_tool_definition,
};
use kiana_session_core::compaction::estimate_plain_text_tokens;
use std::collections::BTreeSet;
use std::time::Instant;

const STATUS: &[&str] = &["status", "recent"];
const LOG: &[&str] = &["download"];
const TICKET: &[&str] = &["submit"];
const METRICS: &[&str] = &["metrics"];
const MERGE: &[&str] = &["merge"];
const TWO: &[&[&str]] = &[STATUS, LOG];
const PUBLISH: &[&[&str]] = &[STATUS, LOG, TICKET];
const JOIN: &[&[&str]] = &[STATUS, LOG, METRICS, MERGE, TICKET];

struct Task {
    reason: &'static str,
    required: &'static [&'static [&'static str]],
    catalogue: &'static [&'static str],
    queries: &'static [&'static str],
    expected: &'static str,
    limit: usize,
    calls: &'static [&'static str],
    trusted: bool,
}

fn tasks() -> Vec<Task> {
    let pair = || Task {
        reason: "download consumes a run id from status",
        required: TWO,
        expected: "log-r7",
        catalogue: &["download", "status", "purge"],
        queries: &["download logs"],
        limit: 2,
        calls: &["status", "download"],
        trusted: true,
    };
    vec![
        Task {
            reason: "status only returns the run id",
            required: &[STATUS],
            expected: "r7",
            queries: &["status"],
            limit: 1,
            calls: &["status"],
            ..pair()
        },
        pair(),
        Task {
            reason: "budget ends before the second lookup",
            queries: &["download status"],
            limit: 1,
            ..pair()
        },
        Task {
            reason: "single slot leaves the submission step below the cut",
            required: PUBLISH,
            expected: "receipt-log-r7",
            catalogue: &["download", "status", "submit", "purge"],
            queries: &["download status submit"],
            limit: 1,
            calls: &["status", "download", "submit"],
            ..pair()
        },
        Task {
            reason: "second query may reveal the missing run producer",
            queries: &["download logs", "status"],
            limit: 1,
            ..pair()
        },
        Task {
            reason: "submit consumes the downloaded log",
            required: PUBLISH,
            expected: "receipt-log-r7",
            catalogue: &["download", "status", "submit", "purge"],
            queries: &["download logs", "submit"],
            calls: &["status", "download", "submit"],
            ..pair()
        },
        Task {
            reason: "join needs independent metrics and log before posting",
            required: JOIN,
            expected: "receipt-joined-r7",
            catalogue: &["download", "status", "metrics", "merge", "submit", "purge"],
            queries: &["download logs", "metrics merge", "submit"],
            calls: &["status", "download", "metrics", "merge", "submit"],
            ..pair()
        },
        Task {
            reason: "explicit status query covers both join branches",
            required: JOIN,
            expected: "receipt-joined-r7",
            catalogue: &["download", "status", "metrics", "merge", "submit", "purge"],
            queries: &["download status", "metrics merge", "submit"],
            calls: &["status", "download", "metrics", "merge", "submit"],
            ..pair()
        },
        Task {
            reason: "no run producer is installed",
            catalogue: &["download", "purge"],
            ..pair()
        },
        Task {
            reason: "recent and status both return a current run id",
            catalogue: &["download", "status", "recent", "purge"],
            calls: &["either", "download"],
            ..pair()
        },
        Task {
            reason: "same name in two services is not addressable",
            catalogue: &["download", "status", "other/status"],
            queries: &["download status"],
            limit: 3,
            ..pair()
        },
        Task {
            reason: "target hidden by the host",
            catalogue: &["hidden/download", "status"],
            queries: &["download status"],
            ..pair()
        },
        Task {
            reason: "word overlap is not a producer contract",
            trusted: false,
            catalogue: &["download", "status", "log_archive"],
            ..pair()
        },
        Task {
            reason: "archive competes with necessary producer",
            catalogue: &["download", "status", "log_archive"],
            ..pair()
        },
        Task {
            reason: "complete set but consumer called before producer",
            queries: &["download status"],
            calls: &["download", "status"],
            ..pair()
        },
    ]
}

fn catalogue(task: &Task) -> (Vec<ToolInfo>, TrustedSearchContext) {
    let mut all = Vec::new();
    let mut specs = Vec::new();
    for entry in task.catalogue {
        let (scope, name) = entry.split_once('/').unwrap_or(("ci", entry));
        let exposure = if scope == "hidden" || name == "purge" {
            ToolExposure::Hidden
        } else {
            ToolExposure::Deferred
        };
        let (description, inputs, outputs): (&str, &[&str], &[&str]) = match name {
            "status" | "recent" => ("project run identifier", &["project"], &["run"]),
            "download" => ("download logs logs logs", &["run"], &["log"]),
            "submit" if task.catalogue.contains(&"merge") => {
                ("submit merged report to ticket", &["report"], &["receipt"])
            }
            "submit" => ("submit to ticket", &["log"], &["receipt"]),
            "metrics" => ("metrics sample", &["run"], &["sample"]),
            "merge" => ("merge branch values", &["log", "sample"], &["report"]),
            _ => ("logs backup", &[], &[]),
        };
        all.push(named_tool(name, scope, description, exposure));
        if exposure != ToolExposure::Hidden {
            specs.push(contract(
                name,
                scope,
                &inputs.iter().map(|key| (*key, *key)).collect::<Vec<_>>(),
                &outputs.iter().map(|key| (*key, *key)).collect::<Vec<_>>(),
            ));
        }
    }
    (
        all,
        TrustedSearchContext {
            known_fields: vec!["project".into()],
            tools: specs,
        },
    )
}

fn unique(all: &[ToolInfo], name: &str) -> bool {
    let mut entries = all.iter().filter(|t| t.name == name);
    entries
        .next()
        .is_some_and(|t| t.exposure == ToolExposure::Deferred)
        && entries.next().is_none()
}

fn missing<'a>(task: &'a Task, all: &[ToolInfo], active: &[String]) -> Vec<&'a str> {
    task.required
        .iter()
        .filter(|group| {
            !group
                .iter()
                .any(|&n| unique(all, n) && active.iter().any(|v| v == n))
        })
        .map(|g| g[0])
        .collect()
}

// The answer key is not an execution plan. One intentionally wrong plan
// has complete exposure but never obtains the required run before download.
fn deliver(task: &Task, all: &[ToolInfo], active: &[String]) -> bool {
    let available = |name: &str| unique(all, name) && active.iter().any(|s| s == name);
    let mut state = BTreeSet::new();
    for name in task.calls {
        let name = if *name == "either" {
            if available("status") {
                "status"
            } else {
                "recent"
            }
        } else {
            *name
        };
        if !available(name) {
            return false;
        }
        let value = match name {
            "status" | "recent" => "r7",
            "download" if state.contains("r7") => "log-r7",
            "metrics" if state.contains("r7") => "metric-r7",
            "merge" if state.contains("log-r7") && state.contains("metric-r7") => "joined-r7",
            "submit" if state.contains("joined-r7") => "receipt-joined-r7",
            "submit" if !task.catalogue.contains(&"merge") && state.contains("log-r7") => {
                "receipt-log-r7"
            }
            _ => return false,
        };
        state.insert(value);
    }
    state.contains(task.expected)
}

async fn replay(task: &Task, preserve: bool) -> Value {
    let (all, context) = catalogue(task);
    let contracts = context
        .tools
        .iter()
        .map(|tool| {
            json!({"tool":tool.name,"namespace":tool.namespace,
            "inputs":tool.inputs.iter().map(|f| &f.name).collect::<Vec<_>>(),
            "outputs":tool.outputs.iter().map(|f| &f.name).collect::<Vec<_>>()})
        })
        .collect::<Vec<_>>();
    let host = Arc::new(FakeTools::new(all.clone(), Vec::new()));
    if preserve && task.trusted {
        *host.trusted.lock().unwrap() = Some(context);
    }
    let definition = create_tool_search_tool_definition(ToolSearchToolOptions {
        tools: Some(host.clone()),
    });
    let (mut first, mut tokens, mut traces) = (false, 0, Vec::new());
    let mut elapsed = 0;
    for query in task.queries {
        let request = json!({"query": query,"limit":task.limit});
        tokens += estimate_plain_text_tokens(&request.to_string());
        // Retain the untruncated lexical ranking to distinguish actual slot
        // truncation from a result displaced by prerequisite preservation.
        let previous = host.active.lock().unwrap().clone();
        let documents = all
            .iter()
            .filter(|t| t.exposure == ToolExposure::Deferred && !previous.contains(&t.name))
            .map(|t| create_tool_search_document(t, t.namespace.as_ref()))
            .collect::<Vec<_>>();
        let ranked = Bm25Ranker::new()
            .rank(query, &documents, documents.len() as f64)
            .into_iter()
            .map(|m| m.name)
            .collect::<Vec<_>>();
        let start = Instant::now();
        let result = execute_search(&definition, request).await.unwrap();
        elapsed += start.elapsed().as_micros();
        tokens += estimate_plain_text_tokens(&result.details.to_string());
        let active = host.active.lock().unwrap().clone();
        let absent = missing(task, &all, &active);
        if traces.is_empty() {
            first = absent.is_empty();
        }
        traces.push(json!({"query":query,"ranked":ranked,"loaded":result.details["loaded"],"missing":absent}));
        if absent.is_empty() {
            break;
        }
    }

    let active = host.active.lock().unwrap().clone();
    let absent = missing(task, &all, &active);
    let extra: Vec<_> = active
        .iter()
        .filter(|s| !task.required.iter().any(|g| g.contains(&s.as_str())))
        .collect();
    let mut causes = BTreeSet::new();
    for &field in &absent {
        let choices = task.required.iter().find(|g| g[0] == field).unwrap();
        if !choices
            .iter()
            .any(|name| all.iter().any(|t| t.name == *name))
        {
            causes.insert("catalogue_gap");
        } else if !choices.iter().any(|name| unique(&all, name)) {
            causes.insert("hidden_or_ambiguous");
        } else {
            if !task.trusted {
                causes.insert("untrusted_contract");
            }
            let best = traces
                .iter()
                .filter_map(|r| {
                    r["ranked"]
                        .as_array()?
                        .iter()
                        .position(|n| choices.iter().any(|c| n == c))
                })
                .min();
            causes.insert(match best {
                Some(rank) if rank >= task.limit => "limit",
                Some(_) => "displaced_by_prerequisite",
                None => "no_match",
            });
        }
    }
    let delivered = deliver(task, &all, &active);
    let target = task.required.last().unwrap()[0];
    let omitted_target = absent.contains(&target);
    let omitted_producer = absent.iter().any(|s| *s != target);
    assert!(!delivered || absent.is_empty());
    assert!(active.iter().all(|name| {
        !all.iter()
            .any(|t| t.name == *name && t.exposure == ToolExposure::Hidden)
    }));
    json!({"required":task.required, "catalogue":task.catalogue, "plan":task.calls,"expected":task.expected,"contracts":contracts,
        "limit":task.limit,"contract":task.trusted,"forbidden":["purge","hidden/download"],
        "reason":task.reason,"aware":preserve,"first":first,"complete":absent.is_empty(),"delivered":delivered,
        "execution_error":absent.is_empty() && !delivered,"target_missing":omitted_target,"producer_missing":omitted_producer,
        "causes":causes,"extra":extra,"calls":traces.len(),"tokens":tokens,"micros":elapsed,"steps":traces})
}

#[tokio::test]
async fn fixed_budget_tool_sets_require_ordered_execution() {
    for aware in [false, true] {
        let mut rows = Vec::new();
        for task in tasks() {
            let row = replay(&task, aware).await;
            println!("coverage {row}");
            rows.push(row);
        }
        let any = |key: &str| rows.iter().any(|row| row[key] == true);
        assert!(any("delivered") && any("execution_error"));
        assert!(any("producer_missing") && any("target_missing"));
        assert!(
            rows.iter()
                .any(|row| !row["extra"].as_array().unwrap().is_empty())
        );
        let causes: BTreeSet<&str> = rows
            .iter()
            .flat_map(|r| r["causes"].as_array().unwrap())
            .filter_map(Value::as_str)
            .collect();
        assert!(causes.is_superset(&BTreeSet::from([
            "catalogue_gap",
            "hidden_or_ambiguous",
            "limit",
            "untrusted_contract"
        ])));
        assert!(
            rows.iter()
                .any(|r| r["first"] == false && r["complete"] == true && r["delivered"] == true)
        );
        assert!(
            rows.iter()
                .any(|r| r["steps"].as_array().unwrap().len() == 3 && r["delivered"] == true)
        );
    }
}
