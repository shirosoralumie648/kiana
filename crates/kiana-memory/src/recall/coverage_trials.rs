//! Hand-labelled alternatives and a paired replay of both selectors on the
//! same manifest. Labels never enter ranking or the model request.
use super::*;
use crate::{
    MemoryConfig, MemoryEntryDraft, MemoryScope, MemoryService, MemoryType, ScopePaths, WriteBatch,
    WriteSource,
};
use serde_json::{Value, json};
use std::sync::Mutex;
use std::time::Instant;

struct Trial {
    id: &'static str,
    query: &'static str,
    primary: &'static str,
    secondary: &'static str,
    expected: &'static [(&'static str, &'static str)],
    duplicate_count: usize,
}

impl Trial {
    fn seed(&self, service: &MemoryService) {
        let mut batch = WriteBatch::new();
        for i in 0..self.duplicate_count {
            batch = batch.add(MemoryEntryDraft::new(
                format!("primary-{i}"),
                self.primary,
                MemoryType::User,
                self.primary,
            ));
        }
        if !self.secondary.is_empty() {
            batch = batch.add(MemoryEntryDraft::new(
                "alternate",
                "additional rule",
                MemoryType::User,
                self.secondary,
            ));
        }
        for i in 0..12 {
            batch = batch.add(MemoryEntryDraft::new(
                format!("unrelated-{i}"),
                "stationery",
                MemoryType::User,
                "pens = green",
            ));
        }
        service.apply(batch, WriteSource::User).unwrap();
    }

    fn covered(&self, ids: &[String], context: Option<&str>) -> usize {
        self.expected
            .iter()
            .enumerate()
            .filter(|(i, (field, value))| {
                let labelled_source = ids.iter().any(|id| {
                    if *i == 0 {
                        id.starts_with("primary-")
                    } else {
                        id == "alternate"
                    }
                });
                labelled_source && context.is_none_or(|s| s.contains(&format!("{field} = {value}")))
            })
            .count()
    }
}

struct Paired<'a> {
    store: &'a MemoryStore,
    complement: bool,
    top: Mutex<Vec<String>>,
}

#[async_trait]
impl MemorySelector for Paired<'_> {
    async fn select(
        &self,
        query: &str,
        candidates: &[RecallCandidate],
    ) -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
        let ids: Vec<_> = ranking::rank_documents(
            query,
            candidates.iter().map(|candidate| {
                let body = self.store.read_entry(&candidate.id).unwrap().body;
                (candidate, body)
            }),
            5,
            self.complement,
        )
        .into_iter()
        .map(|(id, _)| id)
        .collect();
        *self.top.lock().unwrap() = ids.clone();
        Ok(ids)
    }
}

async fn run_trial(trial: &Trial, budget: usize) -> [Value; 2] {
    let dir = tempfile::tempdir().unwrap();
    let paths = ScopePaths::at_root(MemoryScope::Project, dir.path());
    let service =
        MemoryService::trusted(MemoryStore::open(paths, MemoryConfig::default()).unwrap());
    trial.seed(&service);
    let store = service.store();
    let manifest = store.scan_manifest().unwrap();
    let pool: Vec<_> = manifest
        .entries
        .iter()
        .map(|entry| entry.id.clone())
        .collect();
    let config = RecallConfig {
        max_selected: 5,
        token_budget: budget,
        ..RecallConfig::default()
    };
    let mut rows = [Value::Null, Value::Null];
    for (i, mode) in ["bm25", "coverage"].iter().enumerate() {
        let selector = Paired {
            store,
            complement: i == 1,
            top: Mutex::new(Vec::new()),
        };
        let start = Instant::now();
        let report = RecallSession::new()
            .recall_from_manifest(manifest.clone(), trial.query, Some(&selector), &config)
            .await
            .unwrap();
        let elapsed_us = start.elapsed().as_micros() as u64;
        assert!(report.tokens_estimated <= budget);
        let top = selector.top.into_inner().unwrap();
        let delivered: Vec<_> = report
            .receipt()
            .recalled
            .into_iter()
            .filter(|r| !r.stale)
            .map(|r| r.id)
            .collect();
        let context = report.message.map(|m| m.content).unwrap_or_default();
        if i == 1 {
            let real = RecallSession::new()
                .recall(store, trial.query, None, &config)
                .await
                .unwrap();
            assert_eq!(real.message.map(|m| m.content).unwrap_or_default(), context);
        }
        let mut expected: std::collections::BTreeMap<_, _> =
            trial.expected.iter().copied().collect();
        if trial.id == "conflict" {
            expected.insert("colour", "unknown");
        }
        rows[i] = json!({"case":trial.id,"ranking":mode,"budget":budget,"query":trial.query,
            "required":trial.expected.len(),"pool":trial.covered(&pool,None),"selected":trial.covered(&top,None),
            "delivered":trial.covered(&delivered,Some(&context)),"expected":expected,
            "selected_ids":top,"delivered_ids":delivered,"elapsed_us":elapsed_us,
            "tokens":report.tokens_estimated,"synthetic_context":context});
        if std::env::var_os("KIANA_TEST_EXPORT_MEMORY_FIXTURES").is_some() {
            println!(
                "KIANA_TEST_COVERAGE {}",
                kiana_json::stringify_native(&rows[i])
            );
        }
    }
    rows
}

#[tokio::test]
async fn coverage_replay_matches_production_order_and_budget() {
    let cases = [
        Trial {
            id: "deploy",
            query: "test database engine version and email",
            primary: "test database engine version = 16",
            secondary: "email = disabled",
            expected: &[("version", "16"), ("email", "disabled")],
            duplicate_count: 7,
        },
        Trial {
            id: "finance",
            query: "finance monthly report format and attachment",
            primary: "finance monthly report format = PDF",
            secondary: "attachment = XLSX",
            expected: &[("format", "PDF"), ("attachment", "XLSX")],
            duplicate_count: 7,
        },
        Trial {
            id: "maintenance",
            query: "scheduled production maintenance window and timezone",
            primary: "scheduled production maintenance window = Sunday",
            secondary: "timezone = UTC",
            expected: &[("window", "Sunday"), ("timezone", "UTC")],
            duplicate_count: 7,
        },
        Trial {
            id: "single",
            query: "default report format",
            primary: "default report format = CSV",
            secondary: "",
            expected: &[("format", "CSV")],
            duplicate_count: 1,
        },
        Trial {
            id: "ambiguous",
            query: "colour",
            primary: "colour = blue",
            secondary: "",
            expected: &[("colour", "blue")],
            duplicate_count: 2,
        },
        Trial {
            id: "conflict",
            query: "what colour",
            primary: "colour = blue",
            secondary: "colour = red",
            expected: &[("colour", "blue"), ("colour", "red")],
            duplicate_count: 1,
        },
    ];
    for case in cases {
        for budget in [120, 240] {
            let [base, improved] = run_trial(&case, budget).await;
            assert_eq!(base["pool"], case.expected.len());
            assert_eq!(improved["delivered"], case.expected.len(), "{}", case.id);
            if case.duplicate_count > 5 {
                assert_eq!(base["selected"], 1);
                assert_eq!(improved["selected"], 2);
            } else {
                assert_eq!(base["delivered_ids"], improved["delivered_ids"]);
            }
            if case.id == "single" {
                assert_eq!(improved["delivered_ids"].as_array().unwrap().len(), 1);
            }
        }
    }
}
