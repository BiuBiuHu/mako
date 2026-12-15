//! `web_fetch`: download one public web page and turn it into Markdown.
//!
//! Safety model (see docs/web-search): every hop of a redirect chain is checked
//! against private address ranges, the checked IPs are pinned into the HTTP client
//! so a second DNS answer cannot swap them (DNS rebinding), and the body is read
//! with a hard byte cap.
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use reqwest::{Url, header};

/// Bytes read from one response; the rest is dropped.
pub(crate) const MAX_BODY: usize = 5 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
pub(crate) const TIMEOUT: Duration = Duration::from_secs(30);
const USER_AGENT: &str = concat!(
    "Mozilla/5.0 (compatible; Mako/",
    env!("CARGO_PKG_VERSION"),
    ")"
);

/// A downloaded page, already converted. Cached so paging does not refetch.
#[derive(Debug)]
pub(crate) struct Page {
    pub url: String,
    pub title: Option<String>,
    pub content_type: String,
    pub markdown: String,
    /// The body was longer than [`MAX_BODY`] and was cut.
    pub body_truncated: bool,
}

/// Only http(s) URLs without embedded credentials.
pub(crate) fn parse_url(raw: &str) -> Result<Url> {
    let url = Url::parse(raw.trim()).context("URL 格式无效，需要完整的 http(s):// 地址")?;
    ensure!(
        matches!(url.scheme(), "http" | "https"),
        "只支持 http 和 https 地址"
    );
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "URL 不能包含用户名或密码"
    );
    ensure!(url.host_str().is_some(), "URL 缺少主机名");
    Ok(url)
}

/// Loopback, private, link-local (cloud metadata), CGNAT, multicast and other
/// addresses that do not belong to the public internet.
pub(crate) fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || a == 0
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0)
                || (a == 198 && (18..20).contains(&b))
                || a >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_private(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
        }
    }
}

fn proxy_configured() -> bool {
    [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ]
    .iter()
    .any(|name| std::env::var(name).is_ok_and(|v| !v.trim().is_empty()))
}

/// Resolve the host and decide which addresses this hop may use.
/// Returns the addresses to pin, or `None` to let a configured proxy resolve.
async fn check_host(url: &Url, allow_private: bool) -> Result<Option<Vec<SocketAddr>>> {
    let host = url.host_str().context("URL 缺少主机名")?;
    let port = url.port_or_known_default().unwrap_or(80);
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let addrs: Vec<SocketAddr> = match host.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => match tokio::net::lookup_host((host, port)).await {
            Ok(addrs) => addrs.collect(),
            // Behind a corporate proxy local DNS may not resolve public names;
            // the proxy does it, so the private-address check cannot run here.
            Err(_) if proxy_configured() => return Ok(None),
            Err(error) => bail!("无法解析域名 {host}：{error}"),
        },
    };
    ensure!(!addrs.is_empty(), "域名 {host} 没有可用地址");
    if !allow_private {
        if let Some(addr) = addrs.iter().find(|a| is_private(a.ip())) {
            bail!(
                "拒绝访问内网或本机地址 {host}（{}）。如确需访问，在配置 [web] 中设置 allow_private_hosts = true",
                addr.ip()
            );
        }
    }
    Ok(Some(addrs))
}

fn client_for(url: &Url, addrs: Option<&[SocketAddr]>) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(USER_AGENT);
    if let (Some(host), Some(addrs)) = (url.host_str(), addrs) {
        if addrs.iter().all(|a| is_private(a.ip())) {
            // A local service is never reached through an outbound proxy.
            builder = builder.no_proxy();
        }
        if host.parse::<IpAddr>().is_err() {
            builder = builder.resolve_to_addrs(host, addrs);
        }
    }
    Ok(builder.build()?)
}

/// Download `url`, following at most [`MAX_REDIRECTS`] checked redirects.
pub(crate) async fn fetch(url: Url, allow_private: bool) -> Result<Page> {
    let mut url = url;
    for _ in 0..=MAX_REDIRECTS {
        let addrs = check_host(&url, allow_private).await?;
        let client = client_for(&url, addrs.as_deref())?;
        let response = client
            .get(url.clone())
            .header(
                header::ACCEPT,
                "text/html,application/xhtml+xml,text/markdown,text/plain;q=0.9,application/json;q=0.8,*/*;q=0.5",
            )
            .send()
            .await
            .map_err(|error| anyhow::anyhow!("请求失败：{}", describe(error)))?;
        let status = response.status();
        if status.is_redirection() {
            let location = response
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .context("重定向缺少 Location")?;
            url = parse_url(url.join(location)?.as_str())?;
            continue;
        }
        ensure!(
            status.is_success(),
            "HTTP {}：{}",
            status.as_u16(),
            status.canonical_reason().unwrap_or("请求失败")
        );
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let final_url = response.url().clone();
        let (body, body_truncated) = read_capped(response).await?;
        let (markdown, title) = convert(&body, &content_type, Some(&final_url))?;
        return Ok(Page {
            url: final_url.to_string(),
            title,
            content_type: content_type
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_owned(),
            markdown,
            body_truncated,
        });
    }
    bail!("重定向超过 {MAX_REDIRECTS} 次")
}

/// reqwest errors repeat the URL; the model already knows it.
pub(crate) fn describe(error: reqwest::Error) -> String {
    let timeout = error.is_timeout();
    let error = error.without_url();
    let mut text = error.to_string();
    let mut source = std::error::Error::source(&error);
    while let Some(inner) = source {
        text.push_str(&format!("：{inner}"));
        source = inner.source();
    }
    if timeout {
        text = format!("超过 {} 秒未完成（{text}）", TIMEOUT.as_secs());
    }
    text
}

async fn read_capped(mut response: reqwest::Response) -> Result<(Vec<u8>, bool)> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| anyhow::anyhow!("读取网页失败：{}", describe(error)))?
    {
        let keep = chunk.len().min(MAX_BODY - body.len());
        body.extend_from_slice(&chunk[..keep]);
        if body.len() >= MAX_BODY {
            return Ok((body, true));
        }
    }
    Ok((body, false))
}

/// Charset from the Content-Type header, else from a `<meta>` tag near the top.
pub(crate) fn decode(body: &[u8], content_type: &str) -> String {
    let declared = charset_param(content_type).or_else(|| {
        let head = String::from_utf8_lossy(&body[..body.len().min(4096)]).to_ascii_lowercase();
        let at = head.find("charset=")?;
        let rest = head[at + 8..].trim_start_matches(['"', '\'']);
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(rest.len());
        Some(rest[..end].to_owned())
    });
    let encoding = declared
        .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    encoding.decode(body).0.into_owned()
}

fn charset_param(content_type: &str) -> Option<String> {
    content_type.split(';').find_map(|part| {
        let (key, value) = part.split_once('=')?;
        (key.trim() == "charset").then(|| value.trim().trim_matches('"').to_owned())
    })
}

fn convert(
    body: &[u8],
    content_type: &str,
    base: Option<&Url>,
) -> Result<(String, Option<String>)> {
    let mime = content_type.split(';').next().unwrap_or("").trim();
    let text = decode(body, content_type);
    let html = matches!(mime, "text/html" | "application/xhtml+xml")
        || (mime.is_empty() && looks_like_html(&text));
    if html {
        let title = html_title(&text);
        return Ok((html_to_markdown(&text, base)?, title));
    }
    let textual = mime.starts_with("text/")
        || mime.is_empty()
        || matches!(
            mime,
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/x-yaml"
                | "application/yaml"
                | "application/toml"
        )
        || mime.ends_with("+json")
        || mime.ends_with("+xml");
    ensure!(
        textual,
        "不支持的内容类型 {mime}：web_fetch 只读取网页和文本（PDF、图片等请下载后用其他方式处理）"
    );
    Ok((text, None))
}

fn looks_like_html(text: &str) -> bool {
    let head = text[..text.len().min(512)]
        .trim_start()
        .to_ascii_lowercase();
    head.starts_with("<!doctype html") || head.starts_with("<html")
}

pub(crate) fn html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let open_end = start + lower[start..].find('>')? + 1;
    let close = open_end + lower[open_end..].find("</title")?;
    let title = html[open_end..close]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let title = title
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    (!title.is_empty()).then_some(title)
}

/// Page chrome (navigation, scripts, forms) is dropped; the article stays.
/// Images become their alt text, and relative links are made absolute so the
/// model can pass them straight back to web_fetch.
pub(crate) fn html_to_markdown(html: &str, base: Option<&Url>) -> Result<String> {
    use htmd::element_handler::{Element, HandlerResult, Handlers};
    let base = base.cloned();
    let converter = htmd::HtmlToMarkdown::builder()
        .skip_tags(vec![
            "head", "script", "style", "noscript", "template", "svg", "canvas", "iframe", "object",
            "embed", "form", "button", "input", "select", "textarea", "nav", "footer", "aside",
        ])
        .add_handler(vec!["img"], |_: &dyn Handlers, element: &Element| {
            let alt = element.node.attr("alt")?;
            let alt = alt.trim();
            (!alt.is_empty()).then(|| HandlerResult::from(alt.replace(['[', ']'], "")))
        })
        .add_handler(
            vec!["a"],
            move |handlers: &dyn Handlers, element: &Element| {
                let text = handlers.walk_children_content(element.node, element.context);
                let label = text.trim();
                let Some(href) = element.node.attr("href").map(|h| h.trim().to_owned()) else {
                    return Some(label.into());
                };
                if label.is_empty() {
                    return None;
                }
                // In-page anchors and javascript: links carry no information.
                if href.is_empty() || href.starts_with('#') || href.starts_with("javascript:") {
                    return Some(label.into());
                }
                let target = match &base {
                    Some(base) => base.join(&href).map(String::from).unwrap_or(href),
                    None => href,
                };
                Some(
                    format!(
                        "[{label}]({})",
                        target.replace(' ', "%20").replace(')', "%29")
                    )
                    .into(),
                )
            },
        )
        .build();
    let markdown = converter.convert(html).context("HTML 转 Markdown 失败")?;
    Ok(squeeze_blank_lines(&markdown))
}

fn squeeze_blank_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = 0;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_http_and_credentials() {
        assert!(parse_url("file:///etc/passwd").is_err());
        assert!(parse_url("ftp://example.com/a").is_err());
        assert!(parse_url("https://user:pw@example.com/").is_err());
        assert!(parse_url("example.com").is_err());
        assert!(parse_url("https://docs.rs/tokio").is_ok());
    }

    #[test]
    fn private_ranges_cover_metadata_and_mapped_addresses() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
        ] {
            assert!(is_private(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111"] {
            assert!(!is_private(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn converts_article_and_drops_page_chrome() {
        let html = "<html><head><title>Tokio &amp; Rust</title><script>evil()</script></head><body><nav>Home | Docs</nav><h1>Spawn</h1><p>Use <code>tokio::spawn</code>, see <a href=\"../task/index.html\">task docs</a> or <a href=\"#top\">top</a>.</p><img src=\"/logo.svg\"><img src=\"/arch.png\" alt=\"架构图\"><pre><code>let x = 1;</code></pre><footer>©</footer></body></html>";
        assert_eq!(html_title(html).as_deref(), Some("Tokio & Rust"));
        let base = Url::parse("https://docs.rs/tokio/latest/tokio/runtime/index.html").unwrap();
        let md = html_to_markdown(html, Some(&base)).unwrap();
        assert!(
            md.contains("[task docs](https://docs.rs/tokio/latest/tokio/task/index.html)"),
            "{md}"
        );
        assert!(md.contains(" or top."), "{md}");
        assert!(md.contains("架构图") && !md.contains("logo.svg"), "{md}");
        assert!(md.contains("# Spawn"), "{md}");
        assert!(md.contains("`tokio::spawn`"), "{md}");
        assert!(md.contains("let x = 1;"), "{md}");
        for gone in ["evil", "Home | Docs", "©"] {
            assert!(!md.contains(gone), "{gone} in {md}");
        }
    }

    #[test]
    fn decodes_gbk_from_header_or_meta() {
        let (gbk, _, _) = encoding_rs::GBK.encode("中文文档");
        assert_eq!(decode(&gbk, "text/html; charset=GBK"), "中文文档");
        let mut page = b"<html><head><meta charset=\"gb2312\"></head><body>".to_vec();
        page.extend_from_slice(&gbk);
        assert!(decode(&page, "text/html").contains("中文文档"));
        assert_eq!(decode("默认".as_bytes(), ""), "默认");
    }

    #[test]
    fn refuses_binary_content() {
        let error = convert(b"%PDF-1.7", "application/pdf", None).unwrap_err();
        assert!(error.to_string().contains("application/pdf"));
        assert_eq!(
            convert(b"{\"a\":1}", "application/json", None).unwrap().0,
            "{\"a\":1}"
        );
    }
}
