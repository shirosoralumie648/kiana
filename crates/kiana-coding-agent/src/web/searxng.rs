//! Optional local SearXNG backend. Only the launcher selects the destination.
//! Do not inherit proxy settings, cookies or keys from the hosted engines.
//! See <https://docs.searxng.org/dev/search_api.html>.
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use url::{Host, Url};

use super::search::{
    SearchChain, SearchEngine, SearchEngineError as Error, SearchQuery, SearchRecency,
    SearchResult, normalize_item,
};

const MAX_RESPONSE: usize = 2 * 1024 * 1024;

pub(super) fn configured() -> Option<SearchChain> {
    let raw = std::env::var("KIANA_SEARXNG_URL").ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    // A broken explicit configuration must not silently send queries to
    // another provider if a developer also has BRAVE_API_KEY in their shell.
    let engine =
        endpoint(raw.trim()).map(|url| Arc::new(LocalSearch(url)) as Arc<dyn SearchEngine>);
    Some(SearchChain::new(engine, vec![], vec![]))
}

fn endpoint(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !matches!(url.path(), "/" | "/search")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port() == Some(0)
    {
        return None;
    }
    match url.host()? {
        Host::Ipv4(ip) if ip.is_loopback() => {}
        Host::Ipv6(ip) if ip.is_loopback() => {}
        Host::Domain("localhost") => url.set_host(Some("127.0.0.1")).ok()?,
        _ => return None,
    }
    url.set_path("/search");
    Some(url)
}

struct LocalSearch(Url);

#[derive(Deserialize)]
struct Hit {
    title: Option<String>,
    url: Option<String>,
    content: Option<String>,
    #[serde(rename = "publishedDate")]
    published: Option<String>,
}

#[derive(Deserialize)]
struct Page {
    results: Vec<Hit>,
}

fn form(query: &SearchQuery) -> Result<String, Error> {
    let mut data = url::form_urlencoded::Serializer::new(String::new());
    data.append_pair("q", &query.query)
        .append_pair("format", "json");
    if let Some(period) = query.recency {
        let time = match period {
            SearchRecency::Day => "day",
            SearchRecency::Month => "month",
            SearchRecency::Year => "year",
            SearchRecency::Week => {
                return Err(Error::Fatal(
                    "SearXNG 不支持按周筛选，请改用 day、month 或 year。".into(),
                ));
            }
        };
        data.append_pair("time_range", time);
    }
    Ok(data.finish())
}

#[async_trait]
impl SearchEngine for LocalSearch {
    fn id(&self) -> &str {
        "searxng"
    }

    async fn search(&self, query: &SearchQuery) -> Result<Vec<SearchResult>, Error> {
        if kiana_core::config::is_offline_mode_enabled() {
            return Err(Error::Fatal("离线模式已阻止网页搜索。".into()));
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| Error::Fatal("无法初始化本机搜索连接。".into()))?;
        let mut response = client
            .post(self.0.clone())
            .header("content-type", "application/x-www-form-urlencoded")
            .header("accept", "application/json")
            .body(form(query)?)
            .send()
            .await
            .map_err(|_| {
                Error::Fatal("无法连接本机 SearXNG，请检查服务和 KIANA_SEARXNG_URL。".into())
            })?;
        match response.status().as_u16() {
            200 => {}
            403 => {
                return Err(Error::Fatal(
                    "SearXNG 拒绝了请求，请在 search.formats 中启用 json。".into(),
                ));
            }
            code => return Err(Error::Fatal(format!("SearXNG 返回 HTTP {code}。"))),
        }
        let mut buf = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| Error::BadResponse("读取本机搜索结果失败。".into()))?
        {
            if chunk.len() > MAX_RESPONSE - buf.len() {
                return Err(Error::BadResponse("搜索结果超过 2 MiB。".into()));
            }
            buf.extend_from_slice(&chunk);
        }
        let page: Page = serde_json::from_slice(&buf)
            .map_err(|_| Error::BadResponse("SearXNG 没有返回 JSON 搜索结果。".into()))?;
        Ok(page
            .results
            .into_iter()
            .filter_map(|hit| {
                normalize_item(
                    self.id(),
                    hit.title.as_deref(),
                    hit.url.as_deref(),
                    hit.content.as_deref(),
                    hit.published.as_deref(),
                )
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_local_search_paths_are_allowed() {
        for invalid in [
            "http://example.com",
            "file:///search",
            "http://10.0.0.1:8080/search",
            "http://user:secret@localhost/",
            "http://localhost/admin",
            "http://127.0.0.1/?a",
            "http://127.0.0.1/#search",
            "http://localhost.example.org:8080/",
        ] {
            assert!(endpoint(invalid).is_none());
        }
        assert_eq!(
            endpoint("http://localhost:8080").unwrap().as_str(),
            "http://127.0.0.1:8080/search"
        );
        assert!(endpoint("http://[::1]:8080/search").is_some());
    }
}
