//! The HTTP side of the built-in AI: each provider's request, built from an
//! [`AiRequest`] as `docs/specs/ia-integrada.md` 3.3 sets it out, and its
//! answer read back. Building and reading are pure functions over JSON, so
//! they are tested without a network; [`run`] sends one request.
//!
//! The key travels only in a header, never in an address, and only over
//! https, or to a server on this computer. Nothing the provider says is
//! shown before it is cut short and the key is taken out of it.

use std::net::IpAddr;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{AiError, AiProvider, AiRequest, Completion};

/// The Anthropic API version the requests are written for.
pub const ANTHROPIC_VERSION: &str = "2026-10-21";
/// The beta that lets Anthropic answer with another model when the one asked
/// for declines.
pub const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
/// The Anthropic models that take `fallbacks` and `output_config`.
pub const FALLBACK_MODELS: [&str; 5] = [
    "claude-fable-5-2",
    "claude-fable-5-1",
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-sonnet-5-5",
];
/// The most tokens asked for in an answer, where the provider takes a limit.
pub const MAX_TOKENS: u32 = 4096;
/// How long one request may take, answer included.
pub const TIMEOUT: Duration = Duration::from_secs(120);
/// The most of an answer read.
pub const BODY_LIMIT: u64 = 1024 * 1024;
/// The most characters of the provider's own error message shown.
pub const MESSAGE_MAX: usize = 300;

/// Gemini's reasons for stopping that mean it declined.
const GEMINI_REFUSALS: [&str; 5] = [
    "SAFETY",
    "RECITATION",
    "BLOCKLIST",
    "PROHIBITED_CONTENT",
    "SPII",
];

/// Where Anthropic and Gemini answer. Tests point them at a server of
/// their own.
#[derive(Clone, Debug)]
pub struct Hosts {
    pub anthropic: String,
    pub gemini: String,
}

impl Default for Hosts {
    fn default() -> Self {
        Self {
            anthropic: "https://api.anthropic.com".to_owned(),
            gemini: "https://generativelanguage.googleapis.com".to_owned(),
        }
    }
}

/// One HTTP request, ready to send. Its `Debug` leaves the headers out, as
/// one of them holds the key.
pub struct HttpRequest {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Value,
}

impl std::fmt::Debug for HttpRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HttpRequest")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

/// Whether `model` may stand in Gemini's address: letters, digits, `.`, `-`
/// and `_` only.
pub fn gemini_model_valid(model: &str) -> bool {
    !model.is_empty()
        && model
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// The OpenAI-compatible address as requests use it, without a trailing
/// slash: https, or http to this computer, with no credentials, query or
/// fragment in it.
pub fn openai_base(address: &str) -> Result<String, AiError> {
    let address = address.trim().trim_end_matches('/');
    if address.contains(['?', '#', '@']) || address.chars().any(char::is_whitespace) {
        return Err(AiError::BadAddress);
    }
    let uri: http::Uri = address.parse().map_err(|_| AiError::BadAddress)?;
    let host = uri.host().ok_or(AiError::BadAddress)?;
    match uri.scheme_str() {
        Some("https") => {}
        Some("http") if loopback_host(host) => {}
        _ => return Err(AiError::BadAddress),
    }
    Ok(address.to_owned())
}

/// The scheme, host and port of an OpenAI-compatible address, lower case,
/// which a key is bound to: the same server whatever path it answers at.
/// `None` for an address [`openai_base`] refuses.
pub fn origin(address: &str) -> Option<String> {
    let uri: http::Uri = openai_base(address).ok()?.parse().ok()?;
    Some(format!(
        "{}://{}",
        uri.scheme_str()?,
        uri.authority()?.as_str().to_ascii_lowercase()
    ))
}

/// The host of an OpenAI-compatible address, for the window to name who
/// answers. `None` for an address [`openai_base`] refuses.
pub fn host(address: &str) -> Option<String> {
    let uri: http::Uri = openai_base(address).ok()?.parse().ok()?;
    Some(uri.host()?.to_ascii_lowercase())
}

/// Whether `host` is this computer: `localhost`, `127.0.0.0/8` or `::1`.
fn loopback_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// Whether `url` goes to this computer, which a request reaches directly,
/// never through the proxy.
pub fn is_loopback(url: &str) -> bool {
    url.parse::<http::Uri>()
        .ok()
        .and_then(|uri| uri.host().map(loopback_host))
        .unwrap_or(false)
}

/// Whether `key` can go in a header as it is: visible ASCII, no spaces.
fn key_valid(key: &str) -> bool {
    !key.is_empty() && key.chars().all(|c| c.is_ascii_graphic())
}

/// The request `request` makes of its provider, with `key`.
pub fn build(
    hosts: &Hosts,
    request: &AiRequest,
    key: Option<&str>,
) -> Result<HttpRequest, AiError> {
    let target = &request.target;
    let key = key.map(str::trim).filter(|key| !key.is_empty());
    if let Some(key) = key
        && !key_valid(key)
    {
        return Err(AiError::KeyRefused);
    }
    let json_type = ("content-type", "application/json".to_owned());
    match target.provider {
        AiProvider::Anthropic => {
            let key = key.ok_or(AiError::NoKey)?;
            let mut headers = vec![
                ("x-api-key", key.to_owned()),
                ("anthropic-version", ANTHROPIC_VERSION.to_owned()),
                json_type,
            ];
            let mut body = json!({
                "model": target.model,
                "max_tokens": MAX_TOKENS,
                "system": request.system,
                "messages": [{"role": "user", "content": request.user}],
            });
            if FALLBACK_MODELS.contains(&target.model.as_str()) {
                body["output_config"] = json!({"effort": "low"});
                body["fallbacks"] = json!("default");
                headers.push(("anthropic-beta", FALLBACK_BETA.to_owned()));
            }
            Ok(HttpRequest {
                url: format!("{}/v1/messages", hosts.anthropic),
                headers,
                body,
            })
        }
        AiProvider::OpenAi => {
            let base = openai_base(&target.base_url)?;
            let mut headers = vec![json_type];
            if let Some(key) = key {
                headers.push(("authorization", format!("Bearer {key}")));
            }
            Ok(HttpRequest {
                url: format!("{base}/chat/completions"),
                headers,
                body: json!({
                    "model": target.model,
                    "messages": [
                        {"role": "system", "content": request.system},
                        {"role": "user", "content": request.user},
                    ],
                }),
            })
        }
        AiProvider::Gemini => {
            let key = key.ok_or(AiError::NoKey)?;
            if !gemini_model_valid(&target.model) {
                return Err(AiError::BadModel);
            }
            Ok(HttpRequest {
                url: format!(
                    "{}/v1beta/models/{}:generateContent",
                    hosts.gemini, target.model
                ),
                headers: vec![("x-goog-api-key", key.to_owned()), json_type],
                body: json!({
                    "systemInstruction": {"parts": [{"text": request.system}]},
                    "contents": [{"role": "user", "parts": [{"text": request.user}]}],
                    "generationConfig": {"maxOutputTokens": MAX_TOKENS},
                }),
            })
        }
    }
}

/// The provider's own error message, cut short and without `key`.
fn provider_message(json: &Value, key: Option<&str>) -> Option<String> {
    let message = json["error"]["message"]
        .as_str()
        .or_else(|| json["error"].as_str())
        .map(str::trim)
        .filter(|message| !message.is_empty())?;
    let mut message = message.to_owned();
    if let Some(key) = key.filter(|key| !key.is_empty()) {
        message = message.replace(key, "…");
    }
    Some(clip(&message, MESSAGE_MAX))
}

/// `text` cut to `max` characters, ending in an ellipsis when cut.
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// The text of an answer from `provider` with HTTP `status`, and whether it
/// stopped at the most tokens allowed, or why there is none. `key` is taken
/// out of anything the provider says.
pub fn read(
    provider: AiProvider,
    status: u16,
    body: &[u8],
    key: Option<&str>,
) -> Result<Completion, AiError> {
    let json: Option<Value> = serde_json::from_slice(body).ok();
    if !(200..300).contains(&status) {
        let message = json.as_ref().and_then(|json| provider_message(json, key));
        return Err(match status {
            401 | 403 => AiError::KeyRefused,
            429 => AiError::RateLimited(message),
            _ => AiError::Provider { status, message },
        });
    }
    let json = json.ok_or(AiError::Unreadable)?;
    // Each provider names stopping at the most tokens allowed its own way.
    let (text, truncated): (String, bool) = match provider {
        AiProvider::Anthropic => {
            if json["type"] == "error" {
                return Err(AiError::Provider {
                    status,
                    message: provider_message(&json, key),
                });
            }
            if json["stop_reason"] == "refusal" {
                return Err(AiError::Refused);
            }
            let text = json["content"]
                .as_array()
                .ok_or(AiError::Unreadable)?
                .iter()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str())
                .collect();
            (text, json["stop_reason"] == "max_tokens")
        }
        AiProvider::OpenAi => {
            let choice = &json["choices"][0];
            if choice["finish_reason"] == "content_filter"
                || choice["message"]["refusal"]
                    .as_str()
                    .is_some_and(|refusal| !refusal.trim().is_empty())
            {
                return Err(AiError::Refused);
            }
            let text = match &choice["message"]["content"] {
                Value::String(text) => text.clone(),
                // Some servers answer in parts, as they take them.
                Value::Array(parts) => parts
                    .iter()
                    .filter_map(|part| part["text"].as_str())
                    .collect(),
                _ => return Err(AiError::Unreadable),
            };
            (text, choice["finish_reason"] == "length")
        }
        AiProvider::Gemini => {
            if !json["promptFeedback"]["blockReason"].is_null() {
                return Err(AiError::Refused);
            }
            let candidate = &json["candidates"][0];
            if candidate["finishReason"]
                .as_str()
                .is_some_and(|reason| GEMINI_REFUSALS.contains(&reason))
            {
                return Err(AiError::Refused);
            }
            let text = candidate["content"]["parts"]
                .as_array()
                .ok_or(AiError::Unreadable)?
                .iter()
                .filter_map(|part| part["text"].as_str())
                .collect();
            (text, candidate["finishReason"] == "MAX_TOKENS")
        }
    };
    let text = text.trim();
    if text.is_empty() {
        return Err(AiError::Unreadable);
    }
    Ok(Completion {
        text: text.to_owned(),
        truncated,
    })
}

/// What went wrong on the way, without anything of the request: ureq names
/// the failure, never a header.
fn network_error(error: ureq::Error) -> AiError {
    match error {
        ureq::Error::Timeout(_) => AiError::TimedOut,
        ureq::Error::BodyExceedsLimit(_) => AiError::Unreadable,
        ureq::Error::HostNotFound => AiError::Network("host not found".to_owned()),
        ureq::Error::ConnectionFailed => AiError::Network("connection failed".to_owned()),
        ureq::Error::Io(error) if error.kind() == std::io::ErrorKind::TimedOut => AiError::TimedOut,
        ureq::Error::Io(error) => AiError::Network(error.to_string()),
        ureq::Error::Tls(error) => AiError::Network(error.to_string()),
        ureq::Error::Rustls(error) => AiError::Network(error.to_string()),
        _ => AiError::Network("the request failed".to_owned()),
    }
}

/// An agent for a server on this computer: no proxy, from the settings or
/// the environment.
fn direct() -> ureq::Agent {
    ureq::Agent::config_builder().proxy(None).build().into()
}

/// Sends `request` with `key` and reads the answer by `deadline`: to this
/// computer directly, elsewhere through the proxy the person set. The time
/// the request had before (reading the keyring) counts, so the whole of it
/// stays within [`TIMEOUT`].
pub fn run(
    hosts: &Hosts,
    request: &AiRequest,
    key: Option<&str>,
    deadline: Instant,
) -> Result<Completion, AiError> {
    let http = build(hosts, request, key)?;
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(AiError::TimedOut);
    }
    let agent = if is_loopback(&http.url) {
        direct()
    } else {
        crate::proxy::agent()
    };
    let body = serde_json::to_vec(&http.body).map_err(|_| AiError::Unreadable)?;
    let started = Instant::now();
    let mut builder = agent
        .post(&http.url)
        .config()
        .timeout_global(Some(left))
        .http_status_as_error(false)
        // A redirect would carry the key's header somewhere not chosen.
        .max_redirects(0)
        .build();
    for (name, value) in &http.headers {
        builder = builder.header(*name, value);
    }
    let mut response = builder.send(&body[..]).map_err(network_error)?;
    let status = response.status().as_u16();
    let answer = response
        .body_mut()
        .with_config()
        .limit(BODY_LIMIT)
        .read_to_vec()
        .map_err(network_error);
    log::info!(
        "ai: {} {}: HTTP {status} in {} ms",
        request.target.provider.log_name(),
        request.task.log_name(),
        started.elapsed().as_millis()
    );
    let body = match answer {
        Ok(body) => body,
        // An error status says what went wrong without its body, which is
        // only the provider's word on it: too large or cut off, it is left
        // out rather than hiding a refused key or a limit reached.
        Err(_) if !(200..300).contains(&status) => Vec::new(),
        Err(error) => return Err(error),
    };
    read(request.target.provider, status, &body, key)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    use super::*;
    use crate::ai::{AiTask, KeyUse, Target};

    /// The text [`super::run`] answers with, given the whole [`TIMEOUT`].
    fn run(hosts: &Hosts, request: &AiRequest, key: Option<&str>) -> Result<String, AiError> {
        super::run(hosts, request, key, soon()).map(|answer| answer.text)
    }

    /// The deadline of a request starting now.
    fn soon() -> Instant {
        Instant::now() + TIMEOUT
    }

    /// What the test server received.
    #[derive(Debug)]
    struct Received {
        method: String,
        path: String,
        headers: Vec<(String, String)>,
        body: Value,
    }

    impl Received {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(known, _)| known.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str())
        }
    }

    /// A server on 127.0.0.1 that answers one request with `status` and
    /// `body`, and tells what it received.
    fn server(status: u16, body: &str) -> (String, mpsc::Receiver<Received>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (sender, receiver) = mpsc::channel();
        let body = body.to_owned();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut parts = line.split_whitespace();
            let method = parts.next().unwrap().to_owned();
            let path = parts.next().unwrap().to_owned();
            let mut headers = Vec::new();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let line = line.trim_end();
                if line.is_empty() {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse().unwrap();
                }
                headers.push((name.trim().to_owned(), value.trim().to_owned()));
            }
            let mut raw = vec![0; length];
            reader.read_exact(&mut raw).unwrap();
            let _ = sender.send(Received {
                method,
                path,
                headers,
                body: serde_json::from_slice(&raw).unwrap_or(Value::Null),
            });
            let reason = if status == 200 { "OK" } else { "Error" };
            let mut stream = stream;
            // A client that stops reading a body past its limit closes the
            // connection under the write.
            let _ = write!(
                stream,
                "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.flush();
        });
        (address, receiver)
    }

    fn request(provider: AiProvider, model: &str, base_url: &str) -> AiRequest {
        AiRequest {
            target: Target {
                provider,
                model: model.to_owned(),
                base_url: base_url.to_owned(),
                key: KeyUse::Send,
            },
            task: AiTask::Summarize,
            system: "the system".to_owned(),
            user: "the messages".to_owned(),
        }
    }

    fn hosts(address: &str) -> Hosts {
        Hosts {
            anthropic: address.to_owned(),
            gemini: address.to_owned(),
        }
    }

    #[test]
    fn anthropic_gets_the_messages_request_with_its_fallback() {
        let (address, received) = server(
            200,
            r#"{"type": "message", "stop_reason": "end_turn", "content": [
                {"type": "thinking", "thinking": "hidden"},
                {"type": "text", "text": "Ana asked "}, {"type": "text", "text": "about Friday."}]}"#,
        );
        let answer = run(
            &hosts(&address),
            &request(AiProvider::Anthropic, "claude-opus-5-5", ""),
            Some("sk-ant-test"),
        );
        assert_eq!(answer, Ok("Ana asked about Friday.".to_owned()));
        let got = received.recv().unwrap();
        assert_eq!(got.method, "POST");
        assert_eq!(got.path, "/v1/messages");
        assert_eq!(got.header("x-api-key"), Some("sk-ant-test"));
        assert_eq!(got.header("anthropic-version"), Some(ANTHROPIC_VERSION));
        assert_eq!(got.header("anthropic-beta"), Some(FALLBACK_BETA));
        assert_eq!(got.header("content-type"), Some("application/json"));
        assert_eq!(got.header("authorization"), None);
        assert_eq!(
            got.body,
            json!({
                "model": "claude-opus-5-5",
                "max_tokens": 4096,
                "system": "the system",
                "messages": [{"role": "user", "content": "the messages"}],
                "output_config": {"effort": "low"},
                "fallbacks": "default",
            })
        );
    }

    #[test]
    fn other_anthropic_models_get_no_fallback() {
        let http = build(
            &Hosts::default(),
            &request(AiProvider::Anthropic, "claude-haiku-4-5", ""),
            Some("sk-ant-test"),
        )
        .unwrap();
        assert_eq!(http.url, "https://api.anthropic.com/v1/messages");
        assert!(http.body.get("fallbacks").is_none());
        assert!(http.body.get("output_config").is_none());
        assert!(http.body.get("thinking").is_none());
        assert!(
            !http
                .headers
                .iter()
                .any(|(name, _)| *name == "anthropic-beta")
        );
    }

    #[test]
    fn anthropic_refusals_and_errors_are_told_apart() {
        let (address, _received) = server(200, r#"{"stop_reason": "refusal", "content": []}"#);
        let request = request(AiProvider::Anthropic, "claude-opus-5-5", "");
        assert_eq!(
            run(&hosts(&address), &request, Some("k")),
            Err(AiError::Refused)
        );
        let (address, _received) = server(
            401,
            r#"{"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}}"#,
        );
        assert_eq!(
            run(&hosts(&address), &request, Some("k")),
            Err(AiError::KeyRefused)
        );
        let (address, _received) = server(
            429,
            r#"{"type": "error", "error": {"type": "rate_limit_error", "message": "Slow down"}}"#,
        );
        assert_eq!(
            run(&hosts(&address), &request, Some("k")),
            Err(AiError::RateLimited(Some("Slow down".to_owned())))
        );
        let (address, _received) = server(200, "not json at all");
        assert_eq!(
            run(&hosts(&address), &request, Some("k")),
            Err(AiError::Unreadable)
        );
        assert_eq!(
            build(&Hosts::default(), &request, None).unwrap_err(),
            AiError::NoKey
        );
    }

    #[test]
    fn openai_compatible_servers_get_chat_completions() {
        let (address, received) = server(
            200,
            r#"{"choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": " Hello. "}}]}"#,
        );
        let base = format!("{address}/v1/");
        let answer = run(
            &Hosts::default(),
            &request(AiProvider::OpenAi, "llama3", &base),
            Some("sk-local"),
        );
        assert_eq!(answer, Ok("Hello.".to_owned()));
        let got = received.recv().unwrap();
        assert_eq!(got.method, "POST");
        assert_eq!(got.path, "/v1/chat/completions");
        assert_eq!(got.header("authorization"), Some("Bearer sk-local"));
        assert_eq!(got.header("content-type"), Some("application/json"));
        assert_eq!(
            got.body,
            json!({
                "model": "llama3",
                "messages": [
                    {"role": "system", "content": "the system"},
                    {"role": "user", "content": "the messages"},
                ],
            })
        );
        // A server on this computer may take no key at all.
        let (address, received) = server(200, r#"{"choices": [{"message": {"content": "Hi"}}]}"#);
        let answer = run(
            &Hosts::default(),
            &request(AiProvider::OpenAi, "llama3", &address),
            None,
        );
        assert_eq!(answer, Ok("Hi".to_owned()));
        assert_eq!(received.recv().unwrap().header("authorization"), None);
    }

    #[test]
    fn openai_compatible_filters_and_errors_are_told_apart() {
        let (address, _received) = server(
            200,
            r#"{"choices": [{"finish_reason": "content_filter", "message": {"content": ""}}]}"#,
        );
        let request = |base: &str| request(AiProvider::OpenAi, "m", base);
        assert_eq!(
            run(&Hosts::default(), &request(&address), None),
            Err(AiError::Refused)
        );
        let (address, _received) = server(
            404,
            r#"{"error": {"message": "The model `m` does not exist", "type": "invalid_request_error"}}"#,
        );
        assert_eq!(
            run(&Hosts::default(), &request(&address), None),
            Err(AiError::Provider {
                status: 404,
                message: Some("The model `m` does not exist".to_owned())
            })
        );
        let (address, _received) = server(403, "{}");
        assert_eq!(
            run(&Hosts::default(), &request(&address), Some("k")),
            Err(AiError::KeyRefused)
        );
        let (address, _received) = server(200, r#"{"choices": []}"#);
        assert_eq!(
            run(&Hosts::default(), &request(&address), None),
            Err(AiError::Unreadable)
        );
    }

    #[test]
    fn gemini_gets_generate_content_with_the_key_in_a_header() {
        let (address, received) = server(
            200,
            r#"{"candidates": [{"finishReason": "STOP", "content": {"role": "model", "parts": [
                {"text": "Two "}, {"text": "points."}]}}]}"#,
        );
        let answer = run(
            &hosts(&address),
            &request(AiProvider::Gemini, "gemini-test-1.0", ""),
            Some("g-key"),
        );
        assert_eq!(answer, Ok("Two points.".to_owned()));
        let got = received.recv().unwrap();
        assert_eq!(got.method, "POST");
        assert_eq!(got.path, "/v1beta/models/gemini-test-1.0:generateContent");
        assert!(!got.path.contains("g-key"), "never in the address");
        assert_eq!(got.header("x-goog-api-key"), Some("g-key"));
        assert_eq!(
            got.body,
            json!({
                "systemInstruction": {"parts": [{"text": "the system"}]},
                "contents": [{"role": "user", "parts": [{"text": "the messages"}]}],
                "generationConfig": {"maxOutputTokens": 4096},
            })
        );
    }

    #[test]
    fn gemini_blocks_and_errors_are_told_apart() {
        let request = request(AiProvider::Gemini, "gemini-test", "");
        for body in [
            r#"{"promptFeedback": {"blockReason": "SAFETY"}}"#,
            r#"{"candidates": [{"finishReason": "RECITATION", "content": {"parts": []}}]}"#,
            r#"{"candidates": [{"finishReason": "SPII"}]}"#,
        ] {
            let (address, _received) = server(200, body);
            assert_eq!(
                run(&hosts(&address), &request, Some("g")),
                Err(AiError::Refused),
                "{body}"
            );
        }
        let (address, _received) = server(
            400,
            r#"{"error": {"code": 400, "message": "API key not valid g-secret-key", "status": "INVALID_ARGUMENT"}}"#,
        );
        assert_eq!(
            run(&hosts(&address), &request, Some("g-secret-key")),
            Err(AiError::Provider {
                status: 400,
                message: Some("API key not valid …".to_owned())
            }),
            "the key never comes back in what is shown"
        );
        let mut bad = request.clone();
        bad.target.model = "../models/x".to_owned();
        assert_eq!(
            build(&Hosts::default(), &bad, Some("g")).unwrap_err(),
            AiError::BadModel
        );
    }

    /// An error status says what went wrong even when its body cannot be
    /// read: a limit reached is not an answer MultiZap could not read.
    #[test]
    fn an_error_status_with_a_body_too_large_is_told_by_its_status() {
        let huge = format!(
            r#"{{"error": {{"message": "{}"}}}}"#,
            "x".repeat(BODY_LIMIT as usize + 1)
        );
        let request = |base: &str| request(AiProvider::OpenAi, "m", base);
        for (status, expected) in [
            (429, AiError::RateLimited(None)),
            (401, AiError::KeyRefused),
            (403, AiError::KeyRefused),
            (
                503,
                AiError::Provider {
                    status: 503,
                    message: None,
                },
            ),
        ] {
            let (address, _received) = server(status, &huge);
            assert_eq!(
                run(&Hosts::default(), &request(&address), Some("k")),
                Err(expected),
                "{status}"
            );
        }
        // A success whose body is too large is still unreadable.
        let (address, _received) = server(200, &huge);
        assert_eq!(
            run(&Hosts::default(), &request(&address), Some("k")),
            Err(AiError::Unreadable)
        );
    }

    /// An answer that stopped at the most tokens allowed says so, whichever
    /// way its provider names it, and keeps its text.
    #[test]
    fn an_answer_stopped_at_the_token_limit_is_marked_truncated() {
        for (provider, whole, cut) in [
            (
                AiProvider::Anthropic,
                r#"{"stop_reason": "end_turn", "content": [{"type": "text", "text": "Done."}]}"#,
                r#"{"stop_reason": "max_tokens", "content": [{"type": "text", "text": "Done."}]}"#,
            ),
            (
                AiProvider::OpenAi,
                r#"{"choices": [{"finish_reason": "stop", "message": {"content": "Done."}}]}"#,
                r#"{"choices": [{"finish_reason": "length", "message": {"content": "Done."}}]}"#,
            ),
            (
                AiProvider::Gemini,
                r#"{"candidates": [{"finishReason": "STOP", "content": {"parts": [{"text": "Done."}]}}]}"#,
                r#"{"candidates": [{"finishReason": "MAX_TOKENS", "content": {"parts": [{"text": "Done."}]}}]}"#,
            ),
        ] {
            for (body, truncated) in [(whole, false), (cut, true)] {
                assert_eq!(
                    read(provider, 200, body.as_bytes(), None),
                    Ok(Completion {
                        text: "Done.".to_owned(),
                        truncated
                    }),
                    "{body}"
                );
            }
        }
        let (address, _received) = server(
            200,
            r#"{"stop_reason": "max_tokens", "content": [{"type": "text", "text": "Half"}]}"#,
        );
        assert_eq!(
            super::run(
                &hosts(&address),
                &request(AiProvider::Anthropic, "claude-opus-5-5", ""),
                Some("k"),
                soon()
            ),
            Ok(Completion {
                text: "Half".to_owned(),
                truncated: true
            })
        );
    }

    #[test]
    fn a_provider_s_message_is_cut_short() {
        let long = "x".repeat(1_000);
        let body = json!({"error": {"message": long}}).to_string();
        let Err(AiError::Provider { message, .. }) =
            read(AiProvider::OpenAi, 500, body.as_bytes(), None)
        else {
            panic!("an error");
        };
        assert_eq!(message.unwrap().chars().count(), MESSAGE_MAX);
    }

    #[test]
    fn addresses_must_be_https_or_this_computer() {
        for good in [
            "https://api.openai.com/v1",
            "https://openrouter.ai/api/v1/",
            "http://localhost:11434/v1",
            "http://127.0.0.1:1234/v1",
            "http://127.1.2.3/v1",
            "http://[::1]:8080/v1",
        ] {
            assert!(openai_base(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "api.openai.com/v1",
            "http://example.com/v1",
            "http://192.168.0.2:11434/v1",
            "ftp://localhost/v1",
            "https://user:pass@example.com/v1",
            "https://example.com/v1?key=1",
            "https://exa mple.com",
        ] {
            assert_eq!(openai_base(bad), Err(AiError::BadAddress), "{bad}");
        }
        // A key is bound to the server, whatever path it answers at.
        assert_eq!(
            origin("https://API.openai.com/v1/").as_deref(),
            Some("https://api.openai.com")
        );
        assert_eq!(
            origin("http://localhost:11434/v1").as_deref(),
            Some("http://localhost:11434")
        );
        assert_ne!(
            origin("http://localhost:11434/v1"),
            origin("http://localhost:1234/v1"),
            "another port is another server"
        );
        assert_eq!(origin("http://example.com/v1"), None);
        assert_eq!(
            host("https://openrouter.ai/api/v1").as_deref(),
            Some("openrouter.ai")
        );
        assert!(is_loopback("http://127.0.0.1:9/x"));
        assert!(is_loopback("http://[::1]:9/x"));
        assert!(!is_loopback("https://api.anthropic.com/v1/messages"));
    }

    #[test]
    fn a_key_that_cannot_be_a_header_is_refused_before_sending() {
        assert_eq!(
            build(
                &Hosts::default(),
                &request(AiProvider::Anthropic, "m", ""),
                Some("sk with space")
            )
            .unwrap_err(),
            AiError::KeyRefused
        );
        let shown = format!(
            "{:?}",
            build(
                &Hosts::default(),
                &request(AiProvider::Anthropic, "m", ""),
                Some("sk-shown-nowhere")
            )
            .unwrap()
        );
        assert!(!shown.contains("sk-shown-nowhere"), "{shown}");
    }

    /// The HTTP request has only what is left of the request's time: none
    /// left sends nothing, and a server that never answers is given up on
    /// at the deadline, not a whole [`TIMEOUT`] later.
    #[test]
    fn the_http_request_has_only_the_time_left() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let request = request(AiProvider::OpenAi, "m", &address);
        assert_eq!(
            super::run(&Hosts::default(), &request, None, Instant::now()),
            Err(AiError::TimedOut)
        );
        assert!(listener.accept().is_err(), "nothing was sent");
        // A server that takes the request and never answers.
        listener.set_nonblocking(false).unwrap();
        let held = std::thread::spawn(move || listener.accept().map(|(stream, _)| stream));
        let started = Instant::now();
        let result = super::run(
            &Hosts::default(),
            &request,
            None,
            started + Duration::from_millis(300),
        );
        assert_eq!(result, Err(AiError::TimedOut));
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
        drop(held);
    }

    #[test]
    fn nobody_listening_is_a_network_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let result = run(
            &Hosts::default(),
            &request(AiProvider::OpenAi, "m", &address),
            None,
        );
        assert!(matches!(result, Err(AiError::Network(_))), "{result:?}");
    }
}
