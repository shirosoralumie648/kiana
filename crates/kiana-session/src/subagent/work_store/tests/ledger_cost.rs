use super::*;

struct NullCost;

#[async_trait]
impl SessionChange for NullCost {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn std::any::Any + Send>, BoxError> {
        let mut draft = tx.doc(&work_target()).await?;
        let mut document = draft.value_mut();
        let works = works_mut(&mut document)?;
        let work = works.get_mut("1").expect("work");
        work["runs"]["run-1"]["state"]["result"]["usage"]["cost"] = JsonValue::Null;
        Ok(Box::new(()))
    }
}

#[tokio::test]
async fn non_finite_cost_cannot_corrupt_the_ledger() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    store
        .begin(WorkRecord::new(
            request(1, "run-1"),
            "session-cost",
            None,
            None,
            1,
        ))
        .await
        .expect("begin");
    let mut result = failure(1, "run-1");
    result.usage.cost = f64::INFINITY;
    store.finish("session-cost", &result).await.expect("finish");

    let record = store
        .load("session-cost", WorkId(1))
        .await
        .expect("a non-finite cost must not make the ledger undecodable")
        .expect("record");
    assert_eq!(record.terminal_result().expect("terminal").usage.cost, 0.0);

    // 旧记录里的 JSON null（serde_json 对非有限 f64 的编码）也要能读回。
    store
        .store
        .commit("session-cost", &NullCost)
        .await
        .expect("null cost");
    let record = store
        .load("session-cost", WorkId(1))
        .await
        .expect("null cost must decode")
        .expect("record");
    assert_eq!(record.terminal_result().expect("terminal").usage.cost, 0.0);
}
