#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use crate::apple_intelligence;
use crate::audio_feedback::{play_feedback_sound, play_feedback_sound_blocking, SoundType};
use crate::audio_toolkit::{is_microphone_access_denied, is_no_input_device_error};
use crate::cleanup_failure::CleanupFailReason;
use crate::managers::audio::AudioRecordingManager;
use crate::managers::history::HistoryManager;
use crate::managers::transcription::TranscriptionManager;
use crate::settings::{get_settings, AppSettings, APPLE_INTELLIGENCE_PROVIDER_ID};
use crate::shortcut;
use crate::tray::{change_tray_icon, TrayIconState};
use crate::utils::{
    self, show_processing_overlay, show_recording_overlay, show_transcribing_overlay,
};
use crate::TranscriptionCoordinator;
use ferrous_opencc::{config::BuiltinConfig, OpenCC};
use log::{debug, error, info, warn};
use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::Manager;
use tauri::{AppHandle, Emitter};

#[derive(Clone, serde::Serialize)]
struct RecordingErrorEvent {
    error_type: String,
    detail: Option<String>,
}

/// Kōrero 1.61 (B-160-05): a start slower than this is logged as a warning.
const SLOW_START_MS: u128 = 1000;

/// Kōrero 1.61 (B-160-05): how long a dictation took to start, and where the time went,
/// so a late first dictation after opening can be traced from the log.
fn start_phases_line(total_ms: u128, mic_ms: u128, tray_ms: u128) -> String {
    format!("Dictation started in {total_ms} ms (microphone {mic_ms} ms, tray {tray_ms} ms)")
}

fn log_start_phases(total_ms: u128, mic_ms: u128, tray_ms: u128) {
    let line = start_phases_line(total_ms, mic_ms, tray_ms);
    if total_ms >= SLOW_START_MS {
        log::warn!("{line}");
    } else {
        log::info!("{line}");
    }
}

/// Kōrero 1.59 (F10): what the pill says when a dictation gave no text. It only
/// points to History when there is an entry there to retry.
fn failed_notice(in_history: bool) -> &'static str {
    if in_history {
        "notice-failed-saved"
    } else {
        "notice-failed"
    }
}

/// Kōrero 1.59: a dictation can now wait for other work, so by the time its words are
/// ready the person may be somewhere else. After this long, words are pasted only into
/// the window they were dictated in; otherwise they are copied and the pill says so.
const LATE: std::time::Duration = std::time::Duration::from_secs(15);

fn moved_on(took: std::time::Duration, then: Option<isize>, now: Option<isize>) -> bool {
    took >= LATE && then.is_some() && then != now
}

/// What the pill says about words that were not pasted because the person has moved on.
fn late_notice(copied: bool, in_history: bool) -> (&'static str, u64) {
    if copied {
        ("notice-late-copied", 8000)
    } else {
        (failed_notice(in_history), 7000)
    }
}

/// What the pill says when a dictation gave no words (kind, ms).
fn no_words_notice(mic_lost: bool) -> (&'static str, u64) {
    if mic_lost {
        ("notice-mic-lost", 7000)
    } else {
        ("notice-no-speech", 2000)
    }
}

/// What the pill says once the words are in, if anything (kind, ms).
fn after_paste_notice(mic_lost: bool, cleanup_late: bool) -> Option<(&'static str, u64)> {
    if mic_lost {
        Some(("notice-mic-lost", 7000))
    } else if cleanup_late {
        // D-010: say why the words went in as spoken, where the pill is being
        // looked at.
        Some(("notice-cleanup-late", 6000))
    } else {
        None
    }
}

/// Drop guard that notifies the [`TranscriptionCoordinator`] when the
/// transcription pipeline finishes — whether it completes normally or panics.
struct FinishGuard(AppHandle);
impl Drop for FinishGuard {
    fn drop(&mut self) {
        if let Some(c) = self.0.try_state::<TranscriptionCoordinator>() {
            c.notify_processing_finished();
        }
    }
}

// Shortcut Action Trait
pub trait ShortcutAction: Send + Sync {
    fn start(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str);
    fn stop(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str);
    /// Kōrero 1.60: carry on with a dictation that was cancelled.
    /// Without `can_paste` the words are left on the clipboard.
    fn undo_cancel(&self, _app: &AppHandle, _id: &str, _samples: Vec<f32>, _can_paste: bool) {}
}

// Transcribe Action
struct TranscribeAction {
    post_process: bool,
}

/// Field name for structured output JSON schema
const TRANSCRIPTION_FIELD: &str = "transcription";

/// Strip invisible Unicode characters that some LLMs may insert
fn strip_invisible_chars(s: &str) -> String {
    s.replace(['\u{200B}', '\u{200C}', '\u{200D}', '\u{FEFF}'], "")
}

/// Build a system prompt from the user's prompt template.
/// Removes `${output}` placeholder since the transcription is sent as the user message.
fn build_system_prompt(prompt_template: &str) -> String {
    prompt_template.replace("${output}", "").trim().to_string()
}

/// Which prompt post-processing will use.
///
/// Korero (v1.22.0, P2): per-app prompt routing. If the user configured routes
/// and the foreground window's title matches one, use that route's prompt;
/// otherwise fall back to the globally-selected prompt. Empty routes (the
/// default) = no behaviour change.
///
/// Kōrero 1.42: lifted out of `post_process_transcription` so the dictation
/// pill can name the prompt that will actually be used ("Cleaning up · …").
/// Kōrero 1.49: a clean-up prompt is chosen and has text (the doctor's
/// check; `post_process_transcription` refuses otherwise).
pub(crate) fn prompt_ready(settings: &AppSettings) -> bool {
    resolve_prompt_id(settings).is_some_and(|id| {
        settings
            .post_process_prompts
            .iter()
            .any(|p| p.id == id && !p.prompt.trim().is_empty())
    })
}

fn resolve_prompt_id(settings: &AppSettings) -> Option<String> {
    let routed_prompt_id = if settings.post_process_app_routes.is_empty() {
        None
    } else {
        crate::window_info::active_window_title().and_then(|title| {
            let title_l = title.to_lowercase();
            settings.post_process_app_routes.iter().find_map(|entry| {
                let (m, pid) = entry.split_once('=')?;
                let m = m.trim().to_lowercase();
                let pid = pid.trim();
                if !m.is_empty() && !pid.is_empty() && title_l.contains(&m) {
                    Some(pid.to_string())
                } else {
                    None
                }
            })
        })
    };
    routed_prompt_id.or_else(|| settings.post_process_selected_prompt_id.clone())
}

/// Kōrero 1.42: the display name of the prompt `resolve_prompt_id` picks.
fn resolve_prompt_name(settings: &AppSettings) -> Option<String> {
    let id = resolve_prompt_id(settings)?;
    settings
        .post_process_prompts
        .iter()
        .find(|prompt| prompt.id == id)
        .map(|prompt| prompt.name.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// Kōrero 1.49: ends in the cleaned text, or in the reason it did not land
/// (`CleanupFailReason`), which History keeps and the doctor reads.
pub(crate) async fn post_process_transcription(
    settings: &AppSettings,
    transcription: &str,
) -> Result<String, CleanupFailReason> {
    let provider = match settings.active_post_process_provider().cloned() {
        Some(provider) => provider,
        None => {
            debug!("Post-processing enabled but no provider is selected");
            return Err(CleanupFailReason::NotSetUp);
        }
    };

    let model = settings
        .post_process_models
        .get(&provider.id)
        .cloned()
        .unwrap_or_default();

    if model.trim().is_empty() {
        debug!(
            "Post-processing skipped because provider '{}' has no model configured",
            provider.id
        );
        return Err(CleanupFailReason::NotSetUp);
    }

    // Korero (v1.25.0, upstream cherry-pick, Handy #1537): a blank
    // transcription has nothing to clean up -- skip the LLM round-trip.
    if transcription.trim().is_empty() {
        debug!("Post-processing skipped: transcription is empty");
        return Err(CleanupFailReason::NotSetUp);
    }
    let selected_prompt_id = match resolve_prompt_id(settings) {
        Some(id) => id,
        None => {
            debug!("Post-processing skipped because no prompt is selected");
            return Err(CleanupFailReason::NotSetUp);
        }
    };

    let prompt = match settings
        .post_process_prompts
        .iter()
        .find(|prompt| prompt.id == selected_prompt_id)
    {
        Some(prompt) => prompt.prompt.clone(),
        None => {
            debug!(
                "Post-processing skipped because prompt '{}' was not found",
                selected_prompt_id
            );
            return Err(CleanupFailReason::NotSetUp);
        }
    };

    if prompt.trim().is_empty() {
        debug!("Post-processing skipped because the selected prompt is empty");
        return Err(CleanupFailReason::NotSetUp);
    }

    debug!(
        "Starting LLM post-processing with provider '{}' (model: {})",
        provider.id, model
    );

    let api_key = settings
        .post_process_api_keys
        .get(&provider.id)
        .cloned()
        .unwrap_or_default();

    // Disable reasoning for providers where post-processing rarely benefits from it.
    // - custom, ollama: top-level reasoning_effort (works for local OpenAI-compat
    //   servers; Ollama maps it to think:false). Kōrero 1.42 added ollama: see
    //   `llm_client::default_reasoning_effort`.
    // - openrouter: nested reasoning object; exclude:true also keeps reasoning text
    //   out of the response so it can't pollute structured-output JSON parsing
    let (reasoning_effort, reasoning) = match provider.id.as_str() {
        "custom" | "ollama" => (Some("none".to_string()), None),
        "openrouter" => (
            None,
            Some(crate::llm_client::ReasoningConfig {
                effort: Some("none".to_string()),
                exclude: Some(true),
            }),
        ),
        _ => (None, None),
    };

    if provider.supports_structured_output {
        debug!("Using structured outputs for provider '{}'", provider.id);

        let system_prompt = build_system_prompt(&prompt);
        let user_content = transcription.to_string();

        // Handle Apple Intelligence separately since it uses native Swift APIs
        if provider.id == APPLE_INTELLIGENCE_PROVIDER_ID {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            {
                if !apple_intelligence::check_apple_intelligence_availability() {
                    debug!(
                        "Apple Intelligence selected but not currently available on this device"
                    );
                    return Err(CleanupFailReason::NotSetUp);
                }

                let token_limit = model.trim().parse::<i32>().unwrap_or(0);
                return match apple_intelligence::process_text_with_system_prompt(
                    &system_prompt,
                    &user_content,
                    token_limit,
                ) {
                    Ok(result) => {
                        if result.trim().is_empty() {
                            debug!("Apple Intelligence returned an empty response");
                            Err(CleanupFailReason::Empty)
                        } else {
                            let result = strip_invisible_chars(&result);
                            debug!(
                                "Apple Intelligence post-processing succeeded. Output length: {} chars",
                                result.len()
                            );
                            Ok(result)
                        }
                    }
                    Err(err) => {
                        error!("Apple Intelligence post-processing failed: {}", err);
                        Err(CleanupFailReason::Other)
                    }
                };
            }

            #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
            {
                debug!("Apple Intelligence provider selected on unsupported platform");
                return Err(CleanupFailReason::NotSetUp);
            }
        }

        // Define JSON schema for transcription output
        let json_schema = serde_json::json!({
            "type": "object",
            "properties": {
                (TRANSCRIPTION_FIELD): {
                    "type": "string",
                    "description": "The cleaned and processed transcription text"
                }
            },
            "required": [TRANSCRIPTION_FIELD],
            "additionalProperties": false
        });

        match crate::llm_client::send_chat_completion_with_schema(
            &provider,
            api_key.clone(),
            &model,
            user_content,
            Some(system_prompt),
            Some(json_schema),
            reasoning_effort.clone(),
            reasoning.clone(),
            crate::ollama_chat::CallKind::Dictation,
        )
        .await
        {
            Ok(Some(content)) => {
                // Parse the JSON response to extract the transcription field
                match serde_json::from_str::<serde_json::Value>(&content) {
                    Ok(json) => {
                        if let Some(transcription_value) =
                            json.get(TRANSCRIPTION_FIELD).and_then(|t| t.as_str())
                        {
                            let result = strip_invisible_chars(transcription_value);
                            debug!(
                                "Structured output post-processing succeeded for provider '{}'. Output length: {} chars",
                                provider.id,
                                result.len()
                            );
                            return Ok(result);
                        } else {
                            error!("Structured output response missing 'transcription' field");
                            return Ok(strip_invisible_chars(&content));
                        }
                    }
                    Err(e) => {
                        error!(
                            "Failed to parse structured output JSON: {}. Returning raw content.",
                            e
                        );
                        return Ok(strip_invisible_chars(&content));
                    }
                }
            }
            Ok(None) => {
                error!("LLM API response has no content");
                return Err(CleanupFailReason::Empty);
            }
            Err(e) => {
                warn!(
                    "Structured output failed for provider '{}': {}. Falling back to legacy mode.",
                    provider.id, e
                );
                // Fall through to legacy mode below
            }
        }
    }

    // Legacy mode: Replace ${output} variable in the prompt with the actual text
    let processed_prompt = prompt.replace("${output}", transcription);
    debug!("Processed prompt length: {} chars", processed_prompt.len());

    match crate::llm_client::send_chat_completion(
        &provider,
        api_key,
        &model,
        processed_prompt,
        reasoning_effort,
        reasoning,
        crate::ollama_chat::CallKind::Dictation,
    )
    .await
    {
        Ok(Some(content)) => {
            let content = strip_invisible_chars(&content);
            debug!(
                "LLM post-processing succeeded for provider '{}'. Output length: {} chars",
                provider.id,
                content.len()
            );
            Ok(content)
        }
        Ok(None) => {
            error!("LLM API response has no content");
            Err(CleanupFailReason::Empty)
        }
        Err(e) => {
            error!(
                "LLM post-processing failed for provider '{}': {} Falling back to original transcription.",
                provider.id,
                e
            );
            Err(CleanupFailReason::classify(&e))
        }
    }
}

async fn maybe_convert_chinese_variant(
    settings: &AppSettings,
    transcription: &str,
) -> Option<String> {
    // Check if language is set to Simplified or Traditional Chinese
    let is_simplified = settings.selected_language == "zh-Hans";
    let is_traditional = settings.selected_language == "zh-Hant";

    if !is_simplified && !is_traditional {
        debug!("selected_language is not Simplified or Traditional Chinese; skipping translation");
        return None;
    }

    debug!(
        "Starting Chinese translation using OpenCC for language: {}",
        settings.selected_language
    );

    // Use OpenCC to convert based on selected language
    let config = if is_simplified {
        // Convert Traditional Chinese to Simplified Chinese
        BuiltinConfig::Tw2sp
    } else {
        // Convert Simplified Chinese to Traditional Chinese
        BuiltinConfig::S2tw
    };

    match OpenCC::from_config(config) {
        Ok(converter) => {
            let converted = converter.convert(transcription);
            debug!(
                "OpenCC translation completed. Input length: {}, Output length: {}",
                transcription.len(),
                converted.len()
            );
            Some(converted)
        }
        Err(e) => {
            error!("Failed to initialize OpenCC converter: {}. Falling back to original transcription.", e);
            None
        }
    }
}

/// Kōrero 1.45.1 (D-010): how long a dictation waits at the text cursor for its
/// clean-up before the words are pasted as spoken. Unchanged from the old 30 s
/// request limit, so a warm model behaves exactly as before; what changed is
/// that running out of this wait no longer cancels the clean-up (see
/// `ollama_chat::DICTATION_LIMIT`). Kept short on purpose: a paste that
/// arrives minutes later lands in whatever window has focus by then.
pub(crate) const CURSOR_WAIT: Duration = Duration::from_secs(30);

/// Whether the caller can wait for a clean-up for as long as it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CleanupWait {
    /// A dictation: someone is at a text cursor. Wait up to `CURSOR_WAIT`,
    /// then hand back the words as spoken and finish the clean-up later.
    AtCursor,
    /// History retry and Notes: nothing is pasted, so wait for the answer.
    UntilDone,
}

/// The outcome of one clean-up: the text, or why there is none (1.49).
pub(crate) type Cleanup = Result<String, CleanupFailReason>;

/// A task that panicked or was dropped counts as `Other`.
fn joined(r: Result<Cleanup, tauri::Error>) -> Cleanup {
    r.unwrap_or(Err(CleanupFailReason::Other))
}

/// Wait for a clean-up task as `wait` allows. `Some(outcome)` when it
/// finished, `None` when the cursor wait ran out first. Giving up here leaves
/// the task running: the handle is only borrowed.
async fn await_cleanup(
    handle: &mut tauri::async_runtime::JoinHandle<Cleanup>,
    wait: CleanupWait,
    cursor_wait: Duration,
) -> Option<Cleanup> {
    match wait {
        CleanupWait::UntilDone => Some(joined(handle.await)),
        CleanupWait::AtCursor => tokio::time::timeout(cursor_wait, handle)
            .await
            .ok()
            .map(joined),
    }
}

/// A clean-up still running when the cursor wait ran out (D-010).
pub(crate) struct LateCleanup {
    handle: tauri::async_runtime::JoinHandle<Cleanup>,
    prompt: Option<String>,
}

/// D-010: only a local Ollama clean-up can outlast the cursor wait. Every
/// other path (cloud providers, `custom`, an `ollama` entry pointing at a
/// non-Ollama server) has its own 30 s client limit (`llm_client`), so a
/// "late" result would never arrive (independent review, M1). Those wait
/// as before: their own limit bounds them.
fn can_finish_late(settings: &AppSettings) -> bool {
    settings
        .active_post_process_provider()
        .is_some_and(|p| p.id == "ollama")
}

pub(crate) struct ProcessedTranscription {
    pub final_text: String,
    pub post_processed_text: Option<String>,
    pub post_process_prompt: Option<String>,
    /// Set when `final_text` is the words as spoken because the clean-up had
    /// not finished within `CURSOR_WAIT`. Hand it to `finish_late_cleanup`.
    pub late_cleanup: Option<LateCleanup>,
    /// 1.49: why there is no cleaned text, when clean-up was asked for.
    /// `StillRunning` while a late clean-up is on its way.
    pub post_process_failure: Option<CleanupFailReason>,
}

/// D-010: let a clean-up that outlasted the cursor wait finish, and file the
/// result on the dictation's History entry (`entry_id`), which then shows the
/// cleaned text in place of "Post-processing unavailable". Never pastes: by
/// now the person may be typing somewhere else. `spoken` is the transcript the
/// clean-up read; the result is filed only while the entry still holds it.
pub(crate) fn finish_late_cleanup(
    app: &AppHandle,
    late: LateCleanup,
    entry_id: Option<i64>,
    spoken: String,
) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let started = Instant::now();
        let result = joined(late.handle.await);
        match (result, entry_id) {
            (Ok(text), Some(id)) => {
                let hm = app.state::<Arc<HistoryManager>>();
                match hm.set_late_post_process(id, text, late.prompt, &spoken) {
                    Ok(Some(_)) => log::info!(
                        "Late clean-up filed in History entry {} after a further {:?}",
                        id,
                        started.elapsed()
                    ),
                    Ok(None) => log::info!(
                        "Late clean-up for History entry {} not filed: it was cleaned, edited, \
                         re-transcribed or deleted in the meantime",
                        id
                    ),
                    Err(e) => error!("Late clean-up finished but could not be saved: {}", e),
                }
            }
            (Ok(_), None) => {
                log::info!("Late clean-up finished; this dictation has no History entry to hold it")
            }
            (Err(reason), id) => {
                warn!(
                    "Late clean-up did not finish either ({}); History keeps the words as spoken",
                    reason.as_db()
                );
                if let Some(id) = id {
                    let hm = app.state::<Arc<HistoryManager>>();
                    if let Err(e) = hm.set_post_process_failure(id, reason) {
                        error!("Could not record why the late clean-up failed: {}", e);
                    }
                }
            }
        }
    });
}

/// The text of the prompt clean-up uses (stored with the History entry): the
/// per-app routed prompt when one applies, as `post_process_transcription`
/// chooses it. Until 1.45.1 History stored the globally selected prompt even
/// when a routed one was used (review, Minor 4).
fn resolved_prompt_text(settings: &AppSettings) -> Option<String> {
    let prompt_id = resolve_prompt_id(settings)?;
    settings
        .post_process_prompts
        .iter()
        .find(|prompt| prompt.id == prompt_id)
        .map(|prompt| prompt.prompt.clone())
}

/// Characters of transcript the pre-warm leaves room for (D-010, review M2).
/// Sized so a dictation of up to about 4,000 characters (some three minutes
/// of speech) reuses the warmed model; with the default clean-up prompt that
/// is a 6,144-token context. A longer dictation asks for a bigger context,
/// and Ollama reloads the model for it.
const PREWARM_TRANSCRIPT_CHARS: usize = 4_000;

/// Kōrero 1.45.1 (D-010): start loading the local clean-up model when a
/// clean-up dictation starts, so the load (15-19 s on the test laptop, 108 s
/// when it was short of memory) runs while the person is still speaking. A
/// clean-up request that arrives during the load joins it (probe C, 23 Oct:
/// one load, answered 17.6 s after it was sent, against about 20 s cold) when
/// the context sizes match, which `PREWARM_TRANSCRIPT_CHARS` arranges for
/// dictations up to about 4,000 characters.
///
/// Ollama only: other providers have no load to hide, and a cloud provider is
/// never contacted before there is something to send. Sends no transcript
/// text. Only when the model is not loaded at all. Best-effort, never blocks.
fn prewarm_cleanup_model(app: &AppHandle) {
    let settings = get_settings(app);
    if !settings.post_process_enabled {
        return;
    }
    let Some(provider) = settings.active_post_process_provider().cloned() else {
        return;
    };
    if provider.id != "ollama" {
        return;
    }
    let model = settings
        .post_process_models
        .get(&provider.id)
        .cloned()
        .unwrap_or_default();
    if model.trim().is_empty() {
        return;
    }
    let prompt = resolved_prompt_text(&settings).unwrap_or_default();
    let prompt_tokens = crate::ollama_chat::estimate_tokens(&prompt).saturating_add(
        crate::ollama_chat::estimate_tokens(&"a".repeat(PREWARM_TRANSCRIPT_CHARS)),
    );
    tauri::async_runtime::spawn(async move {
        // Cold only: a model that is already loaded, at any context, is left
        // alone. The request itself reuses or resizes it, so a warm-up never
        // causes a reload that the dictation would not have needed.
        crate::ollama_chat::warm_if_cold(
            &provider.base_url,
            &model,
            prompt_tokens,
            crate::ollama_chat::CallKind::Dictation.num_predict(),
        )
        .await;
    });
}

pub(crate) async fn process_transcription_output(
    app: &AppHandle,
    transcription: &str,
    post_process: bool,
    wait: CleanupWait,
) -> ProcessedTranscription {
    let settings = get_settings(app);
    let mut final_text = transcription.to_string();
    let mut post_processed_text: Option<String> = None;
    let mut post_process_prompt: Option<String> = None;
    let mut late_cleanup: Option<LateCleanup> = None;
    let mut post_process_failure: Option<CleanupFailReason> = None;

    if let Some(converted_text) = maybe_convert_chinese_variant(&settings, transcription).await {
        final_text = converted_text;
    }

    // An empty transcription has nothing to clean up, and is not a failed
    // clean-up (review, 17 Nov 2026).
    if post_process && !final_text.trim().is_empty() {
        // D-010: the clean-up runs as its own task, so that giving up waiting
        // at the cursor does not cancel it. Cancelling it made Ollama abort a
        // half-finished model load (probe B, 23 Oct).
        let wait = if wait == CleanupWait::AtCursor && !can_finish_late(&settings) {
            CleanupWait::UntilDone
        } else {
            wait
        };
        let prompt_text = resolved_prompt_text(&settings);
        let task_settings = settings.clone();
        let task_text = final_text.clone();
        let mut handle = tauri::async_runtime::spawn(async move {
            post_process_transcription(&task_settings, &task_text).await
        });
        match await_cleanup(&mut handle, wait, CURSOR_WAIT).await {
            Some(Ok(processed_text)) => {
                post_processed_text = Some(processed_text.clone());
                final_text = processed_text;
                post_process_prompt = prompt_text;
            }
            Some(Err(reason)) => post_process_failure = Some(reason),
            None => {
                post_process_failure = Some(CleanupFailReason::StillRunning);
                warn!(
                    "Clean-up not finished after {} s: pasting the words as spoken; \
                     the clean-up carries on and goes to History",
                    CURSOR_WAIT.as_secs()
                );
                late_cleanup = Some(LateCleanup {
                    handle,
                    prompt: prompt_text,
                });
            }
        }
    } else if final_text != transcription {
        post_processed_text = Some(final_text.clone());
    }

    ProcessedTranscription {
        final_text,
        post_processed_text,
        post_process_prompt,
        late_cleanup,
        post_process_failure,
    }
}

/// Where a dictation's samples come from.
enum Speech {
    /// The recording that is being stopped now.
    Recorder,
    /// Kōrero 1.60: one that was cancelled, and is being brought back.
    Held { samples: Vec<f32>, can_paste: bool },
}

impl ShortcutAction for TranscribeAction {
    fn start(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        let start_time = Instant::now();
        debug!("TranscribeAction::start called for binding: {}", binding_id);

        // Korero (v1.13.0) korero-meeting-guard: ignore dictation shortcuts while
        // a meeting is being recorded so the two capture paths cannot fight over
        // the microphone.
        if crate::meeting::is_meeting_active() {
            log::warn!("Dictation shortcut ignored: a meeting is being recorded.");
            utils::show_overlay_notice(app, "notice-in-meeting", 2500);
            return;
        }

        // Load model in the background
        let tm = app.state::<Arc<TranscriptionManager>>();
        let rm = app.state::<Arc<AudioRecordingManager>>();

        // Load ASR model and VAD model in parallel
        tm.initiate_model_load();
        let rm_clone = Arc::clone(&rm);
        std::thread::spawn(move || {
            if let Err(e) = rm_clone.preload_vad() {
                debug!("VAD pre-load failed: {}", e);
            }
        });

        let binding_id = binding_id.to_string();
        // Kōrero 1.61: the pill first, then the microphone, then the tray. Changing
        // the tray icon and menu waits on the window thread, which can be busy just
        // after Kōrero opens; showing the pill doesn't. (The late first dictation,
        // B-160-05, was the voice detector, not the tray: see `VadSlot`.) The pill
        // says "Starting…" until the first sound arrives.
        show_recording_overlay(app);

        // Get the microphone mode to determine audio feedback timing
        let settings = get_settings(app);
        let is_always_on = settings.always_on_microphone;
        debug!("Microphone mode - always_on: {}", is_always_on);

        let mut recording_error: Option<String> = None;
        let mic_started_at = Instant::now();
        if is_always_on {
            // Always-on mode: start, play audio feedback, then apply mute after sound finishes
            debug!("Always-on mode: Starting recording, then audio feedback");
            // Kōrero 1.60: started first. It can wait for the last dictation to let go,
            // and a mute that lands before it has begun is not applied.
            match rm.try_start_recording(&binding_id) {
                Ok(()) => {
                    let rm_clone = Arc::clone(&rm);
                    let app_clone = app.clone();
                    // The blocking helper exits immediately if audio feedback is disabled,
                    // so we can always reuse this thread to ensure mute happens right after playback.
                    std::thread::spawn(move || {
                        play_feedback_sound_blocking(&app_clone, SoundType::Start);
                        rm_clone.apply_mute();
                    });
                }
                Err(e) => {
                    debug!("Recording failed: {}", e);
                    recording_error = Some(e);
                }
            }
        } else {
            // On-demand mode: Start recording first, then play audio feedback, then apply mute
            // This allows the microphone to be activated before playing the sound
            debug!("On-demand mode: Starting recording first, then audio feedback");
            let recording_start_time = Instant::now();
            match rm.try_start_recording(&binding_id) {
                Ok(()) => {
                    debug!("Recording started in {:?}", recording_start_time.elapsed());
                    // Small delay to ensure microphone stream is active
                    let app_clone = app.clone();
                    let rm_clone = Arc::clone(&rm);
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                        debug!("Handling delayed audio feedback/mute sequence");
                        // Helper handles disabled audio feedback by returning early, so we reuse it
                        // to keep mute sequencing consistent in every mode.
                        play_feedback_sound_blocking(&app_clone, SoundType::Start);
                        rm_clone.apply_mute();
                    });
                }
                Err(e) => {
                    debug!("Failed to start recording: {}", e);
                    recording_error = Some(e);
                }
            }
        }

        let mic_ms = mic_started_at.elapsed().as_millis();

        if recording_error.is_none() {
            let tray_started_at = Instant::now();
            change_tray_icon(app, TrayIconState::Recording);
            log_start_phases(
                start_time.elapsed().as_millis(),
                mic_ms,
                tray_started_at.elapsed().as_millis(),
            );
            // Dynamically register the cancel shortcut in a separate task to avoid deadlock
            shortcut::register_cancel_shortcut(app);
            // Kōrero 1.60: the chosen microphone isn't there, so say which one is in use.
            if let Some(name) = rm.stand_in_microphone() {
                utils::show_microphone_on_pill(app, &name);
            }
            // Kōrero 1.45.1 (D-010): load the clean-up model while they speak.
            if self.post_process {
                prewarm_cleanup_model(app);
            }
        } else {
            // Starting failed (for example due to blocked microphone permissions).
            // Revert UI state so we don't stay stuck in the recording overlay.
            change_tray_icon(app, TrayIconState::Idle);
            if let Some(err) = recording_error {
                let error_type = if is_microphone_access_denied(&err) {
                    "microphone_permission_denied"
                } else if is_no_input_device_error(&err) {
                    "no_input_device"
                } else {
                    "unknown"
                };
                // Kōrero 1.42: the two causes you can fix get a notice on the
                // pill with a Fix button; anything else just clears it.
                match error_type {
                    "no_input_device" => utils::show_overlay_notice(app, "notice-no-mic", 7000),
                    "microphone_permission_denied" => {
                        utils::show_overlay_notice(app, "notice-mic-denied", 7000)
                    }
                    // Kōrero 1.60: every failure to start is said on the pill.
                    _ if err == crate::managers::audio::ALREADY_RECORDING => {
                        utils::show_overlay_notice(app, "notice-note-recording", 3000)
                    }
                    _ => utils::show_overlay_notice(app, "notice-no-start", 7000),
                }
                let _ = app.emit(
                    "recording-error",
                    RecordingErrorEvent {
                        error_type: error_type.to_string(),
                        detail: Some(err),
                    },
                );
            }
        }

        debug!(
            "TranscribeAction::start completed in {:?}",
            start_time.elapsed()
        );
    }

    fn stop(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        // Unregister the cancel shortcut when transcription stops
        shortcut::unregister_cancel_shortcut(app);
        // First, so the start sound's delayed mute can't land after the unmute below,
        // and a dictation pressed straight after waits for this one to let go.
        app.state::<Arc<AudioRecordingManager>>()
            .request_stop(binding_id);
        self.finish(app, binding_id, Speech::Recorder);
    }

    fn undo_cancel(&self, app: &AppHandle, binding_id: &str, samples: Vec<f32>, can_paste: bool) {
        info!("Bringing back the cancelled dictation");
        // Cancelling may have unloaded the model.
        app.state::<Arc<TranscriptionManager>>().initiate_model_load();
        self.finish(app, binding_id, Speech::Held { samples, can_paste });
    }
}

impl TranscribeAction {
    /// Turn speech into words at the cursor, and file it in History.
    fn finish(&self, app: &AppHandle, binding_id: &str, speech: Speech) {
        let stop_time = Instant::now();
        debug!("TranscribeAction::stop called for binding: {}", binding_id);

        let ah = app.clone();
        let rm = Arc::clone(&app.state::<Arc<AudioRecordingManager>>());
        let tm = Arc::clone(&app.state::<Arc<TranscriptionManager>>());
        let hm = Arc::clone(&app.state::<Arc<HistoryManager>>());

        change_tray_icon(app, TrayIconState::Transcribing);
        show_transcribing_overlay(app);

        // Unmute before playing audio feedback so the stop sound is audible
        rm.remove_mute();

        // Play audio feedback for recording stop
        play_feedback_sound(app, SoundType::Stop);

        let binding_id = binding_id.to_string(); // Clone binding_id for the async task
        let post_process = self.post_process;
        // Kōrero 1.59 (N1): from here until the words are out, a background
        // rebuild leaves the speech engine to this dictation.
        let waiting = crate::managers::engine_slot::PersonWaiting::new();
        let window = crate::window_info::foreground_window();
        let can_paste = !matches!(speech, Speech::Held { can_paste: false, .. });
        let cancels = utils::cancel_count();
        let cancelled = move || utils::cancel_count() != cancels;

        tauri::async_runtime::spawn(async move {
            let _guard = FinishGuard(ah.clone());
            debug!(
                "Starting async transcription task for binding: {}",
                binding_id
            );

            let stop_recording_time = Instant::now();
            let speech = match speech {
                Speech::Recorder => rm
                    .stop_recording(&binding_id)
                    .map(|samples| (samples, rm.take_microphone_lost())),
                Speech::Held { samples, .. } => Some((samples, false)),
            };
            if let Some((samples, mic_lost)) = speech {
                debug!(
                    "Recording stopped and samples retrieved in {:?}, sample count: {}",
                    stop_recording_time.elapsed(),
                    samples.len()
                );

                if samples.is_empty() {
                    info!("Recording produced no speech (microphone lost: {mic_lost})");
                    let (kind, ms) = no_words_notice(mic_lost);
                    utils::show_overlay_notice(&ah, kind, ms);
                    change_tray_icon(&ah, TrayIconState::Idle);
                } else {
                    // Save WAV concurrently with transcription
                    let sample_count = samples.len();
                    let file_name = format!("handy-{}.wav", chrono::Utc::now().timestamp());
                    let wav_path = hm.recordings_dir().join(&file_name);
                    let wav_path_for_verify = wav_path.clone();
                    let samples_for_wav = samples.clone();
                    let wav_handle = tauri::async_runtime::spawn_blocking(move || {
                        crate::audio_toolkit::save_wav_file(&wav_path, &samples_for_wav)
                    });

                    // Transcribe concurrently with WAV save
                    let transcription_time = Instant::now();
                    // Off the async threads: it can wait for other work to finish.
                    let transcription_result =
                        tauri::async_runtime::spawn_blocking(move || tm.transcribe(samples))
                            .await
                            .unwrap_or_else(|e| Err(anyhow::anyhow!("transcription stopped: {e}")));
                    drop(waiting);
                    let post_process = post_process && !cancelled();

                    // Await WAV save and verify
                    let wav_saved = match wav_handle.await {
                        Ok(Ok(())) => {
                            match crate::audio_toolkit::verify_wav_file(
                                &wav_path_for_verify,
                                sample_count,
                            ) {
                                Ok(()) => true,
                                Err(e) => {
                                    error!("WAV verification failed: {}", e);
                                    false
                                }
                            }
                        }
                        Ok(Err(e)) => {
                            error!("Failed to save WAV file: {}", e);
                            false
                        }
                        Err(e) => {
                            error!("WAV save task panicked: {}", e);
                            false
                        }
                    };

                    match transcription_result {
                        Ok(transcription) => {
                            // Kōrero 1.43 (SEC-143-06): the length only. The log
                            // file ends up attached to bug reports; dictations
                            // don't belong in it.
                            debug!(
                                "Transcription completed in {:?} ({} chars)",
                                transcription_time.elapsed(),
                                transcription.chars().count()
                            );

                            // Kōrero 1.51: known addresses (dictation only).
                            let (transcription, heard) = snap_dictation(&ah, transcription);

                            if post_process {
                                let prompt_name = resolve_prompt_name(&get_settings(&ah));
                                show_processing_overlay(&ah, prompt_name);
                            }
                            let mut processed = process_transcription_output(
                                &ah,
                                &transcription,
                                post_process,
                                CleanupWait::AtCursor,
                            )
                            .await;

                            // Save to history if WAV was saved
                            let mut entry_id: Option<i64> = None;
                            let spoken = transcription.clone();
                            let (history_text, history_processed) = history_texts(
                                heard,
                                transcription,
                                processed.post_processed_text.clone(),
                                post_process,
                            );
                            if wav_saved {
                                match hm.save_entry(
                                    file_name,
                                    history_text,
                                    post_process,
                                    history_processed,
                                    processed.post_process_prompt.clone(),
                                    processed.post_process_failure,
                                ) {
                                    Ok(entry) => entry_id = Some(entry.id),
                                    Err(err) => error!("Failed to save history entry: {}", err),
                                }
                            }
                            // D-010: a clean-up that outlasted the cursor wait
                            // finishes in the background and files itself on
                            // the History entry just saved.
                            // The pill mentions History only when there is an
                            // entry for the clean-up to land on (review, Minor 1).
                            let cleanup_late =
                                processed.late_cleanup.is_some() && entry_id.is_some();
                            if let Some(late) = processed.late_cleanup.take() {
                                finish_late_cleanup(&ah, late, entry_id, spoken);
                            }

                            if cancelled() {
                                info!("Dictation cancelled before it was pasted; kept in History");
                                utils::hide_recording_overlay(&ah);
                                change_tray_icon(&ah, TrayIconState::Idle);
                            } else if processed.final_text.is_empty() {
                                let (kind, ms) = no_words_notice(mic_lost);
                                utils::show_overlay_notice(&ah, kind, ms);
                                change_tray_icon(&ah, TrayIconState::Idle);
                            } else if !can_paste
                                || moved_on(
                                    stop_time.elapsed(),
                                    window,
                                    crate::window_info::foreground_window(),
                                )
                            {
                                // Never pasted from here on, even if the copy fails. On the
                                // main thread, so it can't land in the middle of a paste.
                                let (ah2, text) = (ah.clone(), processed.final_text);
                                let in_history = entry_id.is_some();
                                let run = ah.run_on_main_thread(move || {
                                    let copied = crate::clipboard::leave_late_words(&ah2, &text);
                                    info!("Dictation not pasted, its window had changed (late or undone): {copied:?}");
                                    let (kind, ms) = late_notice(copied.is_ok(), in_history);
                                    utils::show_overlay_notice(&ah2, kind, ms);
                                    change_tray_icon(&ah2, TrayIconState::Idle);
                                });
                                if let Err(e) = run {
                                    error!("Could not leave late words on the clipboard: {e:?}");
                                    utils::hide_recording_overlay(&ah);
                                    change_tray_icon(&ah, TrayIconState::Idle);
                                }
                            } else {
                                let ah_clone = ah.clone();
                                let paste_time = Instant::now();
                                let final_text = processed.final_text;
                                // Kōrero 1.61: for the tick on the pill once they are in.
                                let words = final_text.split_whitespace().count();
                                // Kōrero 1.42: kept so a failed paste never loses the words.
                                let fallback_text = final_text.clone();
                                ah.run_on_main_thread(move || {
                                    match utils::paste(final_text, ah_clone.clone()) {
                                        Ok(()) => {
                                            debug!(
                                                "Text pasted successfully in {:?}",
                                                paste_time.elapsed()
                                            );
                                            match after_paste_notice(mic_lost, cleanup_late) {
                                                Some((kind, ms)) => {
                                                    utils::show_overlay_notice(&ah_clone, kind, ms)
                                                }
                                                None => utils::show_overlay_done(&ah_clone, words),
                                            }
                                        }
                                        Err(e) => {
                                            error!("Failed to paste transcription: {}", e);
                                            // Put the text on the clipboard and say so on the
                                            // pill, which is what you are looking at; the main
                                            // window is usually hidden in the tray.
                                            let copied = crate::clipboard::leave_on_clipboard(
                                                &ah_clone,
                                                &fallback_text,
                                            )
                                            .is_ok();
                                            let _ = ah_clone.emit("paste-error", copied);
                                            if copied {
                                                utils::show_overlay_notice(
                                                    &ah_clone,
                                                    "notice-paste-copied",
                                                    3500,
                                                );
                                            } else {
                                                utils::hide_recording_overlay(&ah_clone);
                                            }
                                        }
                                    }
                                    change_tray_icon(&ah_clone, TrayIconState::Idle);
                                })
                                .unwrap_or_else(|e| {
                                    error!("Failed to run paste on main thread: {:?}", e);
                                    utils::hide_recording_overlay(&ah);
                                    change_tray_icon(&ah, TrayIconState::Idle);
                                });
                            }
                        }
                        Err(err) => {
                            error!("Dictation could not be transcribed: {}", err);
                            // Save entry with empty text so user can retry
                            let in_history = wav_saved
                                && match hm.save_entry(
                                    file_name,
                                    String::new(),
                                    post_process,
                                    None,
                                    None,
                                    None,
                                ) {
                                    Ok(_) => true,
                                    Err(e) => {
                                        error!("Failed to save failed history entry: {}", e);
                                        false
                                    }
                                };
                            if cancelled() {
                                utils::hide_recording_overlay(&ah);
                            } else {
                                utils::show_overlay_notice(&ah, failed_notice(in_history), 6000);
                            }
                            change_tray_icon(&ah, TrayIconState::Idle);
                        }
                    }
                }
            } else {
                debug!("No samples retrieved from recording stop");
                utils::hide_recording_overlay(&ah);
                change_tray_icon(&ah, TrayIconState::Idle);
            }
        });

        debug!(
            "TranscribeAction::stop completed in {:?}",
            stop_time.elapsed()
        );
    }
}

// Cancel Action
struct CancelAction;

impl ShortcutAction for CancelAction {
    fn start(&self, app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        utils::cancel_current_operation(app);
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        // Nothing to do on stop for cancel
    }
}

// Test Action
struct TestAction;

impl ShortcutAction for TestAction {
    fn start(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str) {
        log::info!(
            "Shortcut ID '{}': Started - {} (App: {})", // Changed "Pressed" to "Started" for consistency
            binding_id,
            shortcut_str,
            app.package_info().name
        );
    }

    fn stop(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str) {
        log::info!(
            "Shortcut ID '{}': Stopped - {} (App: {})", // Changed "Released" to "Stopped" for consistency
            binding_id,
            shortcut_str,
            app.package_info().name
        );
    }
}

// Static Action Map
pub static ACTION_MAP: Lazy<HashMap<String, Arc<dyn ShortcutAction>>> = Lazy::new(|| {
    let mut map = HashMap::new();
    map.insert(
        "transcribe".to_string(),
        Arc::new(TranscribeAction {
            post_process: false,
        }) as Arc<dyn ShortcutAction>,
    );
    // Korero (v1.14.1): one-handed alternative dictation shortcut -- the
    // exact same action as "transcribe", under its own rebindable binding.
    map.insert(
        "transcribe_alt".to_string(),
        Arc::new(TranscribeAction {
            post_process: false,
        }) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "transcribe_with_post_process".to_string(),
        Arc::new(TranscribeAction { post_process: true }) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "cancel".to_string(),
        Arc::new(CancelAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "test".to_string(),
        Arc::new(TestAction) as Arc<dyn ShortcutAction>,
    );
    map
});

#[cfg(test)]
mod notice_tests {
    use super::*;

    /// Kōrero 1.61: the timed starts on Legion search the log for this line.
    #[test]
    fn a_start_says_where_its_time_went() {
        assert_eq!(
            start_phases_line(5200, 40, 5100),
            "Dictation started in 5200 ms (microphone 40 ms, tray 5100 ms)"
        );
    }

    #[test]
    fn a_failed_dictation_points_to_history_only_when_it_is_there() {
        assert_eq!(failed_notice(true), "notice-failed-saved");
        assert_eq!(failed_notice(false), "notice-failed");
    }

    #[test]
    fn late_words_are_copied_when_the_person_has_moved_on() {
        let s = std::time::Duration::from_secs;
        assert!(super::moved_on(s(60), Some(1), Some(2)));
        assert!(super::moved_on(s(60), Some(1), None));
        assert!(!super::moved_on(s(60), Some(1), Some(1)), "still there");
        assert!(!super::moved_on(s(3), Some(1), Some(2)), "as quick as ever: pasted as before");
        assert!(!super::moved_on(s(60), None, Some(2)), "unknown: pasted as before");
        assert_eq!(super::late_notice(true, true).0, "notice-late-copied");
        assert_eq!(super::late_notice(false, true).0, "notice-failed-saved", "not copied: said");
    }

    #[test]
    fn a_lost_microphone_is_said_before_a_late_clean_up() {
        assert_eq!(after_paste_notice(false, false), None);
        assert_eq!(after_paste_notice(false, true).unwrap().0, "notice-cleanup-late");
        assert_eq!(after_paste_notice(true, true).unwrap().0, "notice-mic-lost");
    }

    /// Every notice the backend can send has a line on the pill: an unknown
    /// kind shows an empty one.
    #[test]
    fn the_pill_knows_every_notice() {
        let pill = include_str!("../../src/overlay/RecordingOverlay.tsx");
        let here = include_str!("actions.rs");
        let mut kinds = 0;
        for part in here.split("\"notice-").skip(1) {
            let kind = part.split('"').next().unwrap();
            if kind.is_empty() || !kind.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
                continue;
            }
            kinds += 1;
            assert!(pill.contains(&format!("\"notice-{kind}\"")), "notice-{kind}");
        }
        assert!(kinds > 8);
    }
}

#[cfg(test)]
mod cleanup_wait_tests {
    use super::*;

    fn slow_cleanup(after_ms: u64) -> tauri::async_runtime::JoinHandle<Cleanup> {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(after_ms)).await;
            Ok("Cleaned.".to_string())
        })
    }

    /// A clean-up that answers inside the cursor wait is used as before.
    #[test]
    fn a_quick_clean_up_is_used_at_the_cursor() {
        tauri::async_runtime::block_on(async {
            let mut h = slow_cleanup(10);
            let got = await_cleanup(&mut h, CleanupWait::AtCursor, Duration::from_secs(5)).await;
            assert_eq!(got, Some(Ok("Cleaned.".to_string())));
        });
    }

    /// D-010, the property the fix rests on: running out of the cursor wait
    /// hands back control but does not cancel the clean-up, which still
    /// finishes and can be filed in History (cancelling it made Ollama abort
    /// its half-finished model load, probe B, 23 Oct 2026).
    #[test]
    fn giving_up_at_the_cursor_does_not_cancel_the_clean_up() {
        tauri::async_runtime::block_on(async {
            let mut h = slow_cleanup(300);
            let started = Instant::now();
            let got = await_cleanup(&mut h, CleanupWait::AtCursor, Duration::from_millis(50)).await;
            assert_eq!(got, None, "the cursor wait must run out first");
            assert!(started.elapsed() < Duration::from_millis(250));
            assert_eq!(joined(h.await), Ok("Cleaned.".to_string()));
        });
    }

    /// History retry and Notes have nobody at a cursor: they wait it out.
    #[test]
    fn until_done_waits_past_the_cursor_limit() {
        tauri::async_runtime::block_on(async {
            let mut h = slow_cleanup(120);
            let got =
                await_cleanup(&mut h, CleanupWait::UntilDone, Duration::from_millis(10)).await;
            assert_eq!(got, Some(Ok("Cleaned.".to_string())));
        });
    }

    /// A failed clean-up is reported as finished with its reason, not as late.
    #[test]
    fn a_failed_clean_up_is_not_late() {
        tauri::async_runtime::block_on(async {
            let mut h: tauri::async_runtime::JoinHandle<Cleanup> =
                tauri::async_runtime::spawn(async { Err(CleanupFailReason::ModelMissing) });
            let got = await_cleanup(&mut h, CleanupWait::AtCursor, Duration::from_secs(5)).await;
            assert_eq!(got, Some(Err(CleanupFailReason::ModelMissing)));
        });
    }

    /// 1.49: a clean-up task that panics is `Other`, never a silent `None`.
    #[test]
    fn a_panicked_clean_up_is_other() {
        tauri::async_runtime::block_on(async {
            let mut h: tauri::async_runtime::JoinHandle<Cleanup> =
                tauri::async_runtime::spawn(async { panic!("boom") });
            let got = await_cleanup(&mut h, CleanupWait::UntilDone, Duration::from_secs(5)).await;
            assert_eq!(got, Some(Err(CleanupFailReason::Other)));
        });
    }

    /// 1.49: clean-up that is on but not set up says so, and never calls out.
    #[test]
    fn clean_up_with_no_model_is_not_set_up() {
        tauri::async_runtime::block_on(async {
            let mut s = crate::settings::get_default_settings();
            s.post_process_provider_id = "ollama".to_string();
            s.post_process_models
                .insert("ollama".to_string(), String::new());
            assert_eq!(
                post_process_transcription(&s, "kia ora").await,
                Err(CleanupFailReason::NotSetUp)
            );
        });
    }

    /// Review M1: only a local Ollama clean-up may finish late; every other
    /// provider has its own 30 s limit, so it is waited for as before.
    #[test]
    fn only_ollama_clean_up_may_finish_late() {
        let mut s = crate::settings::get_default_settings();
        for (id, late) in [("ollama", true), ("custom", false), ("openai", false)] {
            s.post_process_provider_id = id.to_string();
            assert_eq!(can_finish_late(&s), late, "{id}");
        }
    }

    #[test]
    fn the_prewarm_leaves_room_for_a_dictation() {
        // Default clean-up prompt plus PREWARM_TRANSCRIPT_CHARS must land on a
        // context that holds a 4,000-character dictation, so it is reused.
        let s = crate::settings::get_default_settings();
        let template = s
            .post_process_prompts
            .iter()
            .map(|p| p.prompt.chars().count())
            .max()
            .unwrap_or(0);
        let warm = crate::ollama_chat::estimate_tokens(&"a".repeat(template))
            + crate::ollama_chat::estimate_tokens(&"a".repeat(PREWARM_TRANSCRIPT_CHARS));
        let need = crate::ollama_chat::estimate_tokens(&"a".repeat(template + 4_000));
        let (warm_ctx, _) =
            crate::ollama_chat::choose_num_ctx(warm, 1_500, None).expect("warm context");
        let (used_ctx, _) =
            crate::ollama_chat::choose_num_ctx(need, 1_500, Some(warm_ctx)).expect("call");
        assert_eq!(used_ctx, warm_ctx, "the dictation would reload the model");
    }

    #[test]
    fn the_cursor_wait_is_unchanged() {
        assert_eq!(CURSOR_WAIT, Duration::from_secs(30));
        assert!(crate::ollama_chat::DICTATION_LIMIT > CURSOR_WAIT * 5);
    }
}

/// Kōrero 1.51: a misheard email address in a dictation becomes the user's own known one
/// ("nick@kite.co.nz" → their address). Dictation only: meetings, notes and imports are other
/// people's words, so they never reach this. The address corrections the user taught in History
/// apply here too, and only here (`corrections::apply_corrections` skips them). Returns the text
/// to use and, when anything was replaced, the words as heard.
pub(crate) fn snap_dictation(app: &AppHandle, text: String) -> (String, Option<String>) {
    let s = get_settings(app);
    let taught: Vec<(String, String)> = s
        .transcript_corrections
        .iter()
        .filter(|c| crate::corrections::is_address_correction(c))
        .map(|c| (c.wrong.clone(), c.right.clone()))
        .collect();
    let known: &[String] = if s.written_forms_enabled {
        &s.known_addresses
    } else {
        &[]
    };
    let (snapped, n) = crate::audio_toolkit::snap_addresses(&text, known, &taught);
    if n > 0 {
        info!("known addresses: replaced {n} misheard address(es)");
    }
    // Kōrero 1.52 (B14): mishearings learnt from the user's own corrections in History
    // (`learning.rs`). Dictation only, like the addresses above, and never inside an address.
    let rules = if s.learning_enabled {
        crate::learning::active_rules(&s.learned_pairs)
    } else {
        Vec::new()
    };
    let out = crate::learning::apply(&snapped, &rules);
    if out != snapped {
        info!("learning: applied a learnt correction");
    }
    if out == text {
        return (text, None);
    }
    (out, Some(text))
}

/// What History stores for a dictation: (`transcription_text`, `post_processed_text`). When an
/// address was replaced, the words as heard are the original and the replaced text (or the
/// clean-up made from it) is shown, so "Show original" reveals the change. A clean-up that was
/// asked for and failed leaves the replaced text as the original, as it was pasted (D-010).
pub(crate) fn history_texts(
    heard: Option<String>,
    text: String,
    post_processed: Option<String>,
    post_process: bool,
) -> (String, Option<String>) {
    match (heard, post_processed) {
        (Some(h), Some(p)) => (h, Some(p)),
        (Some(h), None) if !post_process => (h, Some(text)),
        (_, p) => (text, p),
    }
}

#[cfg(test)]
mod history_texts_tests {
    use super::history_texts;

    #[test]
    fn heard_words_are_kept_as_the_original() {
        let s = |x: &str| x.to_string();
        // Nothing replaced: unchanged behaviour.
        assert_eq!(history_texts(None, s("a"), None, false), (s("a"), None));
        assert_eq!(
            history_texts(None, s("a"), Some(s("A.")), true),
            (s("a"), Some(s("A.")))
        );
        // Replaced, no clean-up: heard is the original, the replaced text is shown.
        assert_eq!(
            history_texts(Some(s("h")), s("a"), None, false),
            (s("h"), Some(s("a")))
        );
        // Replaced, clean-up worked: heard is still the original (independent review, 1.51).
        assert_eq!(
            history_texts(Some(s("h")), s("a"), Some(s("A.")), true),
            (s("h"), Some(s("A.")))
        );
        // Replaced, clean-up failed: what was pasted stays the original.
        assert_eq!(
            history_texts(Some(s("h")), s("a"), None, true),
            (s("a"), None)
        );
    }
}
