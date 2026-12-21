//! Compare fully accounted deliveries, keeping independent worker caches separate.
use super::*;
use kiana_agent_core::AgentMessage;
use kiana_session_core::session_manager::{SessionMessageEntry, SessionMessageType};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Campaign {
    #[serde(default)]
    prices: Prices,
    runs: Vec<Run>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Run {
    strategy: String,
    task: String,
    success: bool,
    latency_ms: u64,
    requests: Vec<Request>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    stream: String,
    phase: String,
    provider: String,
    model: String,
    input: Option<u64>,
    output: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
    provider_usd: Option<f64>,
}
impl Request {
    fn entry(&self, id: usize) -> SessionEntry {
        let bill = self.provider_usd.filter(|v| v.is_finite() && *v >= 0.0);
        let raw = json!({
            "role":"assistant","provider":self.provider,"model":self.model,
            "usage":{"input":self.input,"output":self.output,"cacheRead":self.cache_read,"cacheWrite":self.cache_write,
                "cost":{"total":bill,"totalFromProvider":bill.is_some()}}
        });
        SessionEntry::Message(SessionMessageEntry {
            kind: SessionMessageType::Marker,
            id: id.to_string(),
            parent_id: None,
            timestamp: String::new(),
            message: AgentMessage::Custom(Box::new(
                raw.as_object().unwrap().clone().into_iter().collect(),
            )),
            raw_message: None,
        })
    }

    fn priced(&self, prices: &Prices) -> Option<f64> {
        let r = prices.get(&self.provider, &self.model)?;
        let value = (self.input? as f64 * r.input
            + self.output? as f64 * r.output
            + self.cache_read? as f64 * r.cache_read
            + self.cache_write? as f64 * r.cache_write)
            / 1e6;
        value.is_finite().then_some(value)
    }
}

fn per_success(total: Option<f64>, accepted: usize) -> Option<f64> {
    (accepted != 0)
        .then(|| total.map(|t| t / accepted as f64))
        .flatten()
}

fn analyze(strategy: &str, group: &[&Run], prices: &Prices) -> Value {
    let accepted = group.iter().filter(|r| r.success).count();
    let latency: f64 = group.iter().map(|r| r.latency_ms as f64).sum();
    let mut phases = BTreeMap::<&str, usize>::new();
    let mut runs = vec![];
    let mut estimated = Some(0.);
    let mut billed = Some(0.);
    for run in group {
        let mut streams = BTreeMap::<&str, Vec<SessionEntry>>::new();
        for (i, r) in run.requests.iter().enumerate() {
            *phases.entry(&r.phase).or_default() += 1;
            streams.entry(&r.stream).or_default().push(r.entry(i));
            estimated = estimated.zip(r.priced(prices)).map(|(a, b)| a + b);
            billed = billed
                .zip(r.provider_usd.filter(|v| v.is_finite() && *v >= 0.))
                .map(|(a, b)| a + b);
        }
        let reports: BTreeMap<_, _> = streams
            .into_iter()
            .map(|(name, entries)| (name, prices.attribute(&entries)))
            .collect();
        runs.push(json!({"task":run.task,"success":run.success,"latencyMs":run.latency_ms,"streams":reports}));
    }
    json!({"strategy":strategy,"successes":accepted,"deliveries":group.len(),"passRate":accepted as f64/group.len() as f64,
        "meanLatencyMs":latency/group.len() as f64, "requestCounts":phases, "providerBilledUsd":billed,
        "providerUsdPerSuccess":per_success(billed,accepted),"estimatedFromUsageUsd":estimated,
        "estimatedUsdPerSuccess":per_success(estimated,accepted),"runs":runs})
}

pub(super) fn summarize(input: Campaign) -> Result<Value, String> {
    let mut groups = BTreeMap::<&str, Vec<&Run>>::new();
    let mut unique = HashSet::new();
    let mut tasks = HashSet::new();
    for run in &input.runs {
        if run.strategy.is_empty()
            || run.task.is_empty()
            || !unique.insert((&run.strategy, &run.task))
            || run.requests.is_empty()
            || run
                .requests
                .iter()
                .any(|r| r.phase.is_empty() || r.stream.is_empty())
        {
            return Err("each strategy needs one non-empty request trace per task".into());
        }
        tasks.insert(&run.task);
        groups.entry(&run.strategy).or_default().push(run);
    }
    if tasks.is_empty() || groups.values().any(|g| g.len() != tasks.len()) {
        return Err("incomplete task pairing across strategies".into());
    }
    let reports: Vec<_> = groups
        .iter()
        .map(|(strategy, group)| analyze(strategy, group, &input.prices))
        .collect();
    Ok(json!({"scope":"allDeclaredRequests","groups":reports}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Campaign {
        serde_json::from_str(include_str!("fixture.json")).unwrap()
    }
    #[test]
    fn prices_all_phases_and_isolates_worker_history() {
        let value = summarize(fixture()).unwrap();
        let groups = value["groups"].as_array().unwrap();
        assert_eq!(groups.len(), 3);
        let delegated = &groups[0];
        assert_eq!(delegated["strategy"], "delegate");
        assert_eq!(delegated["requestCounts"]["return"], 1);
        assert_eq!(
            delegated["runs"][0]["streams"]["worker"]["coldStart"]["rePrefillTokens"],
            98
        );
        assert_eq!(
            delegated["runs"][0]["streams"]["desk"]["coldStart"]["rePrefillTokens"],
            200
        );
        let switch = &groups[1];
        assert_eq!(switch["requestCounts"]["retry"], 1);
        assert_eq!(switch["requestCounts"]["route"], 1);
        let rate = switch["runs"][0]["streams"]["desk"]["coldStart"]["additionalSwitchCostUsd"]
            .as_f64()
            .unwrap();
        assert!((rate - 0.0004).abs() < 1e-12);
        let total = (160. * 6. + 100. + 18. * 15. + 265. * 3. + 440. * 0.5 + 69. * 4.) / 1e6;
        assert!((switch["estimatedUsdPerSuccess"].as_f64().unwrap() - total).abs() < 1e-12);
        assert!(switch["providerBilledUsd"].is_null());
    }
    #[test]
    fn sparse_cache_stats_do_not_erase_a_separate_invoice() {
        let mut input = fixture();
        let req = &mut input.runs[1].requests[0];
        req.provider_usd = Some(0.125);
        req.cache_read = None;
        let report = input.prices.attribute(&[req.entry(0)]);
        assert_eq!(report.cold_start.provider_billed_cost_usd, Some(0.125));
        assert_eq!(report.cold_start.re_prefill_tokens, None);
        assert_eq!(report.cold_start.turns[0].provider, "fixture");
        assert_eq!(req.priced(&input.prices), None);
    }

    #[test]
    fn provider_invoices_remain_independent_of_prices_and_failures_cost_money() {
        let mut suite = fixture();
        suite.prices = Prices::default();
        for run in &mut suite.runs {
            run.success = false;
            for req in &mut run.requests {
                req.provider_usd = Some(0.1);
            }
        }
        let result = summarize(suite).unwrap();
        let group = &result["groups"][1];
        assert_eq!(group["providerBilledUsd"], 0.5);
        assert!(group["providerUsdPerSuccess"].is_null());
        assert!(group["estimatedFromUsageUsd"].is_null());
        assert_eq!(group["passRate"], 0.);
        let mut suite = fixture();
        suite.runs[0].task = "unpaired".into();
        assert!(summarize(suite).is_err());
    }
}
