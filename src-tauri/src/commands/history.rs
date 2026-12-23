use crate::actions::process_transcription_output;
use crate::managers::{
    history::{HistoryManager, PaginatedHistory},
    transcription::TranscriptionManager,
};
use std::sync::Arc;
use tauri::{AppHandle, State};

#[tauri::command]
#[specta::specta]
pub async fn get_history_entries(
    _app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    cursor: Option<i64>,
    limit: Option<usize>,
) -> Result<PaginatedHistory, String> {
    history_manager
        .get_history_entries(cursor, limit)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn toggle_history_entry_saved(
    caller: tauri::Window,
    _app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    id: i64,
) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    history_manager
        .toggle_saved_status(id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn get_audio_file_path(
    _app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    file_name: String,
) -> Result<String, String> {
    let path = history_manager.get_audio_file_path(&file_name);
    path.to_str()
        .ok_or_else(|| "Invalid file path".to_string())
        .map(|s| s.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_history_entry(
    caller: tauri::Window,
    _app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    id: i64,
) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    history_manager
        .delete_entry(id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn retry_history_entry_transcription(
    caller: tauri::Window,
    app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    transcription_manager: State<'_, Arc<TranscriptionManager>>,
    id: i64,
) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    let entry = history_manager
        .get_entry_by_id(id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("History entry {} not found", id))?;

    let audio_path = history_manager.get_audio_file_path(&entry.file_name);
    let samples = crate::audio_toolkit::read_wav_samples(&audio_path)
        .map_err(|e| format!("Failed to load audio: {}", e))?;

    if samples.is_empty() {
        return Err("Recording has no audio samples".to_string());
    }

    // Kōrero 1.59: someone is watching for this, so a rebuild lets it go first.
    let _waiting = crate::managers::engine_slot::PersonWaiting::new();
    transcription_manager.initiate_model_load();

    let tm = Arc::clone(&transcription_manager);
    let transcription = tauri::async_runtime::spawn_blocking(move || tm.transcribe(samples))
        .await
        .map_err(|e| format!("Transcription task panicked: {}", e))?
        .map_err(|e| e.to_string())?;
    drop(_waiting);

    if transcription.is_empty() {
        return Err("Recording contains no speech".to_string());
    }
    // Kōrero 1.51: a History entry is a dictation, so known addresses apply as they did when it
    // was first dictated, and the words as heard stay the original.
    let (transcription, heard) = crate::actions::snap_dictation(&app, transcription);

    let processed = process_transcription_output(
        &app,
        &transcription,
        entry.post_process_requested,
        crate::actions::CleanupWait::UntilDone,
    )
    .await;
    let (transcription, post_processed_text) = crate::actions::history_texts(
        heard,
        transcription,
        processed.post_processed_text,
        entry.post_process_requested,
    );
    history_manager
        .update_transcription(
            id,
            transcription,
            post_processed_text,
            processed.post_process_prompt,
            processed.post_process_failure,
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn update_history_limit(
    caller: tauri::Window,
    app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    limit: usize,
) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    let mut settings = crate::settings::get_settings(&app);
    settings.history_limit = limit;
    crate::settings::write_settings(&app, settings);

    history_manager
        .cleanup_old_entries()
        .map_err(|e| e.to_string())?;

    Ok(())
}

/// Kōrero 1.60: search every dictation in History, not only the ones on screen.
#[tauri::command]
#[specta::specta]
pub async fn search_history_entries(
    caller: tauri::Window,
    history_manager: State<'_, Arc<HistoryManager>>,
    query: String,
) -> Result<Vec<crate::managers::history::HistoryEntry>, String> {
    crate::commands::require_main_window(&caller)?;
    history_manager
        .search_entries(&query, 200)
        .map_err(|e| e.to_string())
}

/// Kōrero 1.60: how many days words stay in History after their recording has gone
/// (0 is for good), or `None` to delete both together as before 1.60.
#[tauri::command]
#[specta::specta]
pub async fn set_history_words_days(
    caller: tauri::Window,
    app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    days: Option<u32>,
) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    let mut settings = crate::settings::get_settings(&app);
    keep_words(&mut settings, days);
    crate::settings::write_settings(&app, settings);
    history_manager
        .cleanup_old_entries()
        .map_err(|e| e.to_string())
}

fn keep_words(settings: &mut crate::settings::AppSettings, days: Option<u32>) {
    use crate::settings::{default_history_limit, RecordingRetentionPeriod, NEW_HISTORY_LIMIT};
    // The first yes also brings the old default of 5 recordings up to the new one. A
    // number the person has chosen since stays.
    if !settings.history_words_asked
        && days.is_some()
        && settings.recording_retention_period == RecordingRetentionPeriod::PreserveLimit
        && settings.history_limit == default_history_limit()
    {
        settings.history_limit = NEW_HISTORY_LIMIT;
    }
    settings.history_words_days = days;
    settings.history_words_asked = true;
}

#[tauri::command]
#[specta::specta]
pub async fn update_recording_retention_period(
    caller: tauri::Window,
    app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    period: String,
) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    use crate::settings::RecordingRetentionPeriod;

    let retention_period = match period.as_str() {
        "never" => RecordingRetentionPeriod::Never,
        "preserve_limit" => RecordingRetentionPeriod::PreserveLimit,
        "days3" => RecordingRetentionPeriod::Days3,
        "weeks2" => RecordingRetentionPeriod::Weeks2,
        "months3" => RecordingRetentionPeriod::Months3,
        _ => return Err(format!("Invalid retention period: {}", period)),
    };

    let mut settings = crate::settings::get_settings(&app);
    settings.recording_retention_period = retention_period;
    crate::settings::write_settings(&app, settings);

    history_manager
        .cleanup_old_entries()
        .map_err(|e| e.to_string())?;

    Ok(())
}

// ---------------------------------------------------------------------------
// Kōrero (v1.40.0, M5 / backlog T7): "Tidy te reo" — run the `korero_reo_blend`
// post-processing prompt on ONE history entry, on demand, against a LOOPBACK
// Ollama only. Never changes the post-process default; never reads the
// enablement flag; the original transcription is preserved.
// ---------------------------------------------------------------------------

/// SEC-02: "local" must be a property of the URL, not of the provider's
/// `is_local_provider` flag (the Ollama base URL is user-editable). Only a
/// loopback host qualifies.
pub(crate) fn is_loopback_url(base_url: &str) -> bool {
    // Kōrero 1.46: URL parsers read a backslash as a slash, so in
    // `http://evil.example\@localhost/v1` the host is evil.example. No local
    // address needs one; refuse rather than guess.
    if base_url.contains('\\') {
        return false;
    }
    let without_scheme = base_url
        .trim()
        .strip_prefix("http://")
        .or_else(|| base_url.trim().strip_prefix("https://"))
        .unwrap_or(base_url.trim());
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    // Kōrero 1.43 (refuter DEF-01): `http://localhost:11434@evil.example/v1`
    // goes to evil.example: everything before the last '@' is userinfo.
    let host_port = authority.rsplit('@').next().unwrap_or("");
    // Strip an IPv6 bracket form or a trailing :port.
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host_port
            .rsplit_once(':')
            .map(|(h, _)| h)
            .unwrap_or(host_port)
    };
    let host = host.to_ascii_lowercase();
    host == "localhost" || host == "127.0.0.1" || host == "::1"
}

pub const REO_BLEND_PROMPT_ID: &str = "korero_reo_blend";

#[tauri::command]
#[specta::specta]
pub async fn tidy_history_entry_reo(
    caller: tauri::Window,
    app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
    id: i64,
) -> Result<crate::managers::history::HistoryEntry, String> {
    crate::commands::require_main_window(&caller)?;
    let settings = crate::settings::get_settings(&app);

    // The prompt is looked up by id even when post-processing is off.
    let prompt = settings
        .post_process_prompts
        .iter()
        .find(|p| p.id == REO_BLEND_PROMPT_ID)
        .cloned()
        .ok_or_else(|| {
            "The 'NZ English + te reo Māori' prompt is not present in settings".to_string()
        })?;

    // Loopback Ollama only (SEC-02).
    let provider = settings
        .post_process_providers
        .iter()
        .find(|p| p.id == "ollama")
        .cloned()
        .ok_or_else(|| "Ollama provider is not configured".to_string())?;
    if !is_loopback_url(&provider.base_url) {
        return Err(format!(
            "Tidy te reo only runs against a local (loopback) Ollama; the configured URL is {}",
            provider.base_url
        ));
    }
    let model = settings
        .post_process_models
        .get("ollama")
        .cloned()
        .filter(|m| !m.is_empty())
        .ok_or_else(|| "No local Ollama model selected in Post-processing settings".to_string())?;
    if !crate::commands::ollama::is_reachable(&provider.base_url).await {
        return Err("Ollama is not running".to_string());
    }

    let entry = history_manager
        .get_entry_by_id(id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("History entry {id} not found"))?;

    // From the ORIGINAL transcription, never from an earlier AI clean-up. Kōrero 1.51: an entry
    // that was never cleaned up but holds a corrected text (a known address, or the user's own
    // edit in History) is tidied from that text, so the correction is not lost.
    // A cleaned-up entry keeps the words as heard, so its known addresses are put back first.
    let source = match (&entry.post_processed_text, entry.post_process_requested) {
        (Some(corrected), false) => corrected.clone(),
        _ => crate::actions::snap_dictation(&app, entry.transcription_text.clone()).0,
    };
    let processed_prompt = prompt.prompt.replace("${output}", &source);
    let api_key = settings
        .post_process_api_keys
        .get("ollama")
        .cloned()
        .unwrap_or_default();
    let tidied = crate::llm_client::send_chat_completion(
        &provider,
        api_key,
        &model,
        processed_prompt,
        None,
        None,
        crate::ollama_chat::CallKind::Note,
    )
    .await?
    .ok_or_else(|| "The model returned no content".to_string())?;

    history_manager
        .update_post_processed_text(id, tidied)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tidy_reo_tests {
    use super::is_loopback_url;

    #[test]
    fn loopback_urls_are_local() {
        for u in [
            "http://localhost:11434/v1",
            "http://127.0.0.1:11434/v1",
            "http://[::1]:11434/v1",
            "https://LOCALHOST/v1",
            "localhost:11434",
        ] {
            assert!(is_loopback_url(u), "{u} should be loopback");
        }
    }

    #[test]
    fn non_loopback_urls_are_not_local() {
        for u in [
            "http://192.0.2.20:11434/v1",
            "https://ollama.example.com/v1",
            "http://mybox.local:11434/v1",
            "http://localhost.evil.com/v1",
            "http://evil.example\\@localhost:11434/v1",
            "http://localhost\\.evil.example/v1",
            "",
        ] {
            assert!(!is_loopback_url(u), "{u} must not count as loopback");
        }
    }

    /// VERIFY-M1 item 6: adversarial forms that LOOK loopback. The predicate is
    /// deliberately conservative — a userinfo form is rejected outright rather
    /// than parsed, because the only cost of a false negative is a hidden
    /// button, while a false positive sends te reo transcripts off-device.
    #[test]
    fn loopback_check_rejects_lookalike_hosts() {
        for u in [
            "http://localhost@evil.com/v1",
            "http://user:pass@evil.com/v1",
            "http://127.0.0.1.evil.com/v1",
            "http://evil.com/?h=localhost",
            "http://evil.com/localhost",
            "http://xn--localhost-/v1",
            "http://127.0.0.2:11434/v1",
            "http://[::2]:11434/v1",
            "http://::ffff:127.0.0.1:11434/v1",
            "http://0.0.0.0:11434/v1",
        ] {
            assert!(!is_loopback_url(u), "{u} must not count as loopback");
        }
    }
}

#[cfg(test)]
mod keep_words_tests {
    use super::keep_words;
    use crate::settings::{get_default_settings, AppSettings, HISTORY_WORDS_DAYS};

    /// Settings as 1.59 saved them.
    fn from_159(limit: usize) -> AppSettings {
        let mut v = serde_json::to_value(get_default_settings()).unwrap();
        let o = v.as_object_mut().unwrap();
        o.remove("history_words_days");
        o.remove("history_words_asked");
        o.insert("history_limit".into(), limit.into());
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn updating_changes_nothing_until_the_person_says_yes() {
        let s = from_159(5);
        assert_eq!(s.history_words_days, None);
        assert!(!s.history_words_asked);
        assert_eq!(s.history_limit, 5);
        let new = get_default_settings();
        assert_eq!(new.history_words_days, Some(HISTORY_WORDS_DAYS));
        assert!(new.history_words_asked, "a new install has nothing to be asked");
        // The question on the History page offers the same number.
        let page = include_str!("../../../src/components/settings/history/HistorySettings.tsx");
        assert!(page.contains(&format!("const WORDS_DAYS = {HISTORY_WORDS_DAYS};")));
    }

    #[test]
    fn yes_keeps_words_longer_and_leaves_a_chosen_limit_alone() {
        let mut s = from_159(5);
        keep_words(&mut s, Some(90));
        assert_eq!((s.history_words_days, s.history_limit), (Some(90), 20));
        // Set back to 5 afterwards, it is a choice.
        s.history_limit = 5;
        keep_words(&mut s, Some(30));
        assert_eq!((s.history_words_days, s.history_limit), (Some(30), 5));

        let mut s = from_159(50);
        keep_words(&mut s, Some(90));
        assert_eq!(s.history_limit, 50);
    }

    #[test]
    fn no_keeps_things_as_they_were_and_is_not_asked_again() {
        let mut s = from_159(5);
        keep_words(&mut s, None);
        assert_eq!((s.history_words_days, s.history_limit), (None, 5));
        assert!(s.history_words_asked);
    }
}
