//! Read-only cost attribution. Emits model IDs, counts and costs, never conversation text.
//! Run with a Kiana session file and optional rates file, or a normalized
//! multi-trajectory comparison manifest. See docs/wiki/12-validation.md.
use kiana_ai::types::ModelCostRates;
use kiana_session_core::{
    cache_stats::{ModelPriceInfo, ModelPriceSource},
    session_manager::{SessionEntry, load_entries_from_file},
    usage_summary::{CacheAttributionReport, UsageSummary},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
};

#[path = "switch_cost/compare.rs"]
mod compare;
#[path = "switch_cost/quote.rs"]
mod quote;

#[derive(Default, Deserialize)]
#[serde(transparent)]
struct Prices(BTreeMap<String, BTreeMap<String, ModelCostRates>>);

impl Prices {
    fn get(&self, provider: &str, model: &str) -> Option<&ModelCostRates> {
        let rates = self.0.get(provider)?.get(model)?;
        [
            rates.input,
            rates.output,
            rates.cache_read,
            rates.cache_write,
        ]
        .iter()
        .all(|r| r.is_finite() && *r >= 0.0)
        .then_some(rates)
    }
    fn attribute(&self, entries: &[SessionEntry]) -> CacheAttributionReport {
        UsageSummary::from_entries_with_rates(entries, self, None, |p, m, _| {
            self.get(p, m).cloned()
        })
        .cache_attribution
        .expect("requested attribution")
    }
}
impl ModelPriceSource for Prices {
    fn get_model(&self, provider: &str, model_id: &str) -> Option<ModelPriceInfo> {
        self.get(provider, model_id).map(|r| ModelPriceInfo {
            cache_read: r.cache_read,
        })
    }
}

// Never order siblings as if they were adjacent turns in a single context.
fn branch(entries: &[SessionEntry]) -> Result<Vec<SessionEntry>, String> {
    let mut by_id = HashMap::new();
    for item in entries {
        if by_id.insert(item.id(), item).is_some() {
            return Err("duplicate session entry ID".into());
        }
    }
    let mut node = entries.last();
    let mut seen = HashSet::new();
    let mut path = vec![];
    while let Some(item) = node {
        if !seen.insert(item.id()) {
            return Err("session branch cycle".into());
        }
        path.push(item.clone());
        node = match item.parent_id() {
            Some(id) => Some(*by_id.get(id).ok_or("missing parent in session branch")?),
            None => None,
        };
    }
    path.reverse();
    Ok(path)
}

fn read<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, String> {
    let data = fs::read(path).map_err(|e| e.to_string())?;
    serde_json::from_slice(&data).map_err(|e| {
        format!(
            "invalid report input at line {} column {}",
            e.line(),
            e.column()
        )
    })
}

fn session(path: &str, prices: Prices) -> Result<Value, String> {
    let all = load_entries_from_file(path).map_err(|_| "cannot read session")?;
    let entries = all
        .iter()
        .filter_map(|e| e.as_entry().cloned())
        .collect::<Vec<_>>();
    let selected = branch(&entries)?;
    let report = prices.attribute(&selected);
    if report.cold_start.turns.is_empty() {
        return Err("no assistant usage records on latest branch".into());
    }
    Ok(json!({"scope":"latestBranchAssistantRequests","cacheAttribution":report}))
}

fn run(args: &[String]) -> Result<Value, String> {
    match args {
        [flag, path] if flag == "--compare" => compare::summarize(read(path)?),
        [flag, path] if flag == "--quote-replay" => quote::replay(read(path)?),
        [path] => session(path, Prices::default()),
        [path, prices] => session(path, read(prices)?),
        _ => Err("usage: switch_cost SESSION.jsonl [RATES.json] | --compare CAMPAIGN.json | --quote-replay REPLAY.json".into()),
    }
}

fn main() -> Result<(), String> {
    let report = run(&std::env::args().skip(1).collect::<Vec<_>>())?;
    println!("{}", kiana_json::stringify_native(&report));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn latest_session_branch_ignores_siblings_and_does_not_export_the_prompt() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("s.jsonl");
        let mut rows = vec![
            json!({"type":"session","version":3,"id":"s","timestamp":"2026-01-01T00:00:00.000Z","cwd":"/tmp"}),
        ];
        for (id, parent, model, input) in [
            ("a", None, "a", 100),
            ("b", Some("a"), "a", 160),
            ("old", Some("b"), "unused", 999),
            ("c", Some("b"), "b", 200),
        ] {
            rows.push(json!({"type":"message","id":id,"parentId":parent,"timestamp":"2026-01-01T00:00:01.000Z","message":{
                "role":"assistant","content":[{"type":"text","text":"NEVER_EXPORT_ME"}],"api":"fixture","model":model,"provider":"fixture","usage":{
                    "input":input,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":input,
                    "cost":{"input":0.01,"output":0,"cacheRead":0,"cacheWrite":0,"total":0.01,"totalFromProvider":true}},
                    "stopReason":"stop","timestamp":1000
            }}));
        }
        let lines = rows
            .iter()
            .map(kiana_json::stringify_native)
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&path, lines).unwrap();
        let value = run(&[path.to_str().unwrap().into()]).unwrap();
        let cold = &value["cacheAttribution"]["coldStart"];
        assert_eq!(cold["turns"].as_array().unwrap().len(), 3);
        assert_eq!(cold["rePrefillTokens"], 360);
        assert!(cold["additionalSwitchCostUsd"].is_null());
        assert_eq!(cold["providerBilledCostUsd"], 0.03);
        let text = kiana_json::stringify_native(&value);
        assert!(!text.contains("unused") && !text.contains("NEVER_EXPORT_ME"));
    }
}
