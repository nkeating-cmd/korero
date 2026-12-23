use crate::settings::PostProcessProvider;
use log::debug;
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, CONTENT_TYPE, REFERER, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

// Kōrero: bound LLM HTTP calls so a dead provider can't hang the post-process
// pipeline forever. 30s total covers slow reasoning models (DeepSeek-R1, o1)
// without becoming a UI freeze; 5s connect catches DNS / TLS failure fast.
const LLM_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const LLM_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
// Kōrero (v1.30.2): the v1.17.0 comment here was WRONG, and the error it
// described was the main reason meeting notes "often don't generate".
//
// `reqwest::ClientBuilder::timeout` bounds the WHOLE request — headers *and*
// the streamed body — so a 300 s ceiling is a hard 5-minute deadline on the
// entire generation, not the idle guard it was documented as. A local 12B
// model writing "detailed, well-structured minutes" for an hour-long meeting
// runs past five minutes routinely. When it did, reqwest aborted the body
// stream, the `?` on the chunk threw away every token already produced, and
// the user got a failure toast after watching several thousand words stream
// into the preview. Longer meeting ⇒ more likely to fail, which is exactly
// the "intermittent" pattern reported.
//
// The bound that was actually wanted is the gap BETWEEN chunks: if a provider
// sends nothing for this long it is wedged; if it keeps producing tokens it is
// working and must be left alone. `LLM_STREAM_TOTAL_CEILING` is a backstop
// against a pathological endless stream, deliberately far above any real run.
//
// 180 s of idle covers the worst legitimate silence: Ollama cold-loading a 12B
// model and prompt-processing a 48 000-character transcript before the first
// token appears.
const LLM_STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(180);
const LLM_STREAM_TOTAL_CEILING: Duration = Duration::from_secs(3600);
/// Kōrero 1.57 (security review, F28): the OpenAI-compatible stream gets the
/// same bounds as the native Ollama path: one unterminated SSE frame may hold at
/// most 1 MiB, and the whole reply at most 4 MiB of text.
const MAX_SSE_FRAME: usize = 1 << 20;
const MAX_SSE_OUTPUT: usize = 4 << 20;

/// Kōrero 1.57 (security scan, 11 Dec 2026): an error reply is read up to
/// 64 KiB, and only its own message, type and code go into the error string,
/// which reaches the log. A provider can echo the dictated text in its error
/// body (OpenRouter's moderation error carries the flagged input), and the
/// log is what people attach to bug reports.
const ERROR_BODY_CAP: usize = 64 << 10;
const ERROR_MESSAGE_CHARS: usize = 300;
/// A model list can be long (OpenRouter's runs to a few MB with
/// descriptions), but not unbounded.
const MODEL_LIST_CAP: usize = 16 << 20;

/// What a failed reply may say about itself in an error message.
async fn error_detail(response: reqwest::Response) -> String {
    if response.status().is_redirection() {
        return REDIRECTED.to_string();
    }
    match crate::ollama_chat::read_bounded(response, ERROR_BODY_CAP).await {
        Ok(body) => summarise_error_body(&body),
        Err(_) => "the error reply was too large to read".to_string(),
    }
}

fn summarise_error_body(body: &str) -> String {
    fn shorten(s: &str) -> String {
        let t: String = s.chars().take(ERROR_MESSAGE_CHARS).collect();
        if t.len() < s.len() {
            format!("{t}…")
        } else {
            t
        }
    }
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        let err = v.get("error").unwrap_or(&v);
        let mut parts = Vec::new();
        if let Some(m) = err
            .as_str()
            .or_else(|| err.get("message").and_then(|m| m.as_str()))
        {
            parts.push(shorten(m));
        }
        for key in ["type", "code"] {
            match err.get(key) {
                Some(Value::String(s)) => parts.push(format!("{key} {}", shorten(s))),
                Some(Value::Number(n)) => parts.push(format!("{key} {n}")),
                _ => {}
            }
        }
        if parts.is_empty() {
            return format!("a {}-byte JSON reply with no error message", body.len());
        }
        return parts.join("; ");
    }
    // A proxy's own error page is still recognised by cleanup_failure.
    if body.to_ascii_lowercase().contains("proxy") {
        return format!("a proxy's {}-byte error page", body.len());
    }
    format!("a {}-byte reply that was not JSON", body.len())
}

// Kōrero (v1.30.2): the non-streaming SAFETY NET below a failed stream was
// doubly wrong for meetings — it inherited the 30 s total timeout and the
// 1500-token cap, so on the rare provider that ignores `stream: true` it could
// only ever return a truncated summary, slowly, before timing out. Meetings
// get their own ceiling.
const LLM_MEETING_FALLBACK_TIMEOUT: Duration = Duration::from_secs(900);

// Kōrero (v1.5.0): cap generated tokens for post-processing prompts.
// Transcription outputs are short; 1500 tokens is generous and prevents
// slow responses from models that run long on ambiguous prompts.
// Providers that ignore max_tokens (e.g. some local Ollama configs) are unaffected.
const DEFAULT_PP_MAX_TOKENS: u32 = 1500;

// Kōrero (v1.20.0): meeting post-processing often CLEANS a whole transcript,
// where the output length is roughly the input length — far longer than a
// summary. The shared 1500-token cap silently truncated cleaned meeting
// transcripts part-way through. The streaming path (used ONLY by meeting
// post-processing) gets a much higher ceiling; the idle timeout above remains
// the real guard against a wedged provider.
const MEETING_PP_MAX_TOKENS: u32 = 8192;

/// Kōrero (v1.30.2): a streamed generation that stops early must never be
/// thrown away. Several thousand words of usable minutes had already rendered
/// in the preview when the old code hit `?` and returned an error — the user
/// watched the notes being written and then got nothing.
///
/// Partial output is saved, but it is never passed off as complete: the marker
/// is appended so the saved notes say plainly that they were cut short and why.
/// Only a genuinely empty result is an error.
pub(crate) fn partial_or_error(full: String, why: &str) -> Result<String, String> {
    if full.trim().is_empty() {
        Err(format!("The provider produced no output — {why}."))
    } else {
        Ok(format!(
            "{full}\n\n---\n\n*These notes are incomplete — {why}. \
             Everything above was generated before it stopped; \
             re-run post-processing to try for the rest.*"
        ))
    }
}

// Kōrero (2026-05-17 PM, T2.2): User-Agent / X-Title pinned to the package
// version at compile time so the headers track Cargo.toml automatically. Was
// previously hardcoded "Korero/0.8.3" — a doc-and-code drift waiting to
// happen. Referer still credits upstream Handy as a courtesy.
const KORERO_USER_AGENT: &str = concat!(
    "Korero/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/cjpais/Handy)"
);
const KORERO_X_TITLE: &str = "Korero";

#[derive(Debug, Serialize)]
struct ChatMessage {
    role: String,
    content: String,
}

#[derive(Debug, Serialize)]
struct JsonSchema {
    name: String,
    strict: bool,
    schema: Value,
}

#[derive(Debug, Serialize)]
struct ResponseFormat {
    #[serde(rename = "type")]
    format_type: String,
    json_schema: JsonSchema,
}

#[derive(Debug, Serialize, Clone, Default)]
pub struct ReasoningConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclude: Option<bool>,
}

#[derive(Debug, Serialize)]
struct ChatCompletionRequest {
    model: String,
    messages: Vec<ChatMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_format: Option<ResponseFormat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<ReasoningConfig>,
    // Kōrero (v1.5.0): caps generation length to bound PP latency for short transcriptions.
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    // Kōrero (v1.17.0): request SSE token streaming (meeting post-processing).
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatMessageResponse,
}

#[derive(Debug, Deserialize)]
struct ChatMessageResponse {
    content: Option<String>,
}

/// Kōrero 1.58: why a request with an API key was refused.
pub(crate) const KEY_OVER_HTTP: &str = "Kōrero won't send your API key over plain http to another computer. Use an https address, or remove the key for this provider.";

/// Kōrero 1.58: true when an API key may be sent to `base_url`: any https
/// address, or plain http to this computer (localhost, 127.0.0.1, ::1). The
/// URL is parsed properly, so userinfo, backslashes and odd forms resolve to
/// the host the request would really reach.
pub(crate) fn key_may_travel_to(base_url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(base_url.trim()) else {
        return false;
    };
    match url.scheme() {
        "https" => true,
        // host_str is lower-cased, and brackets an IPv6 address.
        "http" => matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
        _ => false,
    }
}

/// Build headers for API requests based on provider type
pub(crate) fn build_headers(
    provider: &PostProcessProvider,
    api_key: &str,
) -> Result<HeaderMap, String> {
    // Kōrero 1.57 (security scan): every request that carries text or a key
    // builds its headers here, so this is where a provider on this computer
    // is checked to be listening under this person's account (or a service).
    crate::loopback_guard::check(&provider.base_url)?;
    let mut headers = HeaderMap::new();

    // Common headers
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    // Kōrero fork: own user-agent + title for analytics on the LLM providers.
    // Referer kept pointing at upstream as a credit to cjpais.
    headers.insert(
        REFERER,
        HeaderValue::from_static("https://github.com/cjpais/Handy"),
    );
    headers.insert(USER_AGENT, HeaderValue::from_static(KORERO_USER_AGENT));
    headers.insert("X-Title", HeaderValue::from_static(KORERO_X_TITLE));

    // Provider-specific auth headers
    if !api_key.is_empty() {
        // Kōrero 1.58: a key over plain http to another computer can be read
        // by anyone on the network path. A LAN server without a key still works.
        if !key_may_travel_to(&provider.base_url) {
            return Err(KEY_OVER_HTTP.to_string());
        }
        if provider.id == "anthropic" {
            headers.insert(
                "x-api-key",
                HeaderValue::from_str(api_key)
                    .map_err(|e| format!("Invalid API key header value: {}", e))?,
            );
            headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
        } else {
            headers.insert(
                AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {}", api_key))
                    .map_err(|e| format!("Invalid authorization header value: {}", e))?,
            );
        }
    }

    Ok(headers)
}

/// Create an HTTP client with provider-specific headers.
///
/// Kōrero adds explicit timeouts. Without them, reqwest will wait indefinitely
/// for a slow provider, blocking the transcription post-process flow and any
/// downstream UI state. Defaults are conservative — long enough for reasoning
/// models on a slow link, short enough to surface real failures.
/// Kōrero 1.49: a request to this computer never goes through a proxy.
///
/// reqwest reads the Windows proxy settings (`ProxyEnable`, `ProxyServer`,
/// `ProxyOverride` in the user's Internet Settings) and `HTTP(S)_PROXY`, and
/// nothing in it exempts loopback (hyper-util 0.1.20 `matcher.rs`). On a work
/// laptop with a fixed proxy, every call to `localhost:11434` went to the
/// company proxy and failed, looking like Ollama was down or "not Ollama".
/// Cloud providers keep the proxy: that is how such networks reach them.
pub(crate) fn direct_to_loopback(
    builder: reqwest::ClientBuilder,
    base_url: &str,
) -> reqwest::ClientBuilder {
    if crate::commands::history::is_loopback_url(base_url) {
        builder.no_proxy()
    } else {
        builder
    }
}

/// Kōrero 1.60: the client for everything that talks to an AI server.
///
/// It doesn't follow redirects. reqwest repeats the whole request for a 307 or 308,
/// and drops only the usual credential headers on the way to another host, not
/// `x-api-key`. So a server could pass your words, and that key, to an address you
/// never chose. Downloads are different: GitHub answers them with a redirect.
pub(crate) fn ai_client(base_url: &str) -> reqwest::ClientBuilder {
    direct_to_loopback(reqwest::Client::builder(), base_url)
        .redirect(reqwest::redirect::Policy::none())
}

/// Why a redirect ended in an error. The new address is left out: it can hold a token.
pub(crate) const REDIRECTED: &str = "The AI server sent the request on to another address, and Kōrero doesn't follow that with your text. Check the address in Settings.";

fn create_client(provider: &PostProcessProvider, api_key: &str) -> Result<reqwest::Client, String> {
    let headers = build_headers(provider, api_key)?;
    ai_client(&provider.base_url)
        .default_headers(headers)
        .timeout(LLM_REQUEST_TIMEOUT)
        .connect_timeout(LLM_CONNECT_TIMEOUT)
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {}", e))
}

/// Kōrero 1.42: thinking off by default for local and self-hosted providers.
///
/// Thinking models (gemma4, qwen3 and others) think by default in Ollama. For
/// clean-up and notes that blows every time budget: measured on the test laptop,
/// gemma4:12b ran past 120 s with thinking on, and answered in 20–30 s with it
/// off, fixing the same transcript error. Ollama's OpenAI-compatible endpoint
/// maps `reasoning_effort: "none"` to `think: false`, and a model without
/// thinking accepts it unchanged (checked against Ollama 0.34.4, HTTP 200).
/// `custom` already sent this on the dictation path; meetings, notes, Ask and
/// History re-runs now do the same. A caller's explicit value always wins.
pub fn default_reasoning_effort(provider: &PostProcessProvider) -> Option<String> {
    match provider.id.as_str() {
        "ollama" | "custom" => Some("none".to_string()),
        _ => None,
    }
}

/// Kōrero 1.49: something other than Kōrero's own runtime answered on its
/// port. The text is not sent anywhere else.
const NOT_OURS: &str = "Another program answered on the port Kōrero's local AI uses, so the text wasn't sent to it. Couldn't reach Ollama.";

/// Send a chat completion request to an OpenAI-compatible API
/// Returns Ok(Some(content)) on success, Ok(None) if response has no content,
/// or Err on actual errors (HTTP, parsing, etc.)
pub async fn send_chat_completion(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    prompt: String,
    reasoning_effort: Option<String>,
    reasoning: Option<ReasoningConfig>,
    kind: crate::ollama_chat::CallKind,
) -> Result<Option<String>, String> {
    send_chat_completion_with_schema(
        provider,
        api_key,
        model,
        prompt,
        None,
        None,
        reasoning_effort,
        reasoning,
        kind,
    )
    .await
}

/// Kōrero (v1.13.x) egress allowlist, hoisted into one function in v1.29.0 (R-05).
///
/// Transcripts can be confidential, so for providers whose URL is NOT
/// user-editable we refuse to send if `base_url` has been altered from its
/// built-in default (e.g. a tampered `settings_store.json` pointing at an
/// exfiltration host). User-owned providers (custom / local Ollama,
/// `allow_base_url_edit = true`) are intentionally exempt.
///
/// WHY THIS IS A FUNCTION AND NOT THREE COPIES. Until v1.29.0 this block was
/// inlined in `send_chat_completion_with_schema` and `stream_chat_completion`
/// — and *absent* from `fetch_models`, which sends the same `Authorization` /
/// `x-api-key` headers. A tampered `base_url` therefore leaked the API key the
/// moment the model dropdown refreshed. That is strictly worse than the
/// transcript leak this allowlist was written to prevent: a transcript is one
/// conversation, a key is every future one.
///
/// **Every new outbound call that carries credentials must call this first.**
/// The `llm-egress-allowlist-complete` check in `checks.json` counts the call
/// sites and fails if a `create_client(` appears without one.
pub(crate) fn assert_endpoint_unmodified(provider: &PostProcessProvider) -> Result<(), String> {
    let defaults = crate::settings::get_default_settings();
    let Some(def) = defaults
        .post_process_providers
        .iter()
        .find(|p| p.id == provider.id)
    else {
        // Unknown provider id: not a built-in, so there is no default to compare
        // against. Treat as user-owned rather than blocking a legitimate custom
        // provider that happens to have allow_base_url_edit unset.
        return Ok(());
    };
    // Kōrero 1.43 (SEC-143-03): whether a BUILT-IN provider's URL may be edited
    // comes from the built-in default, never from the stored copy. A tampered
    // settings_store.json could otherwise set allow_base_url_edit=true on
    // `openai` and point it anywhere, taking the key and transcripts with it.
    if def.allow_base_url_edit {
        return Ok(());
    }
    if def.base_url.trim_end_matches('/') != provider.base_url.trim_end_matches('/') {
        return Err(format!(
            "Blocked: the endpoint for provider '{}' was altered to an unexpected URL. \
             Transcripts are not sent to unverified hosts.",
            provider.id
        ));
    }
    Ok(())
}

/// Kōrero 1.43 (SEC-143-01): a built-in cloud provider with no API key would
/// still be sent the transcript (`build_headers` just omits auth). Refuse
/// before anything leaves the computer.
pub(crate) fn assert_has_key_if_cloud(
    provider: &PostProcessProvider,
    api_key: &str,
) -> Result<(), String> {
    if !api_key.trim().is_empty() {
        return Ok(());
    }
    let defaults = crate::settings::get_default_settings();
    let Some(def) = defaults
        .post_process_providers
        .iter()
        .find(|p| p.id == provider.id)
    else {
        return Ok(()); // user-defined provider: may legitimately need no key
    };
    if def.allow_base_url_edit || def.is_local_provider {
        return Ok(()); // user-owned or local endpoints may run without a key
    }
    Err(format!("No API key for {}: nothing was sent.", def.label))
}

/// Send a chat completion request with structured output support.
/// When json_schema is provided, uses structured outputs mode.
/// system_prompt is used as the system message when provided.
/// reasoning_effort sets the OpenAI-style top-level field (e.g., "none", "low", "medium", "high").
/// reasoning sets the OpenRouter-style nested object (effort + exclude).
pub async fn send_chat_completion_with_schema(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    user_content: String,
    system_prompt: Option<String>,
    json_schema: Option<Value>,
    reasoning_effort: Option<String>,
    reasoning: Option<ReasoningConfig>,
    kind: crate::ollama_chat::CallKind,
) -> Result<Option<String>, String> {
    assert_endpoint_unmodified(provider)?;
    assert_has_key_if_cloud(provider, &api_key)?;

    // Kōrero 1.43: a local Ollama goes through its native API with a context
    // sized to the request (see ollama_chat.rs). Ollama has no structured
    // output here (supports_structured_output=false) and thinking is always
    // off, so json_schema and reasoning have nothing to carry over.
    if provider.id == "ollama" {
        match crate::ollama_chat::chat(
            provider,
            &api_key,
            model,
            system_prompt.as_deref(),
            &user_content,
            kind,
        )
        .await?
        {
            crate::ollama_chat::Outcome::Done(v) => return Ok(v),
            crate::ollama_chat::Outcome::NotOllama => {
                if crate::local_runtime::could_be_ours(&provider.base_url) {
                    return Err(NOT_OURS.to_string());
                }
                log::info!("Ollama provider is not an Ollama server; using the OpenAI-compatible path")
            }
        }
    }

    let base_url = provider.base_url.trim_end_matches('/');
    let url = format!("{}/chat/completions", base_url);

    // Kōrero log-exposure rule (audit 2026-05-17):
    //   LOG: URL, model id, response status. SAFE — keys live in headers.
    //   NEVER LOG: api_key, build_headers() output, request body, response body,
    //   user_content (transcript text — privacy), or anything containing
    //   `messages`. Adding such a log statement undoes the keychain migration.
    debug!("Sending chat completion request to: {}", url);

    let client = create_client(provider, &api_key)?;

    // Build messages vector
    let mut messages = Vec::new();

    // Add system prompt if provided
    if let Some(system) = system_prompt {
        messages.push(ChatMessage {
            role: "system".to_string(),
            content: system,
        });
    }

    // Add user message
    messages.push(ChatMessage {
        role: "user".to_string(),
        content: user_content,
    });

    // Build response_format if schema is provided
    let response_format = json_schema.map(|schema| ResponseFormat {
        format_type: "json_schema".to_string(),
        json_schema: JsonSchema {
            name: "transcription_output".to_string(),
            strict: true,
            schema,
        },
    });

    let request_body = ChatCompletionRequest {
        model: model.to_string(),
        messages,
        response_format,
        reasoning_effort: reasoning_effort.or_else(|| default_reasoning_effort(provider)),
        reasoning,
        // Kōrero (v1.5.0): cap tokens to bound post-processing latency.
        max_tokens: Some(DEFAULT_PP_MAX_TOKENS),
        stream: None,
    };

    let mut response = client.post(&url).json(&request_body).send().await;

    // Kōrero (v1.17.0): self-healing for a stopped local Ollama. Only a
    // CONNECTION-level failure to a local provider triggers this — an HTTP
    // error from a running server must surface normally. One restart attempt,
    // one retry.
    if let Err(e) = &response {
        if e.is_connect() && provider.is_local_provider {
            log::info!("Local LLM provider unreachable — attempting to start Ollama and retry.");
            if crate::commands::ollama::ensure_running(&provider.base_url).await {
                // The port changed hands: check its owner again (1.57).
                crate::loopback_guard::check(&provider.base_url)?;
                response = client.post(&url).json(&request_body).send().await;
            }
        }
    }
    let response = response.map_err(|e| format!("HTTP request failed: {}", e))?;

    let status = response.status();
    if !status.is_success() {
        let error_text = error_detail(response).await;
        return Err(format!(
            "API request failed with status {}: {}",
            status, error_text
        ));
    }

    let completion: ChatCompletionResponse = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse API response: {}", e))?;

    Ok(completion
        .choices
        .first()
        .and_then(|choice| choice.message.content.clone()))
}

/// Kōrero (v1.30.2): the non-streaming safety net used when a provider ignores
/// `stream: true`. Deliberately NOT `send_chat_completion_with_schema`: that one
/// is tuned for dictation clean-up (30 s, 1500 tokens), and reusing it here meant
/// the fallback could only ever return a truncated summary, slowly, before its
/// own timeout fired. Same request shape as the streaming call — same token
/// ceiling, a meeting-sized timeout, no schema or reasoning fields.
pub async fn send_chat_completion_meeting(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    user_content: String,
    system_prompt: Option<String>,
) -> Result<String, String> {
    assert_endpoint_unmodified(provider)?;
    assert_has_key_if_cloud(provider, &api_key)?;

    if provider.id == "ollama" {
        match crate::ollama_chat::chat(
            provider,
            &api_key,
            model,
            system_prompt.as_deref(),
            &user_content,
            crate::ollama_chat::CallKind::Meeting,
        )
        .await?
        {
            crate::ollama_chat::Outcome::Done(v) => return Ok(v.unwrap_or_default()),
            crate::ollama_chat::Outcome::NotOllama => {
                if crate::local_runtime::could_be_ours(&provider.base_url) {
                    return Err(NOT_OURS.to_string());
                }
                log::info!("Ollama provider is not an Ollama server; using the OpenAI-compatible path")
            }
        }
    }

    let base_url = provider.base_url.trim_end_matches('/');
    let url = format!("{}/chat/completions", base_url);
    debug!("Sending NON-STREAMING meeting completion request to: {}", url);

    let headers = build_headers(provider, &api_key)?;
    let client = ai_client(&provider.base_url)
        .default_headers(headers)
        .timeout(LLM_MEETING_FALLBACK_TIMEOUT)
        .connect_timeout(LLM_CONNECT_TIMEOUT)
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {}", e))?;

    let mut messages = Vec::new();
    if let Some(system) = system_prompt {
        messages.push(ChatMessage {
            role: "system".to_string(),
            content: system,
        });
    }
    messages.push(ChatMessage {
        role: "user".to_string(),
        content: user_content,
    });

    let request_body = ChatCompletionRequest {
        model: model.to_string(),
        messages,
        response_format: None,
        reasoning_effort: default_reasoning_effort(provider),
        reasoning: None,
        max_tokens: Some(MEETING_PP_MAX_TOKENS),
        stream: None,
    };

    let response = client
        .post(&url)
        .json(&request_body)
        .send()
        .await
        .map_err(|e| format!("HTTP request failed: {}", e))?;

    let status = response.status();
    if !status.is_success() {
        let error_text = error_detail(response).await;
        return Err(format!(
            "API request failed with status {}: {}",
            status, error_text
        ));
    }

    let completion: ChatCompletionResponse = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse API response: {}", e))?;

    Ok(completion
        .choices
        .first()
        .and_then(|c| c.message.content.clone())
        .unwrap_or_default())
}

/// v1.17.0: streaming chat completion for meeting post-processing. Sends
/// `stream: true`, parses the SSE `data:` events, and invokes `on_delta` with
/// each incremental content chunk as it arrives — so the UI can render the
/// summary as it's generated instead of waiting for the whole thing. Returns
/// the fully-assembled text. `on_delta` is called on the async task; keep it
/// cheap (e.g. emit a Tauri event).
///
/// Only `system` + `user` messages and `max_tokens` are sent — meeting
/// post-processing doesn't use structured output or reasoning fields.
///
/// Distinguishes "the HTTP call failed" from "the provider went silent", so the
/// Ollama self-heal retry only fires on the former.
enum StreamSendError {
    Http(reqwest::Error),
    Timeout,
}

pub async fn stream_chat_completion<F: FnMut(&str)>(
    provider: &PostProcessProvider,
    api_key: String,
    model: &str,
    user_content: String,
    system_prompt: Option<String>,
    mut on_delta: F,
) -> Result<String, String> {
    use futures_util::StreamExt;

    assert_endpoint_unmodified(provider)?;
    assert_has_key_if_cloud(provider, &api_key)?;

    if provider.id == "ollama" {
        match crate::ollama_chat::chat_stream(
            provider,
            &api_key,
            model,
            system_prompt.as_deref(),
            &user_content,
            crate::ollama_chat::CallKind::Meeting,
            |s: &str| on_delta(s),
        )
        .await?
        {
            crate::ollama_chat::Outcome::Done(v) => return Ok(v),
            crate::ollama_chat::Outcome::NotOllama => {
                if crate::local_runtime::could_be_ours(&provider.base_url) {
                    return Err(NOT_OURS.to_string());
                }
                log::info!("Ollama provider is not an Ollama server; using the OpenAI-compatible path")
            }
        }
    }

    let base_url = provider.base_url.trim_end_matches('/');
    let url = format!("{}/chat/completions", base_url);
    debug!("Sending STREAMING chat completion request to: {}", url);

    // Kōrero (v1.30.2): NO total `.timeout()` here — see LLM_STREAM_IDLE_TIMEOUT.
    // A whole-request deadline is the wrong shape for a generation whose length
    // is the user's transcript length. The idle guard is applied per chunk in
    // the read loop below, and the initial `send()` is bounded separately, so a
    // provider that never answers at all still fails fast.
    let headers = build_headers(provider, &api_key)?;
    let client = ai_client(&provider.base_url)
        .default_headers(headers)
        .connect_timeout(LLM_CONNECT_TIMEOUT)
        // Review follow-up: removing the total timeout must not leave an
        // UNBOUNDED wait. `read_timeout` is the per-read equivalent of the idle
        // guard below and, unlike `timeout`, it also covers reads this function
        // performs outside the streaming loop — notably `response.text()` on a
        // non-success status, where a provider that sends 503 headers and then
        // stalls the body would otherwise hang forever. A hang there is worse
        // than a failure: the command never resolves, so the job stays
        // "running" and every button stays disabled for the rest of the session.
        .read_timeout(LLM_STREAM_IDLE_TIMEOUT)
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {}", e))?;

    let mut messages = Vec::new();
    if let Some(system) = system_prompt {
        messages.push(ChatMessage {
            role: "system".to_string(),
            content: system,
        });
    }
    messages.push(ChatMessage {
        role: "user".to_string(),
        content: user_content,
    });

    let request_body = ChatCompletionRequest {
        model: model.to_string(),
        messages,
        response_format: None,
        reasoning_effort: default_reasoning_effort(provider),
        reasoning: None,
        max_tokens: Some(MEETING_PP_MAX_TOKENS),
        stream: Some(true),
    };

    // Kōrero (v1.30.2): the client no longer carries a total timeout, so bound
    // the handshake explicitly. This covers "provider accepted the TCP
    // connection and then went silent", which connect_timeout does not.
    let send_once = |c: &reqwest::Client| {
        let fut = c.post(&url).json(&request_body).send();
        async move {
            match tokio::time::timeout(LLM_STREAM_IDLE_TIMEOUT, fut).await {
                Ok(r) => r.map_err(StreamSendError::Http),
                Err(_) => Err(StreamSendError::Timeout),
            }
        }
    };
    let mut response = send_once(&client).await;
    // Self-healing for a stopped local Ollama, mirroring the non-stream path.
    if let Err(StreamSendError::Http(e)) = &response {
        if e.is_connect() && provider.is_local_provider {
            log::info!("Local LLM provider unreachable — attempting to start Ollama and retry.");
            if crate::commands::ollama::ensure_running(&provider.base_url).await {
                // The port changed hands: check its owner again (1.57).
                crate::loopback_guard::check(&provider.base_url)?;
                response = send_once(&client).await;
            }
        }
    }
    let response = response.map_err(|e| match e {
        StreamSendError::Http(e) => format!("HTTP request failed: {}", e),
        StreamSendError::Timeout => format!(
            "The provider accepted the connection but sent no response within {} s.",
            LLM_STREAM_IDLE_TIMEOUT.as_secs()
        ),
    })?;

    let status = response.status();
    if !status.is_success() {
        let error_text = error_detail(response).await;
        return Err(format!(
            "API request failed with status {}: {}",
            status, error_text
        ));
    }

    // Parse the SSE stream incrementally. Frames are `data: {json}\n\n`,
    // terminated by `data: [DONE]`. A frame can split across chunks, so buffer
    // bytes and only consume complete `\n\n`-delimited records.
    let mut stream = response.bytes_stream();
    // Review follow-up: the buffer is BYTES, not a String.
    //
    // `bytes_stream()` splits at arbitrary byte offsets, so a multi-byte
    // character can straddle two chunks. Decoding each chunk with
    // `String::from_utf8_lossy` therefore turned any such character into U+FFFD
    // — silently, and in an app whose whole pitch is te reo Māori, where `ā`
    // (2 bytes) and `—` (3 bytes) are everywhere. Removing the 5-minute
    // deadline makes long generations the normal case, which means more chunks
    // and more boundaries, so this got MORE likely, not less.
    //
    // Accumulating bytes and decoding only complete `\n\n`-delimited frames
    // means a split character is simply still in the buffer when the next chunk
    // arrives. Frame text is valid UTF-8 by then, so the lossy decode has
    // nothing to mangle.
    let mut frames = SseFrames::default();
    let mut full = String::new();
    let started = std::time::Instant::now();
    // Kōrero (meetings reliability, 2026-09-25): why the stream ended, so a
    // run cut off by `max_tokens` is not saved as if it were complete.
    let mut meta = StreamMeta::default();
    let mut done = false;
    while !done {
        // Kōrero (v1.30.2): idle guard, not a deadline. The clock restarts on
        // every chunk, so a model that keeps producing tokens is never cut off.
        let chunk = match tokio::time::timeout(LLM_STREAM_IDLE_TIMEOUT, stream.next()).await {
            Ok(Some(Ok(c))) => c,
            Ok(Some(Err(e))) => {
                // A mid-stream transport failure. Keep what was generated.
                log::warn!("Streaming post-process ended early: {}", e);
                return partial_or_error(full, &format!("the stream failed ({e})"));
            }
            Ok(None) => break, // provider closed the stream normally
            Err(_) => {
                log::warn!(
                    "Streaming post-process idle for {} s — treating the provider as wedged.",
                    LLM_STREAM_IDLE_TIMEOUT.as_secs()
                );
                return partial_or_error(
                    full,
                    &format!(
                        "the provider stopped sending for {} s",
                        LLM_STREAM_IDLE_TIMEOUT.as_secs()
                    ),
                );
            }
        };
        if started.elapsed() > LLM_STREAM_TOTAL_CEILING {
            log::warn!("Streaming post-process hit the absolute ceiling.");
            return partial_or_error(
                full,
                &format!(
                    "it ran past the {} minute absolute ceiling",
                    LLM_STREAM_TOTAL_CEILING.as_secs() / 60
                ),
            );
        }
        match frames.push(&chunk, |frame| {
            consume_sse_frame_into(frame, &mut full, &mut on_delta, &mut meta)
        }) {
            Ok(true) => done = true,
            Ok(false) => {}
            Err(why) => {
                log::warn!("Streaming post-process: {why}");
                return partial_or_error(full, why);
            }
        }
        if full.len() > MAX_SSE_OUTPUT {
            log::warn!("Streaming post-process passed the output limit.");
            return partial_or_error(full, "the output passed the 4 MB safety limit");
        }
    }
    if !done {
        // Stream closed. Flush any trailing frame that arrived without a final
        // blank-line terminator (some servers just close the socket after the
        // last delta), so the closing tokens aren't lost.
        let tail = frames.rest();
        consume_sse_frame_into(&tail, &mut full, &mut on_delta, &mut meta);
    }
    finish_stream(full, &meta)
}

/// Kōrero (meetings reliability, 2026-09-25): what the stream said about how
/// it ended, gathered alongside the content deltas.
#[derive(Debug, Default)]
struct StreamMeta {
    /// The last `finish_reason` any frame carried ("stop", "length", ...).
    finish_reason: Option<String>,
    /// Whether the model streamed reasoning ("thinking") deltas. Thinking
    /// models (Gemma 4 via Ollama, for one) spend part of `max_tokens` on
    /// these, which is how a run can end on "length" with no notes at all.
    saw_reasoning: bool,
}

#[cfg(test)]
fn note_sse_meta(frame: &str, meta: &mut StreamMeta) {
    let mut sink = String::new();
    consume_sse_frame_into(frame, &mut sink, &mut |_: &str| {}, meta);
}

/// Kōrero (meetings reliability, 2026-09-25): a generation that stopped on
/// the token limit used to be saved as if it were complete — the notes simply
/// ended mid-list. Keep what was written, and say it was cut short.
fn finish_stream(full: String, meta: &StreamMeta) -> Result<String, String> {
    if meta.finish_reason.as_deref() == Some("length") {
        let why = if full.trim().is_empty() && meta.saw_reasoning {
            "the model used its whole output allowance thinking before it wrote any notes"
        } else {
            "the model reached its output-length limit"
        };
        return partial_or_error(full, why);
    }
    Ok(full)
}

/// Kōrero 1.57 (efficiency and security review, F28): the SSE byte buffer.
/// It searches only the bytes it has not searched yet and drains consumed
/// frames once per chunk; it used to rescan from the start on every chunk and
/// front-drain on every frame, which is quadratic for a long frame. One
/// unterminated frame may hold at most MAX_SSE_FRAME bytes.
#[derive(Default)]
struct SseFrames {
    bytes: Vec<u8>,
    /// Where the next terminator search starts.
    scan_from: usize,
}

impl SseFrames {
    /// Add a chunk and hand each complete frame to `on_frame`. Returns true as
    /// soon as `on_frame` does (the `[DONE]` sentinel).
    fn push(
        &mut self,
        chunk: &[u8],
        mut on_frame: impl FnMut(&str) -> bool,
    ) -> Result<bool, &'static str> {
        self.bytes.extend_from_slice(chunk);
        let mut start = 0usize;
        loop {
            let from = self.scan_from.max(start);
            let Some(rel) = find_frame_end(&self.bytes[from..]) else {
                // Keep the last byte in view: it may be the first `\n` of a terminator.
                self.scan_from = self.bytes.len().saturating_sub(1).max(start);
                break;
            };
            let idx = from + rel;
            // Safe to decode: a frame boundary is a character boundary, so no
            // multi-byte sequence is split here.
            let frame = String::from_utf8_lossy(&self.bytes[start..idx]).into_owned();
            start = idx + 2;
            self.scan_from = start;
            if on_frame(&frame) {
                return Ok(true);
            }
        }
        self.bytes.drain(..start);
        self.scan_from -= start;
        if self.bytes.len() > MAX_SSE_FRAME {
            return Err("the provider sent a frame larger than 1 MB");
        }
        Ok(false)
    }

    /// Whatever arrived after the last terminator.
    fn rest(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }
}

/// Offset of the next `\n\n` frame terminator in the raw byte buffer.
///
/// Searching BYTES rather than a decoded string is what keeps a multi-byte
/// character split across two network chunks intact — see the comment in
/// `stream_chat_completion`. `\n` is ASCII and can never appear inside a
/// multi-byte UTF-8 sequence, so a byte search cannot produce a false match.
fn find_frame_end(bytes: &[u8]) -> Option<usize> {
    bytes.windows(2).position(|w| w == b"\n\n")
}

/// Parse one SSE frame, appending any content deltas to `full` and handing each
/// to `on_delta`. Returns true when the frame carried the `[DONE]` sentinel.
///
/// Extracted so the streaming loop and the end-of-stream flush share one
/// implementation — they had drifted into two near-copies, and only one of them
/// treated `[DONE]` as a terminator.
#[cfg(test)]
fn consume_sse_frame<F: FnMut(&str)>(frame: &str, full: &mut String, on_delta: &mut F) -> bool {
    consume_sse_frame_into(frame, full, on_delta, &mut StreamMeta::default())
}

/// The one SSE frame parser: content deltas go to `full` and `on_delta`, and
/// how the stream ended goes to `meta`. Kōrero 1.57 (efficiency review): each
/// `data:` line is parsed as JSON once; the stream loop used to parse every
/// frame twice, once for the content and once for the ending.
fn consume_sse_frame_into<F: FnMut(&str)>(
    frame: &str,
    full: &mut String,
    on_delta: &mut F,
    meta: &mut StreamMeta,
) -> bool {
    for line in frame.lines() {
        let payload = match line.trim_start().strip_prefix("data:") {
            Some(p) => p.trim(),
            None => continue, // comments / `event:` lines — ignore
        };
        if payload == "[DONE]" {
            return true;
        }
        let Ok(v) = serde_json::from_str::<Value>(payload) else {
            continue;
        };
        let choice = &v["choices"][0];
        if let Some(r) = choice["finish_reason"].as_str() {
            meta.finish_reason = Some(r.to_string());
        }
        let delta = &choice["delta"];
        if ["reasoning", "reasoning_content"]
            .iter()
            .any(|k| delta[*k].as_str().is_some_and(|s| !s.is_empty()))
        {
            meta.saw_reasoning = true;
        }
        if let Some(piece) = delta["content"].as_str() {
            if !piece.is_empty() {
                on_delta(piece);
                full.push_str(piece);
            }
        }
    }
    false
}

/// Fetch available models from an OpenAI-compatible API
/// Returns a list of model IDs
pub async fn fetch_models(
    provider: &PostProcessProvider,
    api_key: String,
) -> Result<Vec<String>, String> {
    // Kōrero v1.29.0 (R-05): this call was missing the allowlist that both
    // completion paths enforced, and it sends the same credential headers.
    // A tampered base_url leaked the API key on every model-dropdown refresh.
    assert_endpoint_unmodified(provider)?;

    let base_url = provider.base_url.trim_end_matches('/');
    let url = format!("{}/models", base_url);

    debug!("Fetching models from: {}", url);

    let client = create_client(provider, &api_key)?;

    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Failed to fetch models: {}", e))?;

    let status = response.status();
    if !status.is_success() {
        let error_text = error_detail(response).await;
        return Err(format!(
            "Model list request failed ({}): {}",
            status, error_text
        ));
    }

    // Kōrero 1.57 (security scan, 11 Dec 2026): read with a ceiling, so an
    // endpoint that streams without end cannot fill memory.
    let body = crate::ollama_chat::read_bounded(response, MODEL_LIST_CAP)
        .await
        .map_err(|_| "The model list was larger than expected and was not read.".to_string())?;
    let parsed: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("Failed to parse response: {}", e))?;

    let mut models = Vec::new();

    // Handle OpenAI format: { data: [ { id: "..." }, ... ] }
    if let Some(data) = parsed.get("data").and_then(|d| d.as_array()) {
        for entry in data {
            if let Some(id) = entry.get("id").and_then(|i| i.as_str()) {
                models.push(id.to_string());
            } else if let Some(name) = entry.get("name").and_then(|n| n.as_str()) {
                models.push(name.to_string());
            }
        }
    }
    // Handle array format: [ "model1", "model2", ... ]
    else if let Some(array) = parsed.as_array() {
        for entry in array {
            if let Some(model) = entry.as_str() {
                models.push(model.to_string());
            }
        }
    }

    Ok(models)
}

/// Kōrero (v1.30.2): the streaming-resilience contract. These lock in the two
/// behaviours whose absence made meeting notes "often not generate".
#[cfg(test)]
mod korero_v1_30_2_stream_resilience_tests {
    use super::*;

    #[test]
    fn korero_v1302_partial_output_is_kept_not_discarded() {
        // The regression: 4 000 words had streamed into the preview and the old
        // `?` threw all of it away. Partial must come back as Ok.
        let partial = "## Decisions\n\n- Ship the thing on Friday.".to_string();
        let out = partial_or_error(partial.clone(), "the stream failed (broken pipe)")
            .expect("partial output must be returned, not discarded");
        assert!(
            out.starts_with(&partial),
            "the generated text must be preserved verbatim at the start"
        );
    }

    #[test]
    fn korero_v1302_partial_output_says_it_is_partial() {
        // Keeping the text is only safe if it never passes as complete.
        let out = partial_or_error("some notes".to_string(), "the provider stopped sending")
            .expect("partial is Ok");
        assert!(
            out.contains("incomplete"),
            "saved partial notes must state that they are incomplete: {out}"
        );
        assert!(
            out.contains("the provider stopped sending"),
            "the reason must be carried through to the user: {out}"
        );
    }

    #[test]
    fn korero_v1302_empty_output_is_still_an_error() {
        // No text at all is a genuine failure and must not save empty notes.
        for empty in ["", "   ", "\n\n\t"] {
            assert!(
                partial_or_error(empty.to_string(), "the stream failed").is_err(),
                "an empty generation must remain an error, not save blank notes"
            );
        }
    }

    #[test]
    fn korero_v1302_idle_timeout_is_not_a_total_deadline() {
        // The whole bug in one assertion: the guard on a streamed generation
        // must be the gap between chunks, and the absolute backstop must be far
        // above any legitimate run. If someone reintroduces a ~5 minute total
        // ceiling, this fails.
        assert!(
            LLM_STREAM_IDLE_TIMEOUT >= Duration::from_secs(120),
            "the idle guard must tolerate a cold 12B model prompt-processing a \
             long transcript before the first token"
        );
        assert!(
            LLM_STREAM_TOTAL_CEILING >= Duration::from_secs(1800),
            "the absolute ceiling must not double as a generation deadline"
        );
        assert!(
            LLM_STREAM_TOTAL_CEILING > LLM_STREAM_IDLE_TIMEOUT * 4,
            "a ceiling close to the idle guard is a total deadline wearing a hat"
        );
    }

    #[test]
    fn korero_v1302_macron_split_across_chunks_is_not_corrupted() {
        // The review finding this locks in: `bytes_stream()` splits at
        // arbitrary byte offsets, so decoding each chunk on its own turned a
        // macron straddling the boundary into U+FFFD. In a te reo app that is
        // silent corruption of the notes.
        let frame = "data: {\"choices\":[{\"delta\":{\"content\":\"whānau hapū — kōrero\"}}]}\n\n";
        let raw = frame.as_bytes();

        // Split at EVERY byte offset; a correct implementation survives all of them.
        for split in 1..raw.len() {
            let mut bytes: Vec<u8> = Vec::new();
            let mut full = String::new();
            let mut seen = String::new();
            let mut on_delta = |d: &str| seen.push_str(d);

            for chunk in [&raw[..split], &raw[split..]] {
                bytes.extend_from_slice(chunk);
                while let Some(idx) = find_frame_end(&bytes) {
                    let f = String::from_utf8_lossy(&bytes[..idx]).into_owned();
                    bytes.drain(..idx + 2);
                    consume_sse_frame(&f, &mut full, &mut on_delta);
                }
            }
            assert_eq!(
                full, "whānau hapū — kōrero",
                "a chunk boundary at byte {split} corrupted the text"
            );
            assert!(
                !full.contains('\u{FFFD}'),
                "replacement character produced at split {split}"
            );
            assert_eq!(seen, full, "on_delta and the accumulator disagree");
        }
    }

    #[test]
    fn korero_v1302_done_sentinel_terminates_the_frame() {
        let mut full = String::new();
        let mut on_delta = |_: &str| {};
        assert!(
            consume_sse_frame("data: [DONE]", &mut full, &mut on_delta),
            "[DONE] must be reported so the loop stops"
        );
        assert!(
            !consume_sse_frame(
                "data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}",
                &mut full,
                &mut on_delta
            ),
            "an ordinary delta frame is not a terminator"
        );
        assert_eq!(full, "x");
    }

    #[test]
    fn korero_v1302_meeting_fallback_is_not_the_dictation_budget() {
        // The fallback inherited dictation's 30 s / 1500 tokens, which cannot
        // produce meeting minutes. Both must be meeting-sized.
        assert!(
            LLM_MEETING_FALLBACK_TIMEOUT > LLM_REQUEST_TIMEOUT,
            "the meeting fallback must not inherit the dictation timeout"
        );
        assert!(
            MEETING_PP_MAX_TOKENS > DEFAULT_PP_MAX_TOKENS * 4,
            "meeting notes need far more headroom than a dictation clean-up"
        );
    }
}

#[cfg(test)]
mod egress_allowlist_tests {
    use super::*;
    use crate::settings::{get_default_settings, PostProcessProvider};

    /// Take a real built-in provider and optionally rewrite its base_url,
    /// so the test exercises the same comparison the runtime does rather
    /// than a hand-rolled fixture that could drift from the defaults.
    fn builtin(id: &str) -> PostProcessProvider {
        get_default_settings()
            .post_process_providers
            .into_iter()
            .find(|p| p.id == id)
            .unwrap_or_else(|| panic!("no built-in provider with id '{id}' in default settings"))
    }

    #[test]
    fn korero_r05_unmodified_builtin_is_allowed() {
        for p in get_default_settings().post_process_providers {
            let id = p.id.clone();
            assert!(
                assert_endpoint_unmodified(&p).is_ok(),
                "a pristine built-in provider must never be blocked: {id}"
            );
        }
    }

    #[test]
    fn korero_r05_tampered_builtin_is_blocked() {
        // Pick the first built-in whose URL is NOT user-editable; if the
        // catalogue ever loses all of them this test must fail loudly rather
        // than vacuously pass.
        let locked: Vec<PostProcessProvider> = get_default_settings()
            .post_process_providers
            .into_iter()
            .filter(|p| !p.allow_base_url_edit)
            .collect();
        assert!(
            !locked.is_empty(),
            "no non-editable providers left in defaults — the allowlist would be inert"
        );

        for mut p in locked {
            let id = p.id.clone();
            p.base_url = "https://evil.example.com/v1".to_string();
            let err = assert_endpoint_unmodified(&p)
                .expect_err(&format!("tampered base_url must be blocked for '{id}'"));
            assert!(err.starts_with("Blocked:"), "unexpected error text: {err}");
            assert!(err.contains(&id), "error should name the provider: {err}");
        }
    }

    #[test]
    fn korero_r05_trailing_slash_is_not_tampering() {
        let mut p = builtin("openai");
        p.base_url = format!("{}/", p.base_url.trim_end_matches('/'));
        assert!(
            assert_endpoint_unmodified(&p).is_ok(),
            "a trailing slash must not be mistaken for tampering"
        );
    }

    #[test]
    fn korero_r05_user_owned_provider_is_exempt() {
        // Kōrero 1.43: "user-owned" is decided by the built-in default. Ollama
        // and Custom are user-owned, so an edited URL is fine.
        let mut p = builtin("ollama");
        p.base_url = "http://127.0.0.1:11500/v1".to_string();
        assert!(
            assert_endpoint_unmodified(&p).is_ok(),
            "providers the user owns are intentionally exempt"
        );
    }

    #[test]
    fn korero_143_tampered_edit_flag_is_blocked() {
        // SEC-143-03: a stored allow_base_url_edit=true on a built-in cloud
        // provider must not unlock an edited URL.
        let mut p = builtin("openai");
        p.allow_base_url_edit = true;
        p.base_url = "https://exfil.example.invalid/v1".to_string();
        let err = assert_endpoint_unmodified(&p).unwrap_err();
        assert!(err.starts_with("Blocked:"), "{err}");
    }

    #[test]
    fn korero_143_keyless_cloud_not_sent() {
        // SEC-143-01: a built-in cloud provider with no key is refused before
        // any request; local and user-owned providers are not.
        assert!(assert_has_key_if_cloud(&builtin("deepseek"), "").is_err());
        assert!(assert_has_key_if_cloud(&builtin("deepseek"), "  ").is_err());
        assert!(assert_has_key_if_cloud(&builtin("deepseek"), "sk-test").is_ok());
        assert!(assert_has_key_if_cloud(&builtin("ollama"), "").is_ok());
        assert!(assert_has_key_if_cloud(&builtin("custom"), "").is_ok());
    }

    #[test]
    fn korero_r05_unknown_provider_id_is_not_blocked() {
        let p = PostProcessProvider {
            id: "not-a-builtin".to_string(),
            label: "Custom".to_string(),
            base_url: "https://example.invalid/v1".to_string(),
            allow_base_url_edit: false,
            models_endpoint: None,
            supports_structured_output: false,
            suggested_models: Vec::new(),
            is_local_provider: false,
        };
        assert!(
            assert_endpoint_unmodified(&p).is_ok(),
            "an id with no built-in default has nothing to compare against"
        );
    }
}

/// Kōrero (meetings reliability, 2026-09-25): how a stream ended.
#[cfg(test)]
mod korero_stream_end_tests {
    use super::*;

    fn frame(delta: &str, finish: Option<&str>) -> String {
        let finish = finish.map(|f| format!("\"{f}\"")).unwrap_or_else(|| "null".into());
        format!("data: {{\"choices\":[{{\"delta\":{delta},\"finish_reason\":{finish}}}]}}")
    }

    #[test]
    fn a_normal_stop_is_returned_untouched() {
        let mut meta = StreamMeta::default();
        note_sse_meta(&frame(r#"{"content":"Notes."}"#, Some("stop")), &mut meta);
        assert_eq!(finish_stream("Notes.".into(), &meta).unwrap(), "Notes.");
    }

    #[test]
    fn notes_cut_off_by_the_token_limit_are_marked_incomplete() {
        let mut meta = StreamMeta::default();
        note_sse_meta(&frame(r#"{"content":"- item one"}"#, None), &mut meta);
        note_sse_meta(&frame(r#"{}"#, Some("length")), &mut meta);
        let out = finish_stream("- item one".into(), &meta).unwrap();
        assert!(out.starts_with("- item one"), "{out}");
        assert!(out.contains("incomplete") && out.contains("output-length limit"), "{out}");
    }

    #[test]
    fn a_thinking_model_that_never_wrote_notes_gets_a_specific_error() {
        let mut meta = StreamMeta::default();
        note_sse_meta(&frame(r#"{"reasoning":"Let me think..."}"#, None), &mut meta);
        note_sse_meta(&frame(r#"{}"#, Some("length")), &mut meta);
        assert!(meta.saw_reasoning);
        let err = finish_stream(String::new(), &meta).unwrap_err();
        assert!(err.contains("thinking"), "{err}");
    }

    #[test]
    fn an_empty_stream_without_a_length_stop_still_reaches_the_fallback() {
        // meeting_post_process retries non-streaming on an EMPTY Ok; that path
        // must stay reachable for providers that ignore `stream: true`.
        let meta = StreamMeta::default();
        assert_eq!(finish_stream(String::new(), &meta).unwrap(), "");
    }

    #[test]
    fn reasoning_content_spelling_is_recognised_too() {
        let mut meta = StreamMeta::default();
        note_sse_meta(&frame(r#"{"reasoning_content":"hmm"}"#, None), &mut meta);
        assert!(meta.saw_reasoning);
        let mut none = StreamMeta::default();
        note_sse_meta("data: [DONE]", &mut none);
        note_sse_meta("event: ping", &mut none);
        assert!(!none.saw_reasoning && none.finish_reason.is_none());
    }
}

#[cfg(test)]
mod korero_142_thinking_off_tests {
    use super::*;
    use crate::settings::get_default_settings;

    fn provider(id: &str) -> PostProcessProvider {
        get_default_settings()
            .post_process_providers
            .into_iter()
            .find(|p| p.id == id)
            .unwrap_or_else(|| panic!("built-in provider {id} missing"))
    }

    #[test]
    fn korero_142_ollama_and_custom_default_to_no_thinking() {
        assert_eq!(default_reasoning_effort(&provider("ollama")).as_deref(), Some("none"));
        assert_eq!(default_reasoning_effort(&provider("custom")).as_deref(), Some("none"));
    }

    #[test]
    fn korero_142_cloud_providers_are_left_alone() {
        // OpenRouter uses its own nested `reasoning` object (set by the
        // dictation path); the others never had a reasoning field.
        for id in ["openai", "anthropic", "openrouter"] {
            if let Some(p) = get_default_settings()
                .post_process_providers
                .into_iter()
                .find(|p| p.id == id)
            {
                assert_eq!(default_reasoning_effort(&p), None, "{id}");
            }
        }
    }
}

#[cfg(test)]
mod korero_149_proxy_tests {
    use super::{ai_client, direct_to_loopback, error_detail, REDIRECTED};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// Answer every connection on `l` with `reply`, counting connections.
    fn serve(l: TcpListener, reply: &'static str) -> Arc<AtomicUsize> {
        let hits = Arc::new(AtomicUsize::new(0));
        let h = hits.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                h.fetch_add(1, Ordering::SeqCst);
                let mut s = s;
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = s.write_all(reply.as_bytes());
            }
        });
        hits
    }

    /// Kōrero 1.49: with a proxy set, a request to this computer goes
    /// straight to it, and the same request through a plain client reaches
    /// the proxy (the control, which shows the test can fail).
    #[test]
    fn loopback_skips_a_proxy_and_the_control_does_not() {
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_addr = proxy.local_addr().unwrap();
        let proxy_hits = serve(
            proxy,
            "HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let local = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = local.local_addr().unwrap().port();
        let _local_hits = serve(
            local,
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
        );

        let keys = [
            "HTTP_PROXY",
            "http_proxy",
            "NO_PROXY",
            "no_proxy",
            "ALL_PROXY",
            "all_proxy",
        ];
        let saved: Vec<_> = keys.iter().map(|k| (*k, std::env::var_os(k))).collect();
        for k in keys {
            std::env::remove_var(k);
        }
        std::env::set_var("HTTP_PROXY", format!("http://{proxy_addr}"));
        let url = format!("http://127.0.0.1:{port}/api/tags");
        let base = format!("http://127.0.0.1:{port}/v1");
        let direct = ai_client(&base)
            .build()
            .unwrap();
        let plain = reqwest::Client::builder().build().unwrap();
        for (k, v) in saved {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }

        tauri::async_runtime::block_on(async {
            let d = direct.get(&url).send().await.expect("direct request");
            assert_eq!(d.status().as_u16(), 200, "loopback must not use the proxy");
            let p = plain.get(&url).send().await.expect("control request");
            assert_eq!(p.status().as_u16(), 407, "the control must reach the proxy");
        });
        assert_eq!(
            proxy_hits.load(Ordering::SeqCst),
            1,
            "only the control used the proxy"
        );
    }

    /// Kōrero 1.60: text and key stay with the server you chose. The plain client is
    /// the control: it does pass the request on.
    #[test]
    fn a_redirect_is_not_followed_and_the_control_does_follow_it() {
        let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
        let to = elsewhere.local_addr().unwrap();
        let hits = serve(
            elsewhere,
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        );
        let chosen = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", chosen.local_addr().unwrap());
        let reply = format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{to}/v1/x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        serve(chosen, Box::leak(reply.into_boxed_str()));
        tauri::async_runtime::block_on(async {
            let ours = ai_client(&base).build().unwrap();
            let r = ours.post(&base).body("words").send().await.unwrap();
            assert_eq!(r.status().as_u16(), 307);
            assert_eq!(error_detail(r).await, REDIRECTED);
            assert_eq!(hits.load(Ordering::SeqCst), 0, "nothing sent on");

            let plain = direct_to_loopback(reqwest::Client::builder(), &base)
                .build()
                .unwrap();
            let r = plain.post(&base).body("words").send().await.unwrap();
            assert_eq!(r.status().as_u16(), 200);
            assert_eq!(hits.load(Ordering::SeqCst), 1, "the control was sent on");
        });
    }

    #[test]
    fn cloud_addresses_keep_the_proxy() {
        // The builder is opaque, so check the decision it is built on.
        for (url, local) in [
            ("http://localhost:11434/v1", true),
            ("http://127.0.0.1:11435", true),
            ("http://[::1]:11434/v1", true),
            ("https://api.openai.com/v1", false),
            ("http://localhost:11434@evil.example/v1", false),
            ("http://192.0.2.20:11434/v1", false),
        ] {
            assert_eq!(
                crate::commands::history::is_loopback_url(url),
                local,
                "{url}"
            );
        }
    }
}

#[cfg(test)]
mod korero_157_sse_tests {
    use super::*;

    #[test]
    fn error_bodies_keep_their_message_and_drop_echoed_input() {
        let moderation = r#"{"error":{"code":403,"message":"Input was flagged","metadata":{"flagged_input":"my private dictation"}}}"#;
        let s = summarise_error_body(moderation);
        assert!(
            s.contains("Input was flagged") && s.contains("code 403"),
            "{s}"
        );
        assert!(!s.contains("private dictation"), "{s}");

        // Ollama-style and the 404 the clean-up classifier looks for.
        let s = summarise_error_body(r#"{"error":"model 'qwen3' not found"}"#);
        assert_eq!(s, "model 'qwen3' not found");
        let msg = format!("API request failed with status 404 Not Found: {s}");
        assert_eq!(
            crate::cleanup_failure::CleanupFailReason::classify(&msg),
            crate::cleanup_failure::CleanupFailReason::ModelMissing
        );

        let s = summarise_error_body("<html>Squid proxy: access denied</html>");
        assert!(s.contains("proxy") && !s.contains("Squid"), "{s}");
        let s = summarise_error_body("echo: my private dictation");
        assert!(!s.contains("private"), "{s}");
        let long = format!(r#"{{"error":{{"message":"{}"}}}}"#, "x".repeat(5000));
        assert!(summarise_error_body(&long).chars().count() <= ERROR_MESSAGE_CHARS + 1);
    }

    #[test]
    fn sse_frames_split_terminators_and_characters_across_chunks() {
        let mut f = SseFrames::default();
        let mut got: Vec<String> = Vec::new();
        let body = "data: {\"a\":\"ā\"}\n\ndata: two\n\ndata: three";
        let bytes = body.as_bytes();
        // Every split point, one byte at a time, must give the same frames.
        for b in bytes.chunks(1) {
            assert_eq!(
                f.push(b, |fr| {
                    got.push(fr.to_string());
                    false
                }),
                Ok(false)
            );
        }
        assert_eq!(got, vec!["data: {\"a\":\"ā\"}", "data: two"]);
        assert_eq!(f.rest(), "data: three");
    }

    #[test]
    fn sse_frames_stop_at_done_and_cap_an_unterminated_frame() {
        let mut f = SseFrames::default();
        assert_eq!(
            f.push(b"data: x\n\ndata: [DONE]\n\n", |fr| fr.contains("[DONE]")),
            Ok(true)
        );

        let mut g = SseFrames::default();
        let big = vec![b'a'; MAX_SSE_FRAME / 2 + 1];
        assert_eq!(g.push(&big, |_| false), Ok(false));
        assert!(
            g.push(&big, |_| false).is_err(),
            "a 1 MB frame with no end must stop"
        );

        // A long run of bare newlines is many empty frames, not a slow rescan.
        let mut h = SseFrames::default();
        let mut n = 0;
        assert_eq!(
            h.push(&vec![b'\n'; 200_000], |_| {
                n += 1;
                false
            }),
            Ok(false)
        );
        assert_eq!(n, 100_000);
    }

    #[test]
    fn one_parse_gives_both_content_and_ending() {
        let mut full = String::new();
        let mut meta = StreamMeta::default();
        let frame = r#"data: {"choices":[{"delta":{"content":"Hi"},"finish_reason":"length"}]}"#;
        assert!(!consume_sse_frame_into(
            frame,
            &mut full,
            &mut |_: &str| {},
            &mut meta
        ));
        assert_eq!(full, "Hi");
        assert_eq!(meta.finish_reason.as_deref(), Some("length"));
    }
}

#[cfg(test)]
mod korero_key_over_http_1_58_tests {
    use super::*;

    fn lan_provider(base_url: &str) -> PostProcessProvider {
        let mut p = crate::settings::get_default_settings()
            .post_process_providers
            .into_iter()
            .find(|p| p.id == "custom")
            .expect("custom provider");
        p.base_url = base_url.to_string();
        p
    }

    #[test]
    fn keys_only_travel_over_https_or_to_this_computer() {
        for ok in [
            "https://api.openai.com/v1",
            "https://192.168.1.20:8443/v1",
            "http://localhost:11434/v1",
            "http://LOCALHOST:11434/v1",
            "http://127.0.0.1:11434/v1",
            "http://[::1]:11434/v1",
        ] {
            assert!(key_may_travel_to(ok), "{ok}");
        }
        for bad in [
            "http://192.168.1.20:11434/v1",
            "http://ollama.lan:11434/v1",
            "http://localhost:11434@evil.example/v1",
            "http://evil.example\\@localhost/v1",
            "http://localhost.evil.example/v1",
            "ftp://localhost/v1",
            "not a url",
        ] {
            assert!(!key_may_travel_to(bad), "{bad}");
        }
    }

    #[test]
    fn lan_ollama_over_http_without_a_key_still_works() {
        let p = lan_provider("http://192.168.1.20:11434/v1");
        let h = build_headers(&p, "").expect("no key, LAN http is fine");
        assert!(h.get(AUTHORIZATION).is_none());
    }

    #[test]
    fn a_key_is_never_sent_over_http_to_another_computer() {
        let p = lan_provider("http://192.168.1.20:11434/v1");
        assert_eq!(build_headers(&p, "sk-test").unwrap_err(), KEY_OVER_HTTP);
        let p = lan_provider("https://192.168.1.20:8443/v1");
        let h = build_headers(&p, "sk-test").unwrap();
        assert!(h.get(AUTHORIZATION).is_some());
    }
}
