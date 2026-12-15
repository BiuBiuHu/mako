//! `web_search`: one request to a search API, normalized to title/url/snippet.
//!
//! Each provider differs only in how the request is built and where results sit
//! in the response, so both are plain functions over `serde_json::Value` and are
//! unit-tested without a network. API formats checked on 2026-12-14:
//! - 博查 Bocha: <https://open.bochaai.com>, POST /v1/web-search, `data.webPages.value`
//! - Tavily: <https://docs.tavily.com/documentation/api-reference/endpoint/search>
//! - Brave: <https://api-dashboard.search.brave.com/app/documentation/web-search>
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchProvider {
    Bocha,
    Tavily,
    Brave,
}

impl SearchProvider {
    pub const ALL: [Self; 3] = [Self::Bocha, Self::Tavily, Self::Brave];

    pub fn name(self) -> &'static str {
        match self {
            Self::Bocha => "bocha",
            Self::Tavily => "tavily",
            Self::Brave => "brave",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Bocha => "博查 Bocha",
            Self::Tavily => "Tavily",
            Self::Brave => "Brave Search",
        }
    }
    pub fn default_key_env(self) -> &'static str {
        match self {
            Self::Bocha => "BOCHA_API_KEY",
            Self::Tavily => "TAVILY_API_KEY",
            Self::Brave => "BRAVE_SEARCH_API_KEY",
        }
    }
    pub fn default_endpoint(self) -> &'static str {
        match self {
            Self::Bocha => "https://api.bochaai.com/v1/web-search",
            Self::Tavily => "https://api.tavily.com/search",
            Self::Brave => "https://api.search.brave.com/res/v1/web/search",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Freshness {
    Day,
    Week,
    Month,
    Year,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SearchArgs {
    pub query: String,
    pub max_results: Option<usize>,
    pub freshness: Option<Freshness>,
}

pub(crate) const MAX_RESULTS: usize = 10;
const DEFAULT_RESULTS: usize = 5;
const MAX_SNIPPET: usize = 600;

impl SearchArgs {
    pub fn parse(arguments: &str) -> Result<Self> {
        let args: Self = serde_json::from_str(arguments)?;
        ensure!(!args.query.trim().is_empty(), "query 不能为空");
        ensure!(args.query.chars().count() <= 400, "query 最多 400 个字符");
        ensure!(
            args.max_results
                .is_none_or(|n| (1..=MAX_RESULTS).contains(&n)),
            "max_results 应为 1..={MAX_RESULTS}"
        );
        Ok(args)
    }
    pub fn count(&self) -> usize {
        self.max_results.unwrap_or(DEFAULT_RESULTS)
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub(crate) struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published: Option<String>,
}

/// The HTTP request for one provider, kept as data so tests can inspect it.
#[derive(Debug)]
pub(crate) enum Request {
    Post { body: Value },
    Get { query: Vec<(&'static str, String)> },
}

pub(crate) fn build(provider: SearchProvider, args: &SearchArgs) -> Request {
    let query = args.query.trim().to_owned();
    let count = args.count();
    match provider {
        SearchProvider::Bocha => Request::Post {
            body: json!({
                "query": query,
                "count": count,
                "summary": true,
                "freshness": match args.freshness {
                    None => "noLimit",
                    Some(Freshness::Day) => "oneDay",
                    Some(Freshness::Week) => "oneWeek",
                    Some(Freshness::Month) => "oneMonth",
                    Some(Freshness::Year) => "oneYear",
                },
            }),
        },
        SearchProvider::Tavily => {
            let mut body = json!({"query": query, "max_results": count, "search_depth": "basic"});
            if let Some(freshness) = args.freshness {
                body["time_range"] = json!(match freshness {
                    Freshness::Day => "day",
                    Freshness::Week => "week",
                    Freshness::Month => "month",
                    Freshness::Year => "year",
                });
            }
            Request::Post { body }
        }
        SearchProvider::Brave => {
            let mut params = vec![("q", query), ("count", count.to_string())];
            if let Some(freshness) = args.freshness {
                params.push((
                    "freshness",
                    match freshness {
                        Freshness::Day => "pd",
                        Freshness::Week => "pw",
                        Freshness::Month => "pm",
                        Freshness::Year => "py",
                    }
                    .into(),
                ));
            }
            Request::Get { query: params }
        }
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or("").trim().to_owned()
}

fn optional(value: &Value) -> Option<String> {
    Some(text(value)).filter(|s| !s.is_empty())
}

/// Brave highlights matches with `<strong>`; snippets must be plain text.
fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn clip(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= MAX_SNIPPET {
        return text;
    }
    let mut clipped: String = text.chars().take(MAX_SNIPPET).collect();
    clipped.push('…');
    clipped
}

pub(crate) fn parse(provider: SearchProvider, body: &Value, limit: usize) -> Result<Vec<Hit>> {
    let items = match provider {
        SearchProvider::Bocha => {
            // Bocha wraps errors in HTTP 200 with a non-200 `code`.
            if let Some(code) = body["code"].as_i64().filter(|c| *c != 200) {
                bail!(
                    "博查返回错误 {code}：{}",
                    body["msg"]
                        .as_str()
                        .or(body["message"].as_str())
                        .unwrap_or("未知错误")
                );
            }
            body["data"]["webPages"]["value"].as_array()
        }
        SearchProvider::Tavily => body["results"].as_array(),
        SearchProvider::Brave => body["web"]["results"].as_array(),
    };
    let Some(items) = items else {
        // Brave omits `web` when nothing matched.
        if provider == SearchProvider::Brave && body.get("type").is_some() {
            return Ok(Vec::new());
        }
        bail!("搜索接口返回了无法识别的格式");
    };
    Ok(items
        .iter()
        .filter_map(|item| {
            let (title, url, snippet, published) = match provider {
                SearchProvider::Bocha => (
                    text(&item["name"]),
                    text(&item["url"]),
                    optional(&item["summary"]).unwrap_or_else(|| text(&item["snippet"])),
                    optional(&item["datePublished"]),
                ),
                SearchProvider::Tavily => (
                    text(&item["title"]),
                    text(&item["url"]),
                    text(&item["content"]),
                    optional(&item["published_date"]),
                ),
                SearchProvider::Brave => (
                    strip_tags(&text(&item["title"])),
                    text(&item["url"]),
                    strip_tags(&text(&item["description"])),
                    optional(&item["page_age"]).or_else(|| optional(&item["age"])),
                ),
            };
            (!url.is_empty()).then(|| Hit {
                title,
                url,
                snippet: clip(&snippet),
                published,
            })
        })
        .take(limit)
        .collect())
}

/// Run the search. The API key is sent only to the configured endpoint.
pub(crate) async fn search(
    client: &reqwest::Client,
    provider: SearchProvider,
    endpoint: &str,
    key: &str,
    args: &SearchArgs,
) -> Result<Vec<Hit>> {
    let request = match build(provider, args) {
        Request::Post { body } => client.post(endpoint).json(&body).bearer_auth(key),
        Request::Get { query } => client
            .get(endpoint)
            .query(&query)
            .header("X-Subscription-Token", key)
            .header(reqwest::header::ACCEPT, "application/json"),
    };
    let response = request
        .send()
        .await
        .map_err(|error| anyhow::anyhow!("搜索请求失败：{}", super::fetch::describe(error)))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|error| anyhow::anyhow!("读取搜索结果失败：{}", super::fetch::describe(error)))?;
    if !status.is_success() {
        let hint = match status.as_u16() {
            401 | 403 => "（API Key 无效或无权限）",
            429 => "（请求过于频繁或额度用完）",
            _ => "",
        };
        bail!(
            "{} 返回 HTTP {}{hint}：{}",
            provider.label(),
            status.as_u16(),
            crate::tools::truncate(body.trim(), 300)
        );
    }
    let value: Value = serde_json::from_str(&body).context("搜索接口返回的不是 JSON")?;
    parse(provider, &value, args.count())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(json: Value) -> SearchArgs {
        SearchArgs::parse(&json.to_string()).unwrap()
    }

    #[test]
    fn validates_arguments() {
        assert!(SearchArgs::parse(r#"{"query":"  "}"#).is_err());
        assert!(SearchArgs::parse(r#"{"query":"a","max_results":11}"#).is_err());
        assert!(SearchArgs::parse(r#"{"query":"a","freshness":"hour"}"#).is_err());
        assert!(SearchArgs::parse(r#"{"query":"a","extra":1}"#).is_err());
        assert_eq!(args(json!({"query":"a"})).count(), 5);
    }

    #[test]
    fn maps_freshness_and_count_per_provider() {
        let a = args(json!({"query":" tokio 1.50 ","max_results":3,"freshness":"week"}));
        let Request::Post { body, .. } = build(SearchProvider::Bocha, &a) else {
            panic!()
        };
        assert_eq!(
            body,
            json!({"query":"tokio 1.50","count":3,"summary":true,"freshness":"oneWeek"})
        );
        let Request::Post { body, .. } = build(SearchProvider::Tavily, &a) else {
            panic!()
        };
        assert_eq!(body["time_range"], "week");
        assert_eq!(body["max_results"], 3);
        let Request::Get { query } = build(SearchProvider::Brave, &a) else {
            panic!()
        };
        assert!(query.contains(&("freshness", "pw".into())));
        assert!(query.contains(&("count", "3".into())));
    }

    #[test]
    fn parses_each_provider_shape() {
        let bocha = json!({"code":200,"data":{"webPages":{"value":[
            {"name":"Tokio 发布","url":"https://tokio.rs/blog","snippet":"短","summary":"长摘要","datePublished":"2026-12-01T00:00:00+08:00"},
            {"name":"无链接","url":""}
        ]}}});
        let hits = parse(SearchProvider::Bocha, &bocha, 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].snippet, "长摘要");
        assert!(hits[0].published.is_some());

        let tavily =
            json!({"results":[{"title":"T","url":"https://a.dev","content":"c","score":0.9}]});
        assert_eq!(
            parse(SearchProvider::Tavily, &tavily, 5).unwrap()[0].snippet,
            "c"
        );

        let brave = json!({"type":"search","web":{"results":[{"title":"<strong>Rust</strong> 1.92","url":"https://blog.rust-lang.org","description":"What&#39;s <strong>new</strong>","age":"2 days ago"}]}});
        let hit = &parse(SearchProvider::Brave, &brave, 5).unwrap()[0];
        assert_eq!(hit.title, "Rust 1.92");
        assert_eq!(hit.snippet, "What's new");
        assert!(
            parse(SearchProvider::Brave, &json!({"type":"search"}), 5)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn surfaces_provider_errors_and_limits_results() {
        let error = parse(
            SearchProvider::Bocha,
            &json!({"code":403,"msg":"余额不足"}),
            5,
        )
        .unwrap_err();
        assert!(error.to_string().contains("余额不足"));
        let many = json!({"results":(0..9).map(|i| json!({"title":i,"url":format!("https://x/{i}"),"content":"x".repeat(2000)})).collect::<Vec<_>>()});
        let hits = parse(SearchProvider::Tavily, &many, 2).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits[0].snippet.chars().count() <= MAX_SNIPPET + 1);
    }
}
