//! Kōrero 1.43: chat with a local Ollama through its NATIVE `/api/chat`, with
//! a context window sized to the request.
//!
//! WHY. Ollama's default context is 4 096 tokens on any GPU with less than
//! 24 GB (docs.ollama.com/context-length), and the OpenAI-compatible endpoint
//! Kōrero used cannot change it. Meeting notes and Ask send up to 48 000
//! characters (~12 000 tokens), so on a default install the model saw only part
//! of the meeting, silently. Measured on the test laptop (Ollama 0.34.4, gemma4:12b, a
//! fictional 40 583-character transcript with code words planted at both
//! ends): at num_ctx 4 096 only 2 051 prompt tokens were evaluated and the
//! answer was invented; at 14 336 both code words came back.
//!
//! RULES.
//! * One chooser for every Ollama call (`choose_num_ctx`). Reuse the context
//!   the model is already loaded with whenever it is big enough: a different
//!   `num_ctx` makes Ollama reload the model, which cost ~20 s on the test laptop.
//! * Always send `truncate: false`. Ollama then refuses an over-long prompt
//!   with HTTP 400 and the exact token count instead of dropping text, and we
//!   retry once at the right size. Never silent truncation.
//! * Never send `shift`: changing it forced a reload in the probe, and context
//!   shift cannot trigger anyway because num_ctx >= prompt + num_predict.
//! * Thinking off (`think: false`), as 1.42 does on the OpenAI path.
//!
//! LOGGING: URL, model, num_ctx, status and byte counts only. Never the prompt,
//! the transcript, a response line or a request body (`checks.json`:
//! sec-143-05-no-content-logging).

use crate::settings::PostProcessProvider;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// Largest context Kōrero asks for. meeting.rs caps a transcript at 48 000
/// characters (~17 800 tokens at the estimate below) plus 8 192 output tokens,
/// so this holds the largest notes call with room to spare.
pub const MAX_CTX: u32 = 32_768;
const MIN_CTX: u32 = 4_096;
const CTX_STEP: u32 = 2_048;
const MARGIN: u32 = 512;
const MIN_PREDICT: u32 = 1_024;
/// Same residency as the pre-warm, so a call doesn't cut it back to Ollama's
/// 5-minute default (every request resets the expiry).
pub const KEEP_ALIVE: &str = "1800s";

/// Bounds on what a (possibly hostile) local server can make us buffer.
const MAX_NDJSON_LINE: usize = 1 << 20; // 1 MiB
const MAX_OUTPUT: usize = 4 << 20; // 4 MiB of generated text
const MAX_BODY: usize = 4 << 20; // non-streamed chat body
pub(crate) const SMALL_BODY: usize = 64 << 10; // /api/ps, /api/show
/// Ollama reports context_length as a plain number; anything above this is
/// not a real model context and is ignored.
const MAX_SANE_CTX: u64 = 262_144;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Kōrero 1.45.1 (D-010): how long a dictation clean-up request may run.
///
/// Until 1.45.1 this was 30 s, and it also had to cover Ollama loading the
/// model. A cold load of gemma4:12b took 15-19 s on the test laptop most days
/// and **108 s** on 23 Oct 2026 with 3 GB of RAM free, so clean-up failed twice
/// that day at 30.1 s. Worse, Ollama aborts a load when the request waiting on
/// it disconnects (probe B, 23 Oct: "client connection closed before
/// llama-server finished loading, aborting load"), so every give-up also threw
/// the half-loaded model away and the next try started from nothing.
///
/// The person at the text cursor no longer waits on this limit:
/// `actions::CURSOR_WAIT` decides when to paste the words as spoken, and this
/// request carries on in the background so the clean-up still lands in History
/// and the model is loaded for the next dictation. It only has to outlast the
/// slowest load seen plus the answer, and still end a request that is wedged.
pub const DICTATION_LIMIT: Duration = Duration::from_secs(300);
/// A pre-warm has to outlive the slowest model load: if it gives up first,
/// Ollama aborts the load it started (probe B). Was 120 s, under the 108 s
/// measured cold load plus GPU discovery.
const WARM_LIMIT: Duration = Duration::from_secs(300);

/// Kōrero 1.49.1: the model and context of a warm-up still loading. A
/// dictation that starts before the warm-up finishes sees no loaded model,
/// so it asked for its own, smaller context, and Ollama loaded the model a
/// second time (legion-26, 20 Nov 2026: two loads of 17 s each for one
/// dictation). Such a call now asks for the warm-up's context and waits for
/// that load instead.
static WARMING: std::sync::Mutex<Option<(String, u32)>> = std::sync::Mutex::new(None);

fn warming_ctx(model: &str) -> Option<u32> {
    let g = WARMING.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().filter(|(m, _)| m == model).map(|(_, c)| *c)
}

/// Marks a warm-up in flight for as long as it lives.
struct Warming(String);

impl Warming {
    fn start(model: &str, num_ctx: u32) -> Self {
        *WARMING.lock().unwrap_or_else(|p| p.into_inner()) = Some((model.to_string(), num_ctx));
        Warming(model.to_string())
    }
}

impl Drop for Warming {
    fn drop(&mut self) {
        let mut g = WARMING.lock().unwrap_or_else(|p| p.into_inner());
        if g.as_ref().is_some_and(|(m, _)| *m == self.0) {
            *g = None;
        }
    }
}
const IDLE_TIMEOUT: Duration = Duration::from_secs(180);
const TOTAL_CEILING: Duration = Duration::from_secs(3_600);
/// A non-streamed reply arrives only when it is complete, so its limit must
/// also cover writing up to `num_predict` tokens. 10 tokens a second is a
/// deliberately slow floor: a laptop GPU that has spilled into system memory
/// (measured on the 1.43 test machine). Live run 2026-10-02: the meeting
/// fallback was cut off at 260 s; before 1.43 it had 900 s.
const GEN_FLOOR_TPS: u64 = 10;
const PROMPT_FLOOR_TPS: u64 = 40;
const NON_STREAM_CEILING: Duration = Duration::from_secs(1_200);

pub const TOO_LONG: &str = "This transcript is too long for the model to read in one pass. \
Use the trim markers to choose the part that matters, then try again.";

/// Which caller is asking. Decides the output allowance and the time budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallKind {
    /// Dictation clean-up. The person may be waiting at a text cursor, but
    /// only for `actions::CURSOR_WAIT`; the request itself may run to
    /// `DICTATION_LIMIT` and finish in the background (D-010).
    Dictation,
    /// Meeting notes (streamed).
    Meeting,
    /// Ask a question about a meeting.
    Ask,
    /// Notes page and History re-runs.
    Note,
}

impl CallKind {
    pub fn num_predict(self) -> u32 {
        match self {
            CallKind::Meeting => 8_192,
            _ => 1_500,
        }
    }
    /// Time allowed before the first byte (stream) or the whole response
    /// (non-stream). Ollama sends nothing until prompt evaluation finishes, so
    /// a long transcript needs more than a short dictation.
    fn budget(self, prompt_tokens: u32) -> Duration {
        match self {
            CallKind::Dictation => DICTATION_LIMIT,
            // Reading the prompt at PROMPT_FLOOR_TPS. Measured on the test laptop
            // 2026-10-02 with gemma4:12b: 1,414 tokens/s with the graphics card
            // to itself, 71 tokens/s while Kōrero's own speech model was also
            // loaded on it (the card ran out and spilled into system memory).
            // A model that is partly on the processor ("cpu" fit) is that slow
            // by design, so the budget has to allow it.
            _ => Duration::from_secs((180 + u64::from(prompt_tokens) / PROMPT_FLOOR_TPS).min(900)),
        }
    }
    /// The whole-response limit for a non-streamed call: reading the prompt
    /// plus writing the answer.
    fn total_budget(self, prompt_tokens: u32, num_predict: u32) -> Duration {
        match self {
            CallKind::Dictation => DICTATION_LIMIT,
            _ => (self.budget(prompt_tokens)
                + Duration::from_secs(u64::from(num_predict) / GEN_FLOOR_TPS))
            .min(NON_STREAM_CEILING),
        }
    }
}

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested)
// ---------------------------------------------------------------------------

/// `http://localhost:11434/v1/` → `http://localhost:11434`.
pub fn native_base(base_url: &str) -> String {
    base_url
        .trim()
        .trim_end_matches('/')
        .trim_end_matches("/v1")
        .trim_end_matches('/')
        .to_string()
}

fn is_dense_script(c: char) -> bool {
    matches!(c as u32,
        0x3000..=0x303F   // CJK symbols and punctuation (。、「」)
        | 0x3040..=0x30FF // hiragana, katakana
        | 0x3400..=0x4DBF // CJK extension A
        | 0x4E00..=0x9FFF // CJK unified
        | 0xAC00..=0xD7AF // hangul
        | 0xF900..=0xFAFF // CJK compatibility
        | 0xFF00..=0xFFEF) // full-width forms
}

/// Conservative prompt-token estimate. Latin text at 0.37 tokens per
/// character (the test laptop measured 0.262 on prose and 0.358 on digit-heavy text
/// with gemma4); CJK, kana and hangul at a full token each. `truncate:false`
/// catches the rest.
pub fn estimate_tokens(text: &str) -> u32 {
    let mut dense: u64 = 0;
    let mut other: u64 = 0;
    for c in text.chars() {
        if is_dense_script(c) {
            dense += 1;
        } else {
            other += 1;
        }
    }
    let est = dense + (other * 37).div_ceil(100) + 256;
    est.min(u64::from(u32::MAX)) as u32
}

/// `llama3.2` and `llama3.2:latest` are the same model to Ollama.
pub fn normalise_model(name: &str) -> String {
    let n = name.trim().to_ascii_lowercase();
    if n.contains(':') {
        n
    } else {
        format!("{n}:latest")
    }
}

fn round_up(n: u32) -> u32 {
    n.div_ceil(CTX_STEP).saturating_mul(CTX_STEP)
}

/// Pick `(num_ctx, num_predict)` for a request.
///
/// Reuse first: if the model is already loaded with enough room, use exactly
/// that context so Ollama doesn't reload it. Otherwise ask for the smallest
/// step that holds prompt + output, within [MIN_CTX, MAX_CTX]. If even
/// MAX_CTX can't hold it, shrink the output allowance; if the prompt alone
/// doesn't fit, refuse rather than truncate.
pub fn choose_num_ctx(
    prompt_tokens: u32,
    num_predict: u32,
    loaded: Option<u32>,
) -> Result<(u32, u32), String> {
    let need = prompt_tokens
        .saturating_add(num_predict)
        .saturating_add(MARGIN);
    if let Some(l) = loaded {
        if l >= need {
            return Ok((l, num_predict));
        }
    }
    if need <= MAX_CTX {
        return Ok((round_up(need).clamp(MIN_CTX, MAX_CTX), num_predict));
    }
    // Too big for MAX_CTX at the full allowance: write less rather than read less.
    let best = loaded.unwrap_or(0).max(MAX_CTX);
    let room = best.saturating_sub(prompt_tokens.saturating_add(MARGIN));
    if room >= MIN_PREDICT {
        return Ok((best, room.min(num_predict)));
    }
    Err(TOO_LONG.to_string())
}

/// Ollama's refusal under `truncate:false`:
/// `request (29702 tokens) exceeds the available context size (8192 tokens)`.
/// The message can arrive JSON-escaped inside another error, so search the raw
/// text for the number after `request (`.
pub fn parse_exceeds(body: &str) -> Option<u32> {
    let i = body.find("request (")? + "request (".len();
    let digits: String = body[i..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if body[i + digits.len()..].starts_with(" tokens)") {
        digits.parse().ok()
    } else {
        None
    }
}

fn is_oom(status: u16, body: &str) -> bool {
    let b = body.to_ascii_lowercase();
    (status >= 500
        && (b.contains("out of memory") || (b.contains("memory") && b.contains("alloc"))))
        || b.contains("requires more system memory")
}

/// The JSON body for `/api/chat`.
pub fn build_body(
    model: &str,
    system: Option<&str>,
    user: &str,
    num_ctx: u32,
    num_predict: u32,
    stream: bool,
) -> Value {
    let mut messages = Vec::new();
    if let Some(s) = system {
        messages.push(json!({"role": "system", "content": s}));
    }
    messages.push(json!({"role": "user", "content": user}));
    json!({
        "model": model,
        "messages": messages,
        "stream": stream,
        "think": false,
        "truncate": false,
        "keep_alive": KEEP_ALIVE,
        "options": {
            "num_ctx": num_ctx,
            "num_predict": num_predict,
            // Parity with the OpenAI-compatible path Kōrero used before 1.43,
            // which (we believe) defaults both to 1.0 when the request omits
            // them. Quality changes belong to the clean-up bake-off, not here.
            "temperature": 1.0,
            "top_p": 1.0
        }
    })
}

/// What one NDJSON line meant.
#[derive(Debug, PartialEq)]
pub enum Line {
    Content,
    Done(Option<String>),
    Error(String),
    Ignored,
}

/// Incremental NDJSON parser. Bytes are buffered and only complete lines are
/// decoded, so a multi-byte character split across chunks is never mangled
/// (`ā` is 2 bytes; this app is about te reo).
#[derive(Default)]
pub struct Ndjson {
    buf: Vec<u8>,
    pub full: String,
    pub done: Option<Option<String>>,
    pub error: Option<String>,
}

impl Ndjson {
    /// Feed a chunk. Returns `Err(why)` when a bound is exceeded.
    pub fn feed<F: FnMut(&str)>(&mut self, chunk: &[u8], on_delta: &mut F) -> Result<(), String> {
        self.buf.extend_from_slice(chunk);
        while let Some(nl) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=nl).collect();
            self.line(&line[..line.len() - 1], on_delta)?;
            if self.done.is_some() || self.error.is_some() {
                return Ok(());
            }
        }
        if self.buf.len() > MAX_NDJSON_LINE {
            return Err("the local model sent an over-long line".to_string());
        }
        Ok(())
    }

    /// End of stream: consume a last line that arrived without a newline.
    pub fn finish<F: FnMut(&str)>(&mut self, on_delta: &mut F) -> Result<(), String> {
        if !self.buf.is_empty() && self.done.is_none() && self.error.is_none() {
            let rest = std::mem::take(&mut self.buf);
            self.line(&rest, on_delta)?;
        }
        Ok(())
    }

    fn line<F: FnMut(&str)>(&mut self, raw: &[u8], on_delta: &mut F) -> Result<(), String> {
        let text = String::from_utf8_lossy(raw);
        match classify(text.trim(), &mut self.full, on_delta) {
            Line::Done(reason) => self.done = Some(reason),
            Line::Error(e) => self.error = Some(e),
            Line::Content | Line::Ignored => {}
        }
        if self.full.len() > MAX_OUTPUT {
            return Err("the output passed the 4 MB safety limit".to_string());
        }
        Ok(())
    }

    /// Turn the parse state into the caller's result, keeping partial output.
    pub fn into_result(self) -> Result<String, String> {
        if let Some(e) = self.error {
            if self.full.trim().is_empty() {
                return Err(format!("Ollama: {e}"));
            }
            return crate::llm_client::partial_or_error(
                self.full,
                &format!("Ollama reported an error ({e})"),
            );
        }
        match self.done {
            Some(Some(r)) if r == "length" => crate::llm_client::partial_or_error(
                self.full,
                "the model reached its output-length limit",
            ),
            Some(_) => Ok(self.full),
            None => crate::llm_client::partial_or_error(
                self.full,
                "the local model stopped before it said it was finished",
            ),
        }
    }
}

fn classify<F: FnMut(&str)>(line: &str, full: &mut String, on_delta: &mut F) -> Line {
    if line.is_empty() {
        return Line::Ignored;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        log::warn!(
            "ollama_chat: skipped an unparseable line ({} bytes)",
            line.len()
        );
        return Line::Ignored;
    };
    if let Some(e) = v.get("error") {
        return Line::Error(
            e.as_str()
                .map(str::to_string)
                .unwrap_or_else(|| e.to_string()),
        );
    }
    let mut got = Line::Ignored;
    if let Some(piece) = v["message"]["content"].as_str() {
        if !piece.is_empty() {
            on_delta(piece);
            full.push_str(piece);
            got = Line::Content;
        }
    }
    if v["done"].as_bool() == Some(true) {
        return Line::Done(v["done_reason"].as_str().map(str::to_string));
    }
    got
}

// ---------------------------------------------------------------------------
// Network
// ---------------------------------------------------------------------------

/// Read a response body, refusing more than `cap` bytes.
pub(crate) async fn read_bounded(resp: reqwest::Response, cap: usize) -> Result<String, String> {
    let mut out: Vec<u8> = Vec::new();
    let mut s = resp.bytes_stream();
    while let Some(chunk) = s.next().await {
        let chunk = chunk.map_err(|e| format!("Reading Ollama's reply failed: {e}"))?;
        if out.len() + chunk.len() > cap {
            return Err("Ollama's reply was larger than expected and was not read.".to_string());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// The context the model is loaded with right now, if any (`/api/ps`).
/// Never fails: anything unexpected is `None`.
pub async fn loaded_context(base: &str, model: &str) -> Option<u32> {
    let client = crate::llm_client::ai_client(base)
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(2))
        .build()
        .ok()?;
    let resp = client.get(format!("{base}/api/ps")).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let text = read_bounded(resp, SMALL_BODY).await.ok()?;
    loaded_context_from(&text, model)
}

pub fn loaded_context_from(ps_json: &str, model: &str) -> Option<u32> {
    let v: Value = serde_json::from_str(ps_json).ok()?;
    let want = normalise_model(model);
    v["models"].as_array()?.iter().find_map(|m| {
        let name = m["name"].as_str().or_else(|| m["model"].as_str())?;
        if normalise_model(name) != want {
            return None;
        }
        let ctx = m["context_length"].as_u64()?;
        (ctx > 0 && ctx <= MAX_SANE_CTX).then_some(ctx as u32)
    })
}

/// The native call failed in a way that means "this isn't Ollama".
#[derive(Debug)]
pub enum Outcome<T> {
    Done(T),
    /// A 404 without Ollama's JSON error shape: the `ollama` provider points at
    /// another OpenAI-compatible server. The caller falls back to `/v1`.
    NotOllama,
}

/// `Total(t)`: one deadline for the whole call (non-streamed: Ollama replies
/// only when it's done). `Read(t)`: a per-read limit for a stream. reqwest's
/// read limit also applies while waiting for the response headers, which
/// Ollama sends only after reading the whole prompt, so it must be at least
/// the first-byte budget (refuter DEF-02: a 180 s limit here cut every long
/// transcript off at 180 s whatever the budget said).
enum Limit {
    Total(Duration),
    Read(Duration),
}

fn client(
    provider: &PostProcessProvider,
    api_key: &str,
    limit: Limit,
) -> Result<reqwest::Client, String> {
    let headers = crate::llm_client::build_headers(provider, api_key)?;
    let mut b =
        crate::llm_client::ai_client(&provider.base_url)
            .default_headers(headers)
            .connect_timeout(CONNECT_TIMEOUT);
    b = match limit {
        Limit::Total(t) => b.timeout(t),
        Limit::Read(t) => b.read_timeout(t),
    };
    b.build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))
}

fn ollama_json_error(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body.trim()).ok()?;
    v.get("error").map(|e| {
        e.as_str()
            .map(str::to_string)
            .unwrap_or_else(|| e.to_string())
    })
}

/// Ollama's own errors are `{"error": "<string>"}`. llama.cpp and other
/// OpenAI-style servers answer an unknown route with `{"error": {...}}`
/// (refuter DEF-03), which means "not Ollama", not an Ollama error.
pub fn is_ollama_error_shape(body: &str) -> bool {
    serde_json::from_str::<Value>(body.trim())
        .ok()
        .is_some_and(|v| v.get("error").is_some_and(Value::is_string))
}

/// Size the request and send it, retrying once for a refused-as-too-long or
/// out-of-memory answer and once after starting a stopped Ollama.
async fn send_sized(
    provider: &PostProcessProvider,
    http: &reqwest::Client,
    model: &str,
    system: Option<&str>,
    user: &str,
    kind: CallKind,
    stream: bool,
) -> Result<Outcome<reqwest::Response>, String> {
    // Kōrero 1.49: text for Kōrero's own runtime goes only to Kōrero's own
    // process (started now if it stopped), never to whatever holds the port.
    // Send to the address it returns: starting can move the runtime to a
    // free port, and the provider's address then names the old one.
    let mut base_url = crate::local_runtime::ensure_ours_running(&provider.base_url).await?;
    let base = native_base(&base_url);
    // Kōrero 1.57 (security scan): on Kōrero's own runtime, the model must
    // still be the one Kōrero downloaded (local_runtime/pins.rs).
    if crate::local_runtime::is_ours(&base_url) {
        crate::local_runtime::check_model_pin(&base, model).await?;
    }
    let mut url = format!("{base}/api/chat");
    let mut prompt = estimate_tokens(user) + system.map(estimate_tokens).unwrap_or(0);
    // A warm-up still loading counts as loaded at its context (1.49.1).
    let loaded = match loaded_context(&base, model).await {
        Some(c) => Some(c),
        None => warming_ctx(model),
    };
    let (mut num_ctx, mut num_predict) = choose_num_ctx(prompt, kind.num_predict(), loaded)?;
    let mut restarted = false;
    let mut resized = false;

    loop {
        log::info!(
            "ollama_chat: POST {url} model={model} num_ctx={num_ctx} num_predict={num_predict} kind={kind:?} (loaded={loaded:?})"
        );
        let body = build_body(model, system, user, num_ctx, num_predict, stream);
        // Streamed: Ollama sends its first line once the prompt is read.
        // Non-streamed: nothing arrives until the whole answer is written.
        let wait = if stream {
            kind.budget(prompt)
        } else {
            kind.total_budget(prompt, num_predict)
        };
        let send = http.post(&url).json(&body).send();
        let resp = match tokio::time::timeout(wait, send).await {
            Err(_) if stream => {
                return Err(format!(
                    "The local model didn't start answering within {} s.",
                    wait.as_secs()
                ))
            }
            Err(_) => {
                return Err(format!(
                    "The local model didn't finish its answer within {} s.",
                    wait.as_secs()
                ))
            }
            Ok(Err(e)) if e.is_connect() && !restarted && provider.is_local_provider => {
                restarted = true;
                log::info!("ollama_chat: Ollama unreachable, starting it and retrying once");
                let ours = crate::local_runtime::is_ours(&base_url);
                if crate::commands::ollama::ensure_running(&base_url).await {
                    // The port changed hands: check its owner again (1.57).
                    crate::loopback_guard::check(&base_url)?;
                    // The same rule as above: Kōrero's runtime may now be
                    // on another port.
                    if let Some(moved) = ours.then(crate::local_runtime::current_address).flatten()
                    {
                        url = format!("{}/api/chat", native_base(&moved));
                        base_url = moved;
                    }
                    continue;
                }
                return Err(format!("Couldn't reach Ollama: {e}"));
            }
            Ok(Err(e)) => return Err(format!("HTTP request failed: {e}")),
            Ok(Ok(r)) => r,
        };
        let status = resp.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(Outcome::Done(resp));
        }
        if resp.status().is_redirection() {
            return Err(crate::llm_client::REDIRECTED.to_string());
        }
        let text = read_bounded(resp, SMALL_BODY).await.unwrap_or_default();
        log::warn!("ollama_chat: HTTP {status} ({} bytes)", text.len());
        if status == 404 && !is_ollama_error_shape(&text) {
            return Ok(Outcome::NotOllama);
        }
        if !resized {
            if let Some(actual) = parse_exceeds(&text) {
                resized = true;
                prompt = actual;
                (num_ctx, num_predict) = choose_num_ctx(prompt, kind.num_predict(), None)?;
                continue;
            }
            if is_oom(status, &text) {
                resized = true;
                // The smallest context that still holds the whole prompt.
                let min_ok = round_up(prompt + MIN_PREDICT + MARGIN).max(MIN_CTX);
                if min_ok < num_ctx {
                    num_predict = min_ok - prompt - MARGIN;
                    num_ctx = min_ok;
                    continue;
                }
            }
        }
        if is_oom(status, &text) {
            return Err(
                "This model needs more memory than is free right now. Close other apps that use \
                 the graphics card, or choose a smaller model."
                    .to_string(),
            );
        }
        let msg = ollama_json_error(&text).unwrap_or(text);
        // Kōrero 1.58: say plainly that the model isn't downloaded.
        if status == 404 && crate::cleanup_failure::is_missing_model_error(&msg) {
            // An Ollama that lists no models at all has lost its model folder
            // (L-031); downloading this one model again would not fix that.
            if lists_no_models(&http, &base_url).await {
                return Err(crate::cleanup_failure::no_models_seen_message());
            }
            return Err(crate::cleanup_failure::model_missing_message(model));
        }
        return Err(format!("Ollama returned HTTP {status}: {msg}"));
    }
}

/// Kōrero 1.58: true when Ollama's `/api/tags` answers with an empty list.
async fn lists_no_models(http: &reqwest::Client, base_url: &str) -> bool {
    let url = format!("{}/api/tags", native_base(base_url));
    let Ok(Ok(resp)) =
        tokio::time::timeout(std::time::Duration::from_secs(5), http.get(&url).send()).await
    else {
        return false;
    };
    if !resp.status().is_success() {
        return false;
    }
    let Ok(text) = read_bounded(resp, SMALL_BODY).await else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&text)
        .is_ok_and(|v| crate::commands::ollama::lists_no_models(&v))
}

/// One non-streamed answer. `Ok(None)` for empty content (so a dictation never
/// pastes an empty string).
pub async fn chat(
    provider: &PostProcessProvider,
    api_key: &str,
    model: &str,
    system: Option<&str>,
    user: &str,
    kind: CallKind,
) -> Result<Outcome<Option<String>>, String> {
    // Ollama sends a non-streamed reply only when it is complete, so the limit
    // in `send_sized` already bounds the whole call; the client's own limit sits
    // just above it as a backstop (num_predict only ever shrinks from here).
    let prompt = estimate_tokens(user) + system.map(estimate_tokens).unwrap_or(0);
    let http = client(
        provider,
        api_key,
        Limit::Total(kind.total_budget(prompt, kind.num_predict()) + Duration::from_secs(5)),
    )?;
    let resp = match send_sized(provider, &http, model, system, user, kind, false).await? {
        Outcome::Done(r) => r,
        Outcome::NotOllama => return Ok(Outcome::NotOllama),
    };
    let text = read_bounded(resp, MAX_BODY).await?;
    let v: Value =
        serde_json::from_str(&text).map_err(|e| format!("Failed to parse Ollama's reply: {e}"))?;
    if let Some(e) = v.get("error") {
        return Err(format!("Ollama: {e}"));
    }
    let content = v["message"]["content"].as_str().unwrap_or("").to_string();
    Ok(Outcome::Done(if content.trim().is_empty() {
        None
    } else {
        Some(content)
    }))
}

/// A streamed answer for meeting notes. Keeps everything generated if the
/// stream stops early, and says so.
pub async fn chat_stream<F: FnMut(&str)>(
    provider: &PostProcessProvider,
    api_key: &str,
    model: &str,
    system: Option<&str>,
    user: &str,
    kind: CallKind,
    mut on_delta: F,
) -> Result<Outcome<String>, String> {
    let prompt = estimate_tokens(user) + system.map(estimate_tokens).unwrap_or(0);
    let http = client(
        provider,
        api_key,
        Limit::Read(kind.budget(prompt).max(IDLE_TIMEOUT)),
    )?;
    let resp = match send_sized(provider, &http, model, system, user, kind, true).await? {
        Outcome::Done(r) => r,
        Outcome::NotOllama => return Ok(Outcome::NotOllama),
    };
    let mut stream = resp.bytes_stream();
    let mut p = Ndjson::default();
    let started = Instant::now();
    loop {
        let next = match tokio::time::timeout(IDLE_TIMEOUT, stream.next()).await {
            Err(_) => {
                return crate::llm_client::partial_or_error(
                    p.full,
                    &format!(
                        "the local model stopped sending for {} s",
                        IDLE_TIMEOUT.as_secs()
                    ),
                )
                .map(Outcome::Done)
            }
            Ok(n) => n,
        };
        match next {
            None => break,
            Some(Err(e)) => {
                log::warn!("ollama_chat: stream ended early: {e}");
                return crate::llm_client::partial_or_error(
                    p.full,
                    &format!("the stream failed ({e})"),
                )
                .map(Outcome::Done);
            }
            Some(Ok(chunk)) => {
                if let Err(why) = p.feed(&chunk, &mut on_delta) {
                    return crate::llm_client::partial_or_error(p.full, &why).map(Outcome::Done);
                }
                if p.done.is_some() || p.error.is_some() {
                    break;
                }
            }
        }
        if started.elapsed() > TOTAL_CEILING {
            return crate::llm_client::partial_or_error(
                p.full,
                &format!(
                    "it ran past the {} minute absolute ceiling",
                    TOTAL_CEILING.as_secs() / 60
                ),
            )
            .map(Outcome::Done);
        }
    }
    if let Err(why) = p.finish(&mut on_delta) {
        return crate::llm_client::partial_or_error(p.full, &why).map(Outcome::Done);
    }
    p.into_result().map(Outcome::Done)
}

/// D-010: warm only a model that is not loaded at all. A dictation pre-warm
/// must never reload a model that is already resident at another context:
/// the request may fit it as it is, and a reload costs as much as a cold load.
pub async fn warm_if_cold(base_url: &str, model: &str, prompt_tokens: u32, num_predict: u32) {
    if model.trim().is_empty() {
        return;
    }
    if loaded_context(&native_base(base_url), model)
        .await
        .is_some()
    {
        return;
    }
    warm(base_url, model, prompt_tokens, num_predict).await;
}

/// Load a model ahead of use, at the context the coming call will want, so
/// the call itself doesn't pay for a reload. Best-effort; never errors.
pub async fn warm(base_url: &str, model: &str, prompt_tokens: u32, num_predict: u32) {
    if model.trim().is_empty() {
        return;
    }
    let base = native_base(base_url);
    let loaded = loaded_context(&base, model).await;
    let Ok((num_ctx, _)) = choose_num_ctx(prompt_tokens, num_predict, loaded) else {
        return;
    };
    if loaded == Some(num_ctx) {
        log::info!("ollama_chat: '{model}' already loaded at num_ctx={num_ctx}");
        return;
    }
    let _warming = Warming::start(model, num_ctx);
    let body = json!({
        "model": model,
        "prompt": "",
        "keep_alive": KEEP_ALIVE,
        "stream": false,
        "options": {"num_ctx": num_ctx}
    });
    let Ok(client) = crate::llm_client::ai_client(&base)
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(WARM_LIMIT)
        .build()
    else {
        return;
    };
    match client
        .post(format!("{base}/api/generate"))
        .json(&body)
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => {
            log::info!("ollama_chat: pre-warmed '{model}' at num_ctx={num_ctx}")
        }
        Ok(r) => log::warn!("ollama_chat: pre-warm got HTTP {}", r.status()),
        Err(e) => log::warn!("ollama_chat: pre-warm failed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1.49.1 (legion-26, 20 Nov 2026): a dictation that starts while the
    /// pre-warm is still loading asks for the warm-up's context, so Ollama
    /// loads the model once, not twice. Runs the real call against a fake
    /// Ollama that has nothing loaded and records the num_ctx it is sent.
    #[test]
    fn a_call_during_a_warm_up_asks_for_its_context() {
        use std::io::{Read, Write};
        use std::sync::{Arc, Mutex};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut req = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    let n = c.read(&mut buf).unwrap_or(0);
                    req.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&req).to_string();
                    let Some(h) = text.find("\r\n\r\n") else {
                        if n == 0 {
                            break;
                        } else {
                            continue;
                        }
                    };
                    let len = text[..h]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if req.len() >= h + 4 + len || n == 0 {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&req).to_string();
                let body = if text.starts_with("GET /api/ps") {
                    r#"{"models":[]}"#.to_string()
                } else {
                    let j: Value =
                        serde_json::from_str(&text[text.find("\r\n\r\n").unwrap() + 4..])
                            .unwrap_or(Value::Null);
                    if let Some(n) = j["options"]["num_ctx"].as_u64() {
                        s2.lock().unwrap().push(n);
                    }
                    r#"{"message":{"content":"Test, test, one, two, three."},"done":true}"#
                        .to_string()
                };
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            }
        });
        let mut p = crate::settings::get_default_settings()
            .post_process_providers
            .into_iter()
            .find(|p| p.id == "ollama")
            .expect("built-in ollama provider");
        p.base_url = format!("http://127.0.0.1:{port}/v1");
        let ask = |p: PostProcessProvider| {
            tauri::async_runtime::block_on(async move {
                chat(
                    &p,
                    "",
                    "warm-test:12b",
                    Some("Clean this up."),
                    "test test one two three",
                    CallKind::Dictation,
                )
                .await
            })
        };
        // Nothing loaded and no warm-up: the call sizes its own context.
        assert!(ask(p.clone()).is_ok());
        let alone = seen.lock().unwrap()[0] as u32;
        // A warm-up in flight at a larger context: the call asks for that one.
        {
            let _w = Warming::start("warm-test:12b", alone * 2);
            assert!(ask(p.clone()).is_ok());
        }
        assert_eq!(
            seen.lock().unwrap()[1] as u32,
            alone * 2,
            "the call would reload the model"
        );
        assert_eq!(
            warming_ctx("warm-test:12b"),
            None,
            "cleared when the warm-up ends"
        );
    }

    fn collect(chunks: &[&[u8]]) -> (Ndjson, Vec<String>) {
        let mut p = Ndjson::default();
        let mut seen = Vec::new();
        let mut cb = |s: &str| seen.push(s.to_string());
        for c in chunks {
            p.feed(c, &mut cb).unwrap();
        }
        p.finish(&mut cb).unwrap();
        (p, seen)
    }

    #[test]
    fn native_base_strips_v1() {
        assert_eq!(
            native_base("http://localhost:11434/v1"),
            "http://localhost:11434"
        );
        assert_eq!(
            native_base("http://localhost:11434/v1/"),
            "http://localhost:11434"
        );
        assert_eq!(
            native_base("http://localhost:11434"),
            "http://localhost:11434"
        );
        assert_eq!(
            native_base(" http://127.0.0.1:11434/ "),
            "http://127.0.0.1:11434"
        );
    }

    #[test]
    fn estimate_covers_measured_densities() {
        // the test laptop, gemma4: 40 583 chars of prose -> 10 644 tokens;
        // 82 889 digit-heavy chars -> 29 702 tokens.
        let prose = "a".repeat(40_583);
        assert!(estimate_tokens(&prose) >= 10_644);
        let digits = "b".repeat(82_889);
        assert!(estimate_tokens(&digits) >= 29_702);
    }

    #[test]
    fn estimate_counts_cjk_as_a_token_each() {
        let ja = "会議の議事録です。".repeat(1_000); // 9 000 dense chars
        assert!(estimate_tokens(&ja) >= 9_000);
        let mixed = "Kia ora whānau, 会議";
        assert!(estimate_tokens(mixed) > 256);
    }

    #[test]
    fn reuse_first_no_floor() {
        // A short dictation must reuse a 4k-loaded model, not reload it.
        assert_eq!(
            choose_num_ctx(900, 1_500, Some(4_096)).unwrap(),
            (4_096, 1_500)
        );
        // A big server default is reused, not clamped down to MAX_CTX.
        assert_eq!(
            choose_num_ctx(18_000, 8_192, Some(65_536)).unwrap(),
            (65_536, 8_192)
        );
    }

    #[test]
    fn sizes_up_when_loaded_is_too_small() {
        let (ctx, np) = choose_num_ctx(10_644, 8_192, Some(4_096)).unwrap();
        assert!(ctx >= 10_644 + 8_192 && ctx % 2_048 == 0 && ctx <= MAX_CTX);
        assert_eq!(np, 8_192);
    }

    #[test]
    fn min_ctx_when_nothing_loaded() {
        assert_eq!(choose_num_ctx(300, 1_500, None).unwrap(), (4_096, 1_500));
    }

    #[test]
    fn shrinks_output_before_refusing() {
        let (ctx, np) = choose_num_ctx(28_000, 8_192, None).unwrap();
        assert_eq!(ctx, MAX_CTX);
        assert!(np >= MIN_PREDICT && 28_000 + np + MARGIN <= MAX_CTX);
        assert!(choose_num_ctx(32_000, 8_192, None).is_err());
    }

    #[test]
    fn every_choice_holds_prompt_plus_output() {
        for prompt in (0..40_000).step_by(997) {
            for &np in &[1_500u32, 8_192] {
                for loaded in [None, Some(4_096), Some(8_192), Some(24_576), Some(65_536)] {
                    if let Ok((ctx, p)) = choose_num_ctx(prompt, np, loaded) {
                        assert!(
                            prompt + p + MARGIN <= ctx,
                            "prompt={prompt} np={np} loaded={loaded:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn model_names_normalise() {
        assert_eq!(normalise_model("llama3.2"), "llama3.2:latest");
        assert_eq!(normalise_model("Gemma4:12B"), "gemma4:12b");
        let ps = r#"{"models":[{"name":"llama3.2:latest","context_length":8192},{"name":"x","context_length":999999999}]}"#;
        assert_eq!(loaded_context_from(ps, "llama3.2"), Some(8_192));
        assert_eq!(loaded_context_from(ps, "x"), None); // insane value ignored
        assert_eq!(loaded_context_from("not json", "x"), None);
    }

    #[test]
    fn parses_the_too_long_refusal() {
        let raw = r#"{"error":"{\"error\":{\"code\":400,\"message\":\"request (29702 tokens) exceeds the available context size (8192 tokens), try increasing it\"}}"}"#;
        assert_eq!(parse_exceeds(raw), Some(29_702));
        assert_eq!(parse_exceeds("model not found"), None);
        assert_eq!(parse_exceeds("request (12 apples)"), None);
    }

    #[test]
    fn body_has_no_shift_and_turns_thinking_and_truncation_off() {
        let b = build_body("m", Some("sys"), "user", 8_192, 1_500, true);
        assert_eq!(b["think"], false);
        assert_eq!(b["truncate"], false);
        assert_eq!(b["keep_alive"], KEEP_ALIVE);
        assert_eq!(b["options"]["num_ctx"], 8_192);
        assert_eq!(b["options"]["num_predict"], 1_500);
        assert!(b.get("shift").is_none() && b["options"].get("shift").is_none());
        assert_eq!(b["messages"][0]["role"], "system");
    }

    #[test]
    fn ndjson_keeps_a_split_macron() {
        let line = "{\"message\":{\"content\":\"whānau\"},\"done\":false}\n";
        let bytes = line.as_bytes();
        let cut = line.find('ā').unwrap() + 1; // inside the 2-byte ā
        let done = b"{\"done\":true,\"done_reason\":\"stop\"}\n";
        let (p, seen) = collect(&[&bytes[..cut], &bytes[cut..], done]);
        assert_eq!(seen, vec!["whānau"]);
        assert_eq!(p.into_result().unwrap(), "whānau");
    }

    #[test]
    fn error_after_content_keeps_partial() {
        let (p, _) = collect(&[
            b"{\"message\":{\"content\":\"Decisions: widen the doors.\"}}\n",
            b"{\"error\":\"runner crashed\"}\n",
        ]);
        let out = p.into_result().unwrap();
        assert!(out.starts_with("Decisions: widen the doors."));
        assert!(out.contains("incomplete"));
    }

    #[test]
    fn error_before_content_is_an_error() {
        let (p, _) = collect(&[b"{\"error\":\"model not found\"}\n"]);
        assert!(p.into_result().is_err());
    }

    #[test]
    fn eof_without_done_is_marked() {
        let (p, _) = collect(&[b"{\"message\":{\"content\":\"Half the notes\"}}\n"]);
        let out = p.into_result().unwrap();
        assert!(out.contains("Half the notes") && out.contains("incomplete"));
    }

    #[test]
    fn tail_without_newline_is_consumed() {
        let (p, seen) = collect(&[
            b"{\"message\":{\"content\":\"Kia \"}}\n",
            b"{\"message\":{\"content\":\"ora\"},\"done\":true,\"done_reason\":\"stop\"}",
        ]);
        assert_eq!(seen.concat(), "Kia ora");
        assert_eq!(p.into_result().unwrap(), "Kia ora");
    }

    #[test]
    fn length_stop_is_marked() {
        let (p, _) = collect(&[
            b"{\"message\":{\"content\":\"Actions:\"},\"done\":true,\"done_reason\":\"length\"}\n",
        ]);
        let out = p.into_result().unwrap();
        assert!(out.contains("output-length limit"));
    }

    #[test]
    fn bounded_line_and_output() {
        let mut p = Ndjson::default();
        let mut cb = |_: &str| {};
        let big = vec![b'x'; MAX_NDJSON_LINE + 10];
        assert!(p.feed(&big, &mut cb).is_err());

        let mut p = Ndjson::default();
        let piece = "y".repeat(1 << 16);
        let line = format!("{{\"message\":{{\"content\":\"{piece}\"}}}}\n");
        let mut failed = false;
        for _ in 0..80 {
            if p.feed(line.as_bytes(), &mut cb).is_err() {
                failed = true;
                break;
            }
        }
        assert!(failed, "4 MiB output cap must trip");
    }

    #[test]
    fn not_ollama_is_told_apart_from_an_ollama_error() {
        // DEF-03: llama.cpp / OpenAI-style 404s carry an error OBJECT.
        assert!(is_ollama_error_shape(
            r#"{"error":"model \"x\" not found, try pulling it first"}"#
        ));
        assert!(!is_ollama_error_shape(
            r#"{"error":{"code":404,"message":"File Not Found","type":"not_found_error"}}"#
        ));
        assert!(!is_ollama_error_shape("404 page not found"));
        assert!(!is_ollama_error_shape(""));
    }

    #[test]
    fn oom_detection() {
        assert!(is_oom(500, "{\"error\":\"CUDA error: out of memory\"}"));
        assert!(is_oom(
            500,
            "model requires more system memory (12 GiB) than is available"
        ));
        assert!(!is_oom(404, "{\"error\":\"model not found\"}"));
    }

    // ---- live tests (the test laptop): run with
    // cargo test --lib ollama_chat::tests::live -- --ignored --nocapture --test-threads=1

    /// A fictional meeting with a code word planted at each end (same shape as
    /// the Phase 1.5 probe). ~40 000 characters.
    fn fictional_transcript() -> String {
        let people = [
            "Aroha", "Mere", "Tama", "Hemi", "Sione", "Priya", "Lena", "Wiremu",
        ];
        let topics = [
            "the community hall roof",
            "the bus timetable",
            "the library hours",
            "the school gala",
            "the walking track",
            "the stormwater report",
            "the volunteer roster",
            "the marae kitchen",
        ];
        let verbs = [
            "thinks we should revisit",
            "wants a quote for",
            "will follow up on",
            "is worried about",
            "has a draft for",
            "suggests we delay",
        ];
        let mut seed: u64 = 143;
        let mut next = |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) as usize) % n
        };
        let mut out = String::from(
            "You: Kia ora koutou. Before we start, the first code word is KAHURANGI-7.\n",
        );
        while out.len() < 40_000 {
            let p = people[next(people.len())];
            let q = people[next(people.len())];
            let v = verbs[next(verbs.len())];
            let t = topics[next(topics.len())];
            let w = 2 + next(8);
            out.push_str(&format!(
                "{p}: {q} {v} {t}, and I agree it matters for the next {w} weeks.\n"
            ));
        }
        out.push_str(
            "You: Last thing before we close: the last code word is TOTARA-3. Ngā mihi.\n",
        );
        out
    }

    fn live_model() -> String {
        std::env::var("KORERO_LIVE_MODEL").unwrap_or_else(|_| "gemma4:12b".to_string())
    }

    fn live_provider() -> PostProcessProvider {
        crate::settings::get_default_settings()
            .post_process_providers
            .into_iter()
            .find(|p| p.id == "ollama")
            .expect("built-in ollama provider")
    }

    /// Put the model into the bug state: loaded at Ollama's 4k default.
    async fn load_at(base: &str, model: &str, ctx: u32) {
        let c = reqwest::Client::new();
        let _ = c
            .post(format!("{base}/api/generate"))
            .json(&json!({"model": model, "keep_alive": 0}))
            .send()
            .await;
        let _ = c
            .post(format!("{base}/api/generate"))
            .json(&json!({"model": model, "prompt": "", "keep_alive": "10m", "options": {"num_ctx": ctx}}))
            .send()
            .await;
    }

    const ASK: &str = "Answer from the transcript only. Reply with exactly two lines: \
        'first: <code word>' and 'last: <code word>'.";

    fn one_line(s: &str) -> String {
        s.replace('\n', " | ")
    }

    #[test]
    #[ignore = "live: needs a local Ollama with the model (the test laptop)"]
    fn live_long_transcript_production_paths() {
        tauri::async_runtime::block_on(async {
            let provider = live_provider();
            let model = live_model();
            let base = native_base(&provider.base_url);
            let transcript = fictional_transcript();
            load_at(&base, &model, 4_096).await;
            assert_eq!(
                loaded_context(&base, &model).await,
                Some(4_096),
                "bug state not reached"
            );

            // Meeting notes: the streamed production path.
            let notes = crate::llm_client::stream_chat_completion(
                &provider,
                String::new(),
                &model,
                transcript.clone(),
                Some(ASK.to_string()),
                |_| {},
            )
            .await
            .expect("notes call");
            println!(
                "LIVE notes ({} chars in): {}",
                transcript.len(),
                one_line(&notes)
            );
            assert!(
                notes.contains("KAHURANGI") && notes.contains("TOTARA"),
                "notes missed an end"
            );

            // Ask: the non-streamed production path with its own budget.
            let ask = crate::llm_client::send_chat_completion_with_schema(
                &provider,
                String::new(),
                &model,
                transcript.clone(),
                Some(ASK.to_string()),
                None,
                None,
                None,
                CallKind::Ask,
            )
            .await
            .expect("ask call")
            .unwrap_or_default();
            println!("LIVE ask: {}", one_line(&ask));
            assert!(
                ask.contains("KAHURANGI") && ask.contains("TOTARA"),
                "Ask missed an end"
            );
        });
    }

    /// D-010 live: from a cold model, a dictation clean-up that the cursor
    /// stops waiting for still finishes, from one load. Before 1.45.1 the
    /// request gave up at 30 s and Ollama aborted the load (23 Oct 2026).
    #[test]
    #[ignore = "live: needs a local Ollama with the model (the test laptop)"]
    fn live_cold_dictation_survives_the_cursor_wait() {
        tauri::async_runtime::block_on(async {
            let provider = live_provider();
            let model = live_model();
            let base = native_base(&provider.base_url);
            let _ = reqwest::Client::new()
                .post(format!("{base}/api/generate"))
                .json(&json!({"model": model, "keep_alive": 0}))
                .send()
                .await;
            tokio::time::sleep(Duration::from_secs(3)).await;
            assert_eq!(
                loaded_context(&base, &model).await,
                None,
                "model still loaded"
            );

            let (p, m) = (provider.clone(), model.clone());
            let mut h = tauri::async_runtime::spawn(async move {
                chat(
                    &p,
                    "",
                    &m,
                    Some("Reply with one short sentence."),
                    "um so the hui is on tuesday no wednesday at the marae",
                    CallKind::Dictation,
                )
                .await
            });
            let started = std::time::Instant::now();
            // A cursor wait far shorter than any cold load: it must run out
            // without cancelling the request.
            let early = tokio::time::timeout(Duration::from_secs(2), &mut h).await;
            assert!(early.is_err(), "a cold load answered within 2 s");
            let answer = h.await.expect("task joined");
            println!(
                "LIVE cold dictation answered {:.1}s after it was sent",
                started.elapsed().as_secs_f32()
            );
            match answer {
                Ok(Outcome::Done(Some(text))) => assert!(!text.trim().is_empty()),
                other => panic!("cold dictation clean-up failed: {other:?}"),
            }
            assert!(
                loaded_context(&base, &model).await.is_some(),
                "the model should stay loaded for the next dictation"
            );
        });
    }

    #[test]
    #[ignore = "live: needs a local Ollama with the model (the test laptop)"]
    fn live_no_reload_across_a_session() {
        tauri::async_runtime::block_on(async {
            let provider = live_provider();
            let model = live_model();
            let base = native_base(&provider.base_url);
            let transcript = fictional_transcript();
            load_at(&base, &model, 4_096).await;
            // Warm for this transcript's notes, as meeting_prewarm_post_process does.
            let prompt = estimate_tokens(&"a".repeat(transcript.len())) + 512;
            warm(
                &provider.base_url,
                &model,
                prompt,
                CallKind::Meeting.num_predict(),
            )
            .await;
            let warmed = loaded_context(&base, &model).await;
            println!("LIVE warmed at {warmed:?}");
            let short = "um so the hui is on tuesday no wednesday at the marae".to_string();
            let calls = [
                (short.clone(), CallKind::Dictation),
                (transcript.clone(), CallKind::Meeting),
                (short.clone(), CallKind::Dictation),
                (transcript.clone(), CallKind::Ask),
            ];
            let mut seen = Vec::new();
            for (i, (user, kind)) in calls.into_iter().enumerate() {
                let t = std::time::Instant::now();
                let r = chat(
                    &provider,
                    "",
                    &model,
                    Some("Reply with one short sentence."),
                    &user,
                    kind,
                )
                .await;
                assert!(r.is_ok(), "call {i} failed: {r:?}");
                let ctx = loaded_context(&base, &model).await;
                println!(
                    "LIVE call {i} {kind:?}: {:.1}s, context {ctx:?}",
                    t.elapsed().as_secs_f32()
                );
                seen.push(ctx);
            }
            assert!(
                seen.iter().all(|c| *c == warmed),
                "the model was reloaded: {seen:?} vs {warmed:?}"
            );
        });
    }

    #[test]
    fn budgets() {
        assert_eq!(CallKind::Dictation.budget(10_000), DICTATION_LIMIT);
        assert!(CallKind::Ask.budget(18_000) > CallKind::Ask.budget(1_000));
        assert!(CallKind::Meeting.budget(u32::MAX) <= Duration::from_secs(900));
        assert_eq!(CallKind::Meeting.num_predict(), 8_192);
        assert_eq!(CallKind::Ask.num_predict(), 1_500);
    }

    /// D-010: a dictation request must outlive the slowest cold load measured
    /// (108 s on 23 Oct 2026), and so must a pre-warm, or Ollama aborts the
    /// load it was waiting on. Both still end a wedged request.
    #[test]
    fn dictation_and_warm_outlive_a_slow_cold_load() {
        let slowest_load_seen = Duration::from_secs(108);
        assert!(CallKind::Dictation.total_budget(500, 1_500) >= slowest_load_seen * 2);
        assert!(WARM_LIMIT >= slowest_load_seen * 2);
        assert!(DICTATION_LIMIT <= Duration::from_secs(600));
        assert!(WARM_LIMIT <= Duration::from_secs(600));
    }

    #[test]
    fn non_stream_budget_covers_the_answer() {
        // Live 2026-10-02: a 40k-character meeting fallback was cut at 260 s.
        // Before 1.43 that path allowed 900 s; it must not allow less now.
        let meeting = CallKind::Meeting.total_budget(15_000, CallKind::Meeting.num_predict());
        assert!(meeting >= Duration::from_secs(900), "{meeting:?}");
        assert!(meeting <= NON_STREAM_CEILING);
        for kind in [CallKind::Ask, CallKind::Note, CallKind::Meeting] {
            assert!(kind.total_budget(1_000, 1_500) > kind.budget(1_000));
        }
        // Dictation is bounded by DICTATION_LIMIT; the cursor wait is separate
        // (actions::CURSOR_WAIT, D-010).
        assert_eq!(
            CallKind::Dictation.total_budget(500, 1_500),
            DICTATION_LIMIT
        );
        assert!(CallKind::Meeting.total_budget(u32::MAX, u32::MAX) <= NON_STREAM_CEILING);
    }
}
