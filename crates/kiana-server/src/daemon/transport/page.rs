//! Bounded replay of the daemon's public event feed.
use super::super::*;

impl DaemonServer {
    pub(in crate::daemon) fn latest_page(
        &self,
        request: &Request<Incoming>,
    ) -> Response<ServerBody> {
        let limit = query_param(request.uri().query(), "limit")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(self.config.latest_page_limit)
            .clamp(1, 10_000);
        let page = self.feed.latest_page(limit);
        let events: Vec<Value> = page
            .events
            .iter()
            .filter_map(|event| serde_json::from_str(event.json()).ok())
            .collect();
        control::json_status(
            StatusCode::OK,
            &json!({
                "events": events,
                "since": page.since,
                "has_more": page.has_more,
            }),
        )
    }
}
