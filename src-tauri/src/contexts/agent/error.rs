use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),

    #[error("db: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("http: {0}")]
    Http(String),

    #[error("image: {0}")]
    Image(#[from] image::ImageError),

    #[error("base64: {0}")]
    Base64(#[from] base64::DecodeError),

    #[error("json: {0}")]
    Json(#[from] serde_json::Error),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("invalid argument: {0}")]
    Invalid(String),

    #[error("upstream: {0}")]
    Upstream(String),

    #[error("config: {0}")]
    Config(String),

    #[error("generation cancelled")]
    Canceled,

    #[error("{0}")]
    Other(String),
}

impl From<reqwest::Error> for AppError {
    fn from(e: reqwest::Error) -> Self {
        AppError::Http(describe_reqwest_error(&e))
    }
}

impl From<AppError> for crate::kernel::DomainError {
    fn from(e: AppError) -> Self {
        let status = match &e {
            AppError::NotFound(_) => 404,
            AppError::Invalid(_) | AppError::Config(_) => 400,
            AppError::Canceled => 499,
            AppError::Upstream(_) | AppError::Http(_) => 502,
            _ => 500,
        };
        crate::kernel::DomainError::new(e.to_string(), status)
    }
}

impl Serialize for AppError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

pub type AppResult<T> = Result<T, AppError>;

pub fn describe_reqwest_error(e: &reqwest::Error) -> String {
    use std::error::Error as _;

    let mut parts: Vec<String> = vec![e.to_string()];
    let mut src = e.source();
    while let Some(cur) = src {
        let msg = cur.to_string();
        if !msg.trim().is_empty() && parts.last().map(|p| p != &msg).unwrap_or(true) {
            parts.push(msg);
        }
        src = cur.source();
    }

    let mut kinds: Vec<String> = Vec::new();
    if e.is_timeout() {
        kinds.push("timeout".into());
    }
    if e.is_connect() {
        kinds.push("connect".into());
    }
    if e.is_body() {
        kinds.push("body".into());
    }
    if e.is_decode() {
        kinds.push("decode".into());
    }
    if e.is_request() {
        kinds.push("request".into());
    }
    if e.is_redirect() {
        kinds.push("redirect".into());
    }
    if let Some(status) = e.status() {
        kinds.push(format!("status={}", status.as_u16()));
    }

    let detail = parts.join(": ");
    if kinds.is_empty() {
        detail
    } else {
        format!("{detail} [{}]", kinds.join(","))
    }
}

const ABRUPT_CLOSE_MARKERS: &[&str] = &[
    "close_notify",
    "unexpected end of file",
    "connection closed",
    "connection reset",
    "forcibly closed",
    "broken pipe",
    "early eof",
];

pub fn msg_indicates_abrupt_close(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    ABRUPT_CLOSE_MARKERS.iter().any(|marker| m.contains(marker))
}

pub fn reqwest_error_indicates_abrupt_close(err: &reqwest::Error) -> bool {
    msg_indicates_abrupt_close(&describe_reqwest_error(err))
}

const CONTEXT_OVERFLOW_MARKERS: &[&str] = &[
    "maximum context length",
    "context length exceeded",
    "context_length_exceeded",
    "reduce the length of the messages",
    "exceed context limit",
    "prompt is too long",
    "input is too long",
    "too many tokens",
];

pub fn msg_indicates_context_overflow(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    CONTEXT_OVERFLOW_MARKERS
        .iter()
        .any(|marker| m.contains(marker))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ContextOverflowReport {
    pub context_window: Option<i64>,
    pub requested_tokens: Option<i64>,
    pub message_tokens: Option<i64>,
}

const MARKER_SCAN_CHARS: usize = 48;

fn int_after(haystack: &str, marker: &str) -> Option<i64> {
    let start = haystack.find(marker)? + marker.len();
    let tail: String = haystack[start..].chars().take(MARKER_SCAN_CHARS).collect();
    let digits: String = tail
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn int_before(haystack: &str, marker: &str) -> Option<i64> {
    let end = haystack.find(marker)?;
    let head = &haystack[..end];
    let window: Vec<char> = head
        .chars()
        .rev()
        .take(MARKER_SCAN_CHARS)
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if window.is_empty() {
        return None;
    }
    let digits: String = window.into_iter().rev().collect();
    digits.parse().ok()
}

pub fn parse_context_overflow(msg: &str) -> Option<ContextOverflowReport> {
    if !msg_indicates_context_overflow(msg) {
        return None;
    }
    let m = msg.to_ascii_lowercase();
    let context_window = int_after(&m, "maximum context length is")
        .or_else(|| int_after(&m, "maximum context length of"))
        .or_else(|| int_after(&m, "context length is"))
        .or_else(|| int_after(&m, "maximum input length is"))
        .or_else(|| int_after(&m, "context limit is"))
        .filter(|w| *w > 0);
    Some(ContextOverflowReport {
        context_window,
        requested_tokens: int_after(&m, "you requested").filter(|t| *t > 0),
        message_tokens: int_before(&m, "in the messages").filter(|t| *t > 0),
    })
}

pub fn error_context_overflow_report(err: &AppError) -> Option<ContextOverflowReport> {
    if !matches!(
        err,
        AppError::Upstream(_) | AppError::Http(_) | AppError::Other(_)
    ) {
        return None;
    }
    parse_context_overflow(&err.to_string())
}

const RATE_LIMIT_MARKERS: &[&str] = &[
    "http 429",
    "status=429",
    "error 429",
    "too many requests",
    "resource exhausted",
    "resource_exhausted",
    "rate limit",
    "rate_limit",
];

pub fn msg_indicates_rate_limit(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    RATE_LIMIT_MARKERS.iter().any(|marker| m.contains(marker))
}

pub fn error_is_rate_limited(err: &AppError) -> bool {
    if !matches!(
        err,
        AppError::Upstream(_) | AppError::Http(_) | AppError::Other(_)
    ) {
        return false;
    }
    msg_indicates_rate_limit(&err.to_string())
}

const TRANSIENT_UPSTREAM_MARKERS: &[&str] = &[
    "malformed response",
    "malformed function call",
    "malformed_function_call",
    "please retry",
    "internal server error",
    "bad gateway",
    "gateway timeout",
    "service unavailable",
    "temporarily unavailable",
    "overloaded",
    "idle timeout",
];

pub fn msg_indicates_transient_upstream_error(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    TRANSIENT_UPSTREAM_MARKERS
        .iter()
        .any(|marker| m.contains(marker))
}

pub fn error_is_retryable_transient(err: &AppError) -> bool {
    if !matches!(
        err,
        AppError::Upstream(_) | AppError::Http(_) | AppError::Other(_)
    ) {
        return false;
    }
    msg_indicates_transient_upstream_error(&err.to_string())
}
