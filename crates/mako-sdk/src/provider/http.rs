//! HTTP transport shared by every wire protocol: client settings, auth and
//! custom headers, retry of 429/5xx before the body is read, bounded body
//! reads, SSE line splitting and key redaction.
//! Design: docs/custom-providers/04-engineering/technical-design.md
use super::*;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

pub(crate) struct Http {
    client: reqwest::Client,
    api_key: String,
    headers: HeaderMap,
}

/// What [`Http::post`] hands back: a response whose status is final (no more
/// retries) and whether its body is an SSE stream.
pub(crate) struct Sent {
    pub response: reqwest::Response,
    pub status: reqwest::StatusCode,
    pub sse: bool,
}

impl Http {
    /// `extra` are protocol headers (such as `anthropic-version`) that the
    /// configuration's own `headers` may override.
    pub fn new(
        config: &ProviderConfig,
        api_key: String,
        timeout_secs: u64,
        extra: &[(&'static str, &'static str)],
    ) -> Result<Self> {
        config.validate()?;
        ensure!(
            !api_key.trim().is_empty(),
            "API Key 为空，请设置 {}",
            config.api_key_env
        );
        let client = reqwest::Client::builder()
            // An idle limit, not a total one: a long streamed answer (thinking plus a
            // large file write) may take many minutes but keeps sending data. Each
            // successful read resets the timer; only a silent connection times out.
            .read_timeout(Duration::from_secs(timeout_secs))
            .connect_timeout(Duration::from_secs(15))
            // Long reasoning streams can keep one connection open for minutes.
            // TCP keepalive stops NAT/proxies from dropping it as idle, and a
            // short pool idle time avoids reusing a connection the other side
            // already closed (both surface as "connection abort" mid-body).
            .tcp_keepalive(Duration::from_secs(30))
            .pool_idle_timeout(Duration::from_secs(30))
            // Never follow redirects: the key header must not reach another host.
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(super::USER_AGENT)
            .build()?;
        let mut headers = HeaderMap::new();
        for (name, value) in extra {
            headers.insert(
                HeaderName::from_static(name),
                HeaderValue::from_static(value),
            );
        }
        for (name, value) in &config.headers {
            // Both were validated by `ProviderConfig::validate`.
            let name = HeaderName::from_bytes(name.as_bytes()).context("headers 名称无效")?;
            headers.insert(
                name,
                HeaderValue::from_str(value).context("headers 值无效")?,
            );
        }
        let auth = config.auth_header_name();
        let value = if auth == "authorization" {
            format!("Bearer {}", api_key.trim())
        } else {
            api_key.trim().to_owned()
        };
        let mut value = HeaderValue::from_str(&value)
            .map_err(|_| anyhow::anyhow!("API Key 含有不能放进 HTTP 头的字符"))?;
        // Keeps the key out of reqwest's Debug output.
        value.set_sensitive(true);
        headers.insert(
            HeaderName::from_bytes(auth.as_bytes()).context("auth_header 无效")?,
            value,
        );
        Ok(Self {
            client,
            api_key,
            headers,
        })
    }

    pub fn redact(&self, value: &str) -> String {
        let key = self.api_key.trim();
        if key.is_empty() {
            return value.into();
        }
        value.replace(key, "[REDACTED]")
    }

    /// A failed `send()`. Connection-level failures (refused, reset, timed
    /// out, TLS) are [`StreamInterrupted`] so the agent can retry; an invalid
    /// request is not.
    pub fn send_error(&self, error: reqwest::Error, prefix: &str) -> anyhow::Error {
        let builder = error.is_builder();
        let message = format!(
            "{prefix}{}",
            self.redact(&error_chain(&error.without_url()))
        );
        if builder {
            anyhow::anyhow!(message)
        } else {
            StreamInterrupted { message }.into()
        }
    }

    /// The response body broke off after the request was accepted.
    pub fn body_error(&self, error: reqwest::Error, prefix: &str) -> anyhow::Error {
        StreamInterrupted {
            message: format!(
                "{prefix}{}",
                self.redact(&error_chain(&error.without_url()))
            ),
        }
        .into()
    }

    /// POST `body`, retrying HTTP 429 and 5xx up to three attempts in total
    /// (waiting `Retry-After`, else 1 s, 2 s; at most 30 s). Nothing has been
    /// read from the body when this returns.
    pub async fn post(&self, endpoint: &str, body: &Value) -> Result<Sent> {
        for attempt in 0..3u32 {
            let response = self
                .client
                .post(endpoint)
                .headers(self.headers.clone())
                .json(body)
                .send()
                .await
                .map_err(|e| self.send_error(e, "模型连接失败: "))?;
            let status = response.status();
            if (status.as_u16() == 429 || status.is_server_error()) && attempt < 2 {
                let delay = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(1 << attempt)
                    .min(30);
                tokio::time::sleep(Duration::from_secs(delay)).await;
                continue;
            }
            let sse = status.is_success()
                && response
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|s| s.contains("text/event-stream"));
            return Ok(Sent {
                response,
                status,
                sse,
            });
        }
        unreachable!()
    }

    /// Read a whole (non-SSE) body, bounded by `MAX_RESPONSE_BYTES` even when
    /// the server sends no Content-Length.
    pub async fn read_body(&self, response: &mut reqwest::Response) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| self.body_error(e, "读取模型响应失败: "))?
        {
            ensure!(
                bytes.len() + chunk.len() <= MAX_RESPONSE_BYTES,
                response_too_large()
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    /// `模型 API HTTP <status>: <redacted, truncated body>`.
    pub fn status_error(&self, status: reqwest::StatusCode, body: &[u8]) -> anyhow::Error {
        anyhow::anyhow!(
            "模型 API HTTP {}: {}",
            status.as_u16(),
            crate::tools::truncate(&self.redact(&String::from_utf8_lossy(body)), 2000)
        )
    }

    /// Split an SSE body into events and pass each event's joined `data:`
    /// lines to `on_event`, which returns true once the reply is complete
    /// (reading then stops). `event:`/`id:` lines are ignored: both protocols
    /// repeat the event type inside the JSON.
    pub async fn read_sse(
        &self,
        response: &mut reqwest::Response,
        mut on_event: impl FnMut(&str) -> Result<bool>,
    ) -> Result<()> {
        let mut pending = Vec::new();
        let mut event = String::new();
        let mut wire = 0usize;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| self.body_error(e, "读取模型流失败: "))?
        {
            // Runaway guard only: memory is bounded by the protocol's own
            // kept-output count and the event buffers below.
            wire += chunk.len();
            ensure!(
                wire <= MAX_STREAM_WIRE_BYTES,
                "模型流超过 {} MiB，已中止",
                MAX_STREAM_WIRE_BYTES >> 20
            );
            pending.extend_from_slice(&chunk);
            ensure!(
                pending.len() + event.len() <= MAX_RESPONSE_BYTES,
                "单个流式事件超过 {} MiB",
                MAX_RESPONSE_BYTES >> 20
            );
            // Split on bytes, so a multi-byte UTF-8 character cut by a chunk
            // boundary is decoded only once its line is complete.
            while let Some(index) = pending.iter().position(|b| *b == b'\n') {
                let bytes = pending.drain(..=index).collect::<Vec<_>>();
                let line = std::str::from_utf8(&bytes)?.trim_end_matches(['\n', '\r']);
                if line.is_empty() {
                    if !event.is_empty() {
                        let finished = on_event(event.trim_end())?;
                        event.clear();
                        if finished {
                            return Ok(());
                        }
                    }
                } else if let Some(data) = line.strip_prefix("data:") {
                    event.push_str(data.strip_prefix(' ').unwrap_or(data));
                    event.push('\n');
                }
            }
        }
        // An event without its terminating blank line is incomplete: the
        // protocol's own completeness check reports the interruption.
        Ok(())
    }
}
