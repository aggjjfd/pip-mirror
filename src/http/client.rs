use std::time::Duration;

use bytes::Bytes;
use futures::{Stream, StreamExt};
use reqwest::Response;
use reqwest_middleware::{
    ClientBuilder as MiddlewareClientBuilder, ClientWithMiddleware,
    Error as MiddlewareError,
};
use serde_json::Value;
use url::Url;

use crate::http::error::HttpError;
use crate::http::middleware::{MirrorRetryError, MirrorRetryMiddleware};
use crate::http::mirror_target::MirrorTarget;
use crate::http::policy::RetryPolicy;
use crate::redact::redact_url_for_display;

/// 构建 HTTP 客户端时发生的错误。
#[derive(Debug)]
pub enum HttpClientError {
    /// 镜像地址解析失败。
    InvalidMirror(String),
    /// 底层 reqwest 客户端构建失败。
    Build(reqwest::Error),
}

impl std::fmt::Display for HttpClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpClientError::InvalidMirror(s) => {
                write!(f, "镜像地址无效: {s}")
            }
            HttpClientError::Build(e) => write!(f, "构建 HTTP 客户端失败: {e}"),
        }
    }
}

impl std::error::Error for HttpClientError {}

/// 构建 [`HttpClient`] 的配置器。
pub struct HttpClientBuilder {
    mirrors: Vec<MirrorTarget>,
    timeout_secs: u64,
    policy: RetryPolicy,
}

impl HttpClientBuilder {
    /// 创建一个新的构建器。
    pub fn new() -> Self {
        Self {
            mirrors: Vec::new(),
            timeout_secs: 300,
            policy: RetryPolicy::mirror_default(),
        }
    }

    /// 配置镜像列表；会校验每个 URL 是否可解析。
    pub fn with_mirrors(
        mut self,
        mirrors: Vec<crate::config::MirrorSpec>,
    ) -> Result<Self, HttpClientError> {
        self.mirrors = parse_mirror_targets(&mirrors)?;
        Ok(self)
    }

    /// 配置请求超时时间（秒）。
    pub fn with_timeout(mut self, secs: u64) -> Self {
        self.timeout_secs = secs;
        self
    }

    /// 配置重试策略。
    pub fn with_policy(mut self, policy: RetryPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// 构建 [`HttpClient`]。
    pub fn build(self) -> Result<HttpClient, HttpClientError> {
        let inner = reqwest::Client::builder()
            // 部分镜像（如阿里云）会拒绝空的 User-Agent，显式声明以兼容。
            .user_agent(concat!("pip-mirror/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(self.timeout_secs))
            .build()
            .map_err(HttpClientError::Build)?;

        let client = MiddlewareClientBuilder::new(inner)
            .with(MirrorRetryMiddleware::new(
                self.mirrors,
                self.policy.clone(),
            ))
            .build();

        Ok(HttpClient {
            client,
            policy: self.policy,
        })
    }
}

impl Default for HttpClientBuilder {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_mirror_targets(
    mirrors: &[crate::config::MirrorSpec],
) -> Result<Vec<MirrorTarget>, HttpClientError> {
    mirrors
        .iter()
        .map(|spec| {
            let url = Url::parse(spec.url()).map_err(|e| {
                HttpClientError::InvalidMirror(format!(
                    "{}: {e}",
                    redact_url_for_display(spec.url())
                ))
            })?;
            Ok(MirrorTarget {
                origin: url,
                json_path: spec.json_path().map(str::to_string),
            })
        })
        .collect()
}

/// 统一 HTTP 客户端，内置镜像重试中间件。
#[derive(Clone)]
pub struct HttpClient {
    client: ClientWithMiddleware,
    policy: RetryPolicy,
}

impl HttpClient {
    /// 创建一个新的构建器。
    pub fn builder() -> HttpClientBuilder {
        HttpClientBuilder::new()
    }

    /// 从已构造好的 ClientWithMiddleware 与策略创建 HttpClient。
    /// 用于测试注入 mock middleware，也允许调用方完全自定义 transport。
    pub fn from_client_with_policy(
        client: ClientWithMiddleware,
        policy: RetryPolicy,
    ) -> Self {
        Self { client, policy }
    }

    /// 发送 GET 请求并解析为 JSON。
    ///
    /// 底层 `MirrorRetryMiddleware` 会先处理镜像切换与 HTTP 层重试；
    /// 当响应体 JSON 解析失败且策略允许时，本方法会在应用层按 `RetryPolicy` 再次重试，
    /// 每次重试都会重新进入中间件链路。调用方应将 `RetryPolicy` 视为整体上限而非精确次数。
    pub async fn get_json(&self, url: &str) -> Result<Value, HttpError> {
        for attempt in 0..self.policy.max_attempts {
            match self.try_get_json_once(url, attempt).await? {
                std::ops::ControlFlow::Continue(()) => continue,
                std::ops::ControlFlow::Break(value) => return Ok(value),
            }
        }

        // max_attempts 为 0 时循环体不会执行；循环正常耗尽也走到这里。
        Err(HttpError::RetryExhausted {
            url: url.to_string(),
        })
    }

    async fn try_get_json_once(
        &self,
        url: &str,
        attempt: usize,
    ) -> Result<std::ops::ControlFlow<Value, ()>, HttpError> {
        let bytes = self.fetch_body_with_retry(url).await?;

        let parsed = serde_json::from_slice::<Value>(&bytes);
        if should_retry_json_error(&parsed, attempt, &self.policy) {
            tokio::time::sleep(Duration::from_millis(self.policy.backoff_ms))
                .await;
            return Ok(std::ops::ControlFlow::Continue(()));
        }

        parsed.map(std::ops::ControlFlow::Break).map_err(|err| {
            HttpError::Json {
                url: url.to_string(),
                source: err.to_string(),
            }
        })
    }

    /// 读取完整响应体，并对**响应体读取阶段**的超时/连接错误重试。
    ///
    /// 镜像切换发生在 `MirrorRetryMiddleware` 内，只覆盖到「收到响应头」为止；
    /// 响应体流式读取发生在其外层，此处的抖动若不重试会让单次超时中止整次同步。
    async fn fetch_body_with_retry(
        &self,
        url: &str,
    ) -> Result<Vec<u8>, HttpError> {
        retry_body(self, url).await
    }

    /// 单次获取完整响应体。
    async fn fetch_body_once(&self, url: &str) -> Result<Vec<u8>, HttpError> {
        let resp = self.send_get(url).await?;
        check_body_ready(url, resp).await
    }

    fn should_retry_body(&self, err: &HttpError, attempt: usize) -> bool {
        is_body_retryable(err) && attempt + 1 < self.policy.max_attempts
    }

    async fn backoff_before_retry(&self, url: &str, err: &HttpError) {
        tracing::warn!(
            "读取 {} 响应体失败: {err}，准备重试",
            crate::redact::redact_url_for_display(url)
        );
        tokio::time::sleep(Duration::from_millis(self.policy.backoff_ms)).await;
    }

    /// 发送 GET 请求并读取完整响应体为字节。
    pub async fn get_bytes(&self, url: &str) -> Result<Vec<u8>, HttpError> {
        self.fetch_body_with_retry(url).await
    }

    /// 发送 GET 请求并读取完整响应体为文本。
    pub async fn get_text(&self, url: &str) -> Result<String, HttpError> {
        let bytes = self.fetch_body_with_retry(url).await?;
        String::from_utf8(bytes).map_err(|err| HttpError::Json {
            url: url.to_string(),
            source: format!("响应不是合法 UTF-8: {err}"),
        })
    }

    /// 发送 GET 请求并返回响应流，同时提供声明的 Content-Length（如有）。
    ///
    /// 注意：重试只覆盖到「拿到响应头」为止（由镜像中间件负责）。流式读取阶段的
    /// 错误会原样透传给调用方，因为重试意味着整个下载从头开始，需要由调用方
    /// 按业务语义决定是否值得。
    pub async fn get_stream(
        &self,
        url: &str,
    ) -> Result<
        (Option<u64>, impl Stream<Item = Result<Bytes, HttpError>>),
        HttpError,
    > {
        let resp = self.send_get(url).await?;
        check_success_status(url, resp.status())?;
        let content_length = resp.content_length();
        let url = url.to_string();
        let stream = resp
            .bytes_stream()
            .map(move |r| r.map_err(|e| map_reqwest_error(&url, e)));
        Ok((content_length, stream))
    }

    async fn send_get(&self, url: &str) -> Result<Response, HttpError> {
        self.client
            .get(url)
            .send()
            .await
            .map_err(|e| map_middleware_error(url, e))
    }
}

fn should_retry_json_error(
    parsed: &Result<Value, serde_json::Error>,
    attempt: usize,
    policy: &RetryPolicy,
) -> bool {
    match parsed {
        Ok(_) => false,
        Err(err) => {
            attempt + 1 < policy.max_attempts
                && (policy.retry_on_body_error)(err)
        }
    }
}

/// 校验状态码并读取完整响应体。
async fn check_body_ready(
    url: &str,
    resp: Response,
) -> Result<Vec<u8>, HttpError> {
    check_success_status(url, resp.status())?;
    let bytes = resp.bytes().await.map_err(|e| map_reqwest_error(url, e))?;
    Ok(bytes.to_vec())
}

/// 响应体读取阶段是否值得重试：超时、连接失败与「所有镜像均不可用」都重试。
///
/// `AllMirrorsFailed` 通常意味着这一轮所有镜像都遇到网络层问题（如瞬时 DNS 抖动），
/// 与单次超时同性质，值得整体再试一次。
///
/// HTTP 状态码错误（如 404/500）不在此处重试——它们已由镜像中间件按策略处理，
/// 且保持原样向上返回，便于调用方区分「不存在」与「网络抖动」。
fn is_body_retryable(err: &HttpError) -> bool {
    matches!(
        err,
        HttpError::Timeout
            | HttpError::Connect
            | HttpError::AllMirrorsFailed { .. }
    )
}

fn check_success_status(
    url: &str,
    status: reqwest::StatusCode,
) -> Result<(), HttpError> {
    if status.is_success() {
        Ok(())
    } else {
        Err(HttpError::Http {
            status: status.as_u16(),
            url: url.to_string(),
        })
    }
}

fn map_middleware_error(url: &str, err: MiddlewareError) -> HttpError {
    match err {
        MiddlewareError::Reqwest(err) => map_reqwest_error(url, err),
        MiddlewareError::Middleware(err) => map_mirror_retry_error(url, &err),
    }
}

fn map_mirror_retry_error(url: &str, err: &anyhow::Error) -> HttpError {
    if let Some(http_err) = err.downcast_ref::<HttpError>() {
        return http_err.clone();
    }

    if let Some(MirrorRetryError::AllMirrorsFailed { urls, last_status }) =
        err.downcast_ref()
    {
        if let Some(status) = last_status {
            return HttpError::Http {
                status: *status,
                url: urls.last().cloned().unwrap_or_else(|| url.to_string()),
            };
        }
        return HttpError::AllMirrorsFailed { urls: urls.clone() };
    }

    HttpError::Http {
        status: 0,
        url: url.to_string(),
    }
}

fn map_reqwest_error(url: &str, err: reqwest::Error) -> HttpError {
    if err.is_timeout() {
        HttpError::Timeout
    } else if err.is_connect() || err.is_body() || err.is_decode() {
        // 连接失败，或响应体读取/解码中途失败，都属于可重试的网络层错误。
        HttpError::Connect
    } else if let Some(status) = err.status() {
        HttpError::Http {
            status: status.as_u16(),
            url: url.to_string(),
        }
    } else {
        HttpError::Http {
            status: 0,
            url: url.to_string(),
        }
    }
}

/// 响应体读取的重试循环。
///
/// 放在 `impl` 之外：clippy 的 `excessive_nesting` 会把 `impl` 内 `async fn` 的
/// `for` + `if` 组合计为超过阈值，自由函数不受该限制影响。
async fn retry_body(
    client: &HttpClient,
    url: &str,
) -> Result<Vec<u8>, HttpError> {
    let mut last = HttpError::RetryExhausted {
        url: url.to_string(),
    };
    for attempt in 0..client.policy.max_attempts {
        let outcome = client.fetch_body_once(url).await;
        if outcome.is_ok() {
            return outcome;
        }
        last = outcome.err().unwrap_or_else(|| last.clone());
        if !client.should_retry_body(&last, attempt) {
            return Err(last);
        }
        client.backoff_before_retry(url, &last).await;
    }
    Err(last)
}

#[cfg(test)]
mod retry_error_tests {
    use super::*;

    #[test]
    fn test_network_errors_are_retryable() {
        assert!(is_body_retryable(&HttpError::Timeout));
        assert!(is_body_retryable(&HttpError::Connect));
        assert!(is_body_retryable(&HttpError::AllMirrorsFailed {
            urls: vec!["https://pypi.org".to_string()],
        }));
    }

    #[test]
    fn test_http_status_errors_are_not_retryable() {
        // 404/500 等状态码错误由镜像中间件处理，此处不应重试，
        // 以便调用方区分「包不存在」与「网络抖动」。
        for status in [400, 404, 429, 500, 503] {
            assert!(
                !is_body_retryable(&HttpError::Http {
                    status,
                    url: "https://pypi.org".to_string(),
                }),
                "status {status} should not be retried here"
            );
        }
    }
}
