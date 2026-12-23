use log::{debug, warn};
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use specta::Type;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, RwLock};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_store::StoreExt;

/// Kōrero: event emitted when one or more keychain writes fail. Payload is a
/// list of provider IDs that did not persist. Frontend listens on
/// `korero://keychain-error` and surfaces a toast so the user knows their key
/// isn't being saved (otherwise the failure is silent and manifests later as
/// "the app forgot my key").
pub const KEYCHAIN_ERROR_EVENT: &str = "korero://keychain-error";

#[derive(Debug, Clone, Serialize, Type)]
pub struct KeychainErrorPayload {
    pub failed_providers: Vec<String>,
    pub phase: &'static str, // "save" | "migrate"
}

fn emit_keychain_error(app: &AppHandle, phase: &'static str, failed_providers: Vec<String>) {
    if failed_providers.is_empty() {
        return;
    }
    let payload = KeychainErrorPayload {
        failed_providers,
        phase,
    };
    if let Err(err) = app.emit(KEYCHAIN_ERROR_EVENT, &payload) {
        warn!(
            "secret_store: failed to emit {} event: {}",
            KEYCHAIN_ERROR_EVENT, err
        );
    }
}

pub const APPLE_INTELLIGENCE_PROVIDER_ID: &str = "apple_intelligence";
pub const APPLE_INTELLIGENCE_DEFAULT_MODEL_ID: &str = "Apple Intelligence";

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

// Custom deserializer to handle both old numeric format (1-5) and new string format ("trace", "debug", etc.)
impl<'de> Deserialize<'de> for LogLevel {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct LogLevelVisitor;

        impl<'de> Visitor<'de> for LogLevelVisitor {
            type Value = LogLevel;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a string or integer representing log level")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<LogLevel, E> {
                match value.to_lowercase().as_str() {
                    "trace" => Ok(LogLevel::Trace),
                    "debug" => Ok(LogLevel::Debug),
                    "info" => Ok(LogLevel::Info),
                    "warn" => Ok(LogLevel::Warn),
                    "error" => Ok(LogLevel::Error),
                    _ => Err(E::unknown_variant(
                        value,
                        &["trace", "debug", "info", "warn", "error"],
                    )),
                }
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<LogLevel, E> {
                match value {
                    1 => Ok(LogLevel::Trace),
                    2 => Ok(LogLevel::Debug),
                    3 => Ok(LogLevel::Info),
                    4 => Ok(LogLevel::Warn),
                    5 => Ok(LogLevel::Error),
                    _ => Err(E::invalid_value(de::Unexpected::Unsigned(value), &"1-5")),
                }
            }
        }

        deserializer.deserialize_any(LogLevelVisitor)
    }
}

impl From<LogLevel> for tauri_plugin_log::LogLevel {
    fn from(level: LogLevel) -> Self {
        match level {
            LogLevel::Trace => tauri_plugin_log::LogLevel::Trace,
            LogLevel::Debug => tauri_plugin_log::LogLevel::Debug,
            LogLevel::Info => tauri_plugin_log::LogLevel::Info,
            LogLevel::Warn => tauri_plugin_log::LogLevel::Warn,
            LogLevel::Error => tauri_plugin_log::LogLevel::Error,
        }
    }
}

/// Kōrero (v1.15.0): one user-taught transcription correction. `wrong` is
/// what the model keeps producing; `right` is what it should be.
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct TranscriptCorrection {
    pub wrong: String,
    pub right: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct ShortcutBinding {
    pub id: String,
    pub name: String,
    pub description: String,
    pub default_binding: String,
    pub current_binding: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct LLMPrompt {
    pub id: String,
    pub name: String,
    pub prompt: String,
    /// Kōrero (v1.17.0, UX roadmap item 3): short alias for Raycast-style
    /// fuzzy search in the prompts UI ("clean", "email", …). Optional —
    /// existing installs deserialise to None via serde default.
    #[serde(default)]
    pub alias: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct PostProcessProvider {
    pub id: String,
    pub label: String,
    pub base_url: String,
    #[serde(default)]
    pub allow_base_url_edit: bool,
    #[serde(default)]
    pub models_endpoint: Option<String>,
    #[serde(default)]
    pub supports_structured_output: bool,
    /// Static model list shown in the UI without requiring an API call.
    /// Populated for providers with a well-known, stable model catalogue.
    /// The UI merges this with any dynamically-fetched models from the API.
    #[serde(default)]
    pub suggested_models: Vec<String>,
    /// True when the provider runs locally (e.g. Ollama).
    /// Adds a "Local" badge in the UI and enables the in-app model pull workflow.
    #[serde(default)]
    pub is_local_provider: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "lowercase")]
pub enum OverlayPosition {
    None,
    Top,
    Bottom,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum ModelUnloadTimeout {
    Never,
    Immediately,
    Min2,
    Min5,
    Min10,
    Min15,
    Hour1,
    Sec15, // Debug mode only
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum PasteMethod {
    CtrlV,
    Direct,
    None,
    ShiftInsert,
    CtrlShiftV,
    ExternalScript,
}

/// Kōrero 1.58: the paste method Kōrero actually uses. The external-script
/// method runs whatever program the settings file names on every dictation;
/// it was only ever offered on Linux, so on Windows a saved
/// `external_script` (hand-edited or copied in) falls back to Ctrl+V.
pub fn effective_paste_method(method: PasteMethod) -> PasteMethod {
    if cfg!(windows) && method == PasteMethod::ExternalScript {
        PasteMethod::CtrlV
    } else {
        method
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardHandling {
    DontModify,
    CopyToClipboard,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum AutoSubmitKey {
    Enter,
    CtrlEnter,
    CmdEnter,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum RecordingRetentionPeriod {
    Never,
    PreserveLimit,
    Days3,
    Weeks2,
    Months3,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum KeyboardImplementation {
    Tauri,
    HandyKeys,
}

impl Default for KeyboardImplementation {
    fn default() -> Self {
        #[cfg(target_os = "linux")]
        return KeyboardImplementation::Tauri;
        #[cfg(not(target_os = "linux"))]
        return KeyboardImplementation::HandyKeys;
    }
}

impl Default for ModelUnloadTimeout {
    fn default() -> Self {
        // Kōrero: keep model warm longer during a working session.
        ModelUnloadTimeout::Min15
    }
}

impl Default for PasteMethod {
    fn default() -> Self {
        // Default to CtrlV for macOS and Windows, Direct for Linux
        #[cfg(target_os = "linux")]
        return PasteMethod::Direct;
        #[cfg(not(target_os = "linux"))]
        return PasteMethod::CtrlV;
    }
}

impl Default for ClipboardHandling {
    fn default() -> Self {
        ClipboardHandling::DontModify
    }
}

impl Default for AutoSubmitKey {
    fn default() -> Self {
        AutoSubmitKey::Enter
    }
}

impl ModelUnloadTimeout {
    pub fn to_minutes(self) -> Option<u64> {
        match self {
            ModelUnloadTimeout::Never => None,
            ModelUnloadTimeout::Immediately => Some(0), // Special case for immediate unloading
            ModelUnloadTimeout::Min2 => Some(2),
            ModelUnloadTimeout::Min5 => Some(5),
            ModelUnloadTimeout::Min10 => Some(10),
            ModelUnloadTimeout::Min15 => Some(15),
            ModelUnloadTimeout::Hour1 => Some(60),
            ModelUnloadTimeout::Sec15 => Some(0), // Special case for debug - handled separately
        }
    }

    pub fn to_seconds(self) -> Option<u64> {
        match self {
            ModelUnloadTimeout::Never => None,
            ModelUnloadTimeout::Immediately => Some(0), // Special case for immediate unloading
            ModelUnloadTimeout::Sec15 => Some(15),
            _ => self.to_minutes().map(|m| m * 60),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum SoundTheme {
    Marimba,
    Pop,
    /// Kōrero (v1.17.1, UX roadmap item 4): asymmetric cues — sharp,
    /// high-frequency start tone vs soft, descending stop tone. The
    /// asymmetry makes start/stop unambiguous without visual attention.
    Aurora,
    Custom,
}

impl SoundTheme {
    fn as_str(&self) -> &'static str {
        match self {
            SoundTheme::Marimba => "marimba",
            SoundTheme::Pop => "pop",
            SoundTheme::Aurora => "aurora",
            SoundTheme::Custom => "custom",
        }
    }

    pub fn to_start_path(&self) -> String {
        format!("resources/{}_start.wav", self.as_str())
    }

    pub fn to_stop_path(&self) -> String {
        format!("resources/{}_stop.wav", self.as_str())
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum TypingTool {
    Auto,
    Wtype,
    Kwtype,
    Dotool,
    Ydotool,
    Xdotool,
}

impl Default for TypingTool {
    fn default() -> Self {
        TypingTool::Auto
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum WhisperAcceleratorSetting {
    Auto,
    Cpu,
    Gpu,
}

impl Default for WhisperAcceleratorSetting {
    fn default() -> Self {
        WhisperAcceleratorSetting::Auto
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum OrtAcceleratorSetting {
    Auto,
    Cpu,
    Cuda,
    #[serde(rename = "directml")]
    DirectMl,
    Rocm,
}

impl Default for OrtAcceleratorSetting {
    fn default() -> Self {
        OrtAcceleratorSetting::Auto
    }
}

/// Kōrero 1.45.1 (review of F15): providers whose key this process has seen in
/// the OS keychain (read there, or written there). A save uses it to tell a key
/// that is already stored from a plaintext key still waiting to be moved.
static KEYS_IN_STORE: std::sync::Mutex<Option<std::collections::HashSet<String>>> =
    std::sync::Mutex::new(None);

fn mark_in_store(provider_id: &str, present: bool) {
    let mut guard = KEYS_IN_STORE.lock().unwrap_or_else(|e| e.into_inner());
    let set = guard.get_or_insert_with(Default::default);
    if present {
        set.insert(provider_id.to_string());
    } else {
        set.remove(provider_id);
    }
}

fn is_in_store(provider_id: &str) -> bool {
    KEYS_IN_STORE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|s| s.contains(provider_id))
}

// Kōrero: secrets live in the OS keychain, not on disk.
//
// SecretMap is still the in-memory cache the rest of the app reads from — the
// frontend, the LLM client, and the settings command surface all expect a
// `HashMap<String, String>`-shaped view. The change is at the persistence
// boundary:
//
//   * `Serialize` emits empty strings for every key, so `settings_store.json`
//     never contains plaintext secrets even if the in-memory map is populated.
//   * `Deserialize` reads the JSON verbatim, which lets us migrate legacy
//     plaintext keys on first load (see `migrate_plaintext_to_keyring`).
//   * `hydrate_from_keyring` repopulates the in-memory map from the OS store
//     after every load.
//   * `persist_to_keyring` writes the in-memory map into the OS store before
//     every save.
//
// Result: a backup of `settings_store.json` is no longer a credential leak.
#[derive(Clone, Deserialize, Type)]
#[serde(transparent)]
pub(crate) struct SecretMap(HashMap<String, String>);

impl Serialize for SecretMap {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeMap;
        // Preserve the key set (provider IDs) so the on-disk shape stays
        // schema-compatible with anything that reads it raw, but blank every
        // value. Real secrets are stored separately in the OS keychain.
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for key in self.0.keys() {
            map.serialize_entry(key, "")?;
        }
        map.end()
    }
}

impl fmt::Debug for SecretMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redacted: HashMap<&String, &str> = self
            .0
            .iter()
            .map(|(k, v)| (k, if v.is_empty() { "" } else { "[REDACTED]" }))
            .collect();
        redacted.fmt(f)
    }
}

impl std::ops::Deref for SecretMap {
    type Target = HashMap<String, String>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for SecretMap {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl SecretMap {
    /// Pull every known provider's key out of the OS keychain into the
    /// in-memory map. A stored key replaces the in-memory value: the keychain
    /// is the source of truth once a key is in it.
    ///
    /// Kōrero 1.45.1 (review of F15): a provider with nothing stored, or whose
    /// entry could not be read, keeps the value it had. Blanking it here lost a
    /// plaintext key that had not been moved yet, and turned a failed read into
    /// a deleted key at the next save.
    pub fn hydrate_from_keyring(&mut self) {
        for provider_id in self.0.keys().cloned().collect::<Vec<_>>() {
            let stored = crate::secret_store::read_api_key(&provider_id);
            if matches!(stored, crate::secret_store::Stored::Key(_)) {
                mark_in_store(&provider_id, true);
            }
            let current = self.0.get(&provider_id).cloned().unwrap_or_default();
            self.0
                .insert(provider_id, crate::secret_store::hydrated(&current, stored));
        }
    }

    /// Push every value in the in-memory map into the OS keychain.
    /// Empty values trigger a delete so revoked keys don't linger.
    ///
    /// Returns the list of provider IDs whose write failed, so the caller
    /// can surface a UI signal. An empty vec means everything persisted
    /// cleanly.
    ///
    /// Kōrero 1.45.1 (review of F15): only what changed is written, and a key is
    /// deleted only when the user cleared one (`secret_store::key_action`).
    /// `previous` is the map the app held before this save. A failure is
    /// reported once per key value, not on every later save.
    pub fn persist_to_keyring(&self, previous: Option<&SecretMap>) -> Vec<String> {
        use crate::secret_store::{key_action, KeyAction};
        let mut failures = Vec::new();
        for (provider_id, value) in self.0.iter() {
            let before = previous.and_then(|p| p.0.get(provider_id)).map(String::as_str);
            let ok = match key_action(before, value, is_in_store(provider_id)) {
                KeyAction::Skip => continue,
                KeyAction::Save => {
                    let ok = crate::secret_store::save_api_key(provider_id, value);
                    // A failed write leaves the provider unmarked, so the next
                    // save tries again instead of treating the key as stored
                    // (the store may still hold the key this one replaced).
                    mark_in_store(provider_id, ok);
                    ok
                }
                KeyAction::Delete => {
                    let ok = crate::secret_store::save_api_key(provider_id, "");
                    if ok {
                        mark_in_store(provider_id, false);
                    }
                    ok
                }
            };
            if !ok && before != Some(value.as_str()) {
                failures.push(provider_id.clone());
            }
        }
        failures
    }

    /// One-shot migration of legacy plaintext keys from a freshly deserialised
    /// settings JSON. Any non-empty value is copied to the keychain and then
    /// blanked in the in-memory map (so the next write to disk is clean).
    ///
    /// Returns `(migrated_any, failures)`:
    ///   * `migrated_any` is `true` if at least one key was migrated and the
    ///     caller should re-write the settings JSON to commit the blanks.
    ///   * `failures` lists provider IDs whose keychain write failed — their
    ///     plaintext is preserved in the in-memory map for the current session
    ///     (do not blank), and the caller should surface a UI signal so the
    ///     user knows a re-save is needed.
    pub fn migrate_plaintext_to_keyring(&mut self) -> (bool, Vec<String>) {
        let mut migrated = false;
        let mut failures = Vec::new();
        for (provider_id, value) in self.0.iter_mut() {
            if value.is_empty() {
                continue;
            }
            if crate::secret_store::save_api_key(provider_id, value) {
                mark_in_store(provider_id, true);
                debug!(
                    "secret_store: migrated plaintext key for '{}' into OS keychain",
                    provider_id
                );
                value.clear();
                migrated = true;
            } else {
                warn!(
                    "secret_store: keychain unavailable, leaving plaintext key for '{}' in place for this session",
                    provider_id
                );
                failures.push(provider_id.clone());
            }
        }
        (migrated, failures)
    }
}

/// Kōrero 1.58 (D1): a device chosen for meetings, kept by its Windows
/// endpoint ID (stable when the friendly name gains a "2- " prefix) with the
/// friendly name as a fallback for when the ID is gone.
#[derive(Serialize, Deserialize, Debug, Clone, Type, PartialEq, Eq)]
pub struct MeetingDevice {
    pub id: String,
    pub name: String,
}

/// Kōrero 1.58 (D1): store a meeting device choice (None = the default for
/// that side). Touches only the meeting fields: never the dictation
/// microphone or the feedback-sound output.
pub(crate) fn apply_meeting_device(
    settings: &mut AppSettings,
    others: bool,
    device: Option<MeetingDevice>,
) {
    if others {
        settings.meeting_output = device;
    } else {
        settings.meeting_mic = device;
    }
}

/* still handy for composing the initial JSON in the store ------------- */
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct AppSettings {
    pub bindings: HashMap<String, ShortcutBinding>,
    pub push_to_talk: bool,
    pub audio_feedback: bool,
    #[serde(default = "default_audio_feedback_volume")]
    pub audio_feedback_volume: f32,
    #[serde(default = "default_sound_theme")]
    pub sound_theme: SoundTheme,
    #[serde(default = "default_start_hidden")]
    pub start_hidden: bool,
    #[serde(default = "default_autostart_enabled")]
    pub autostart_enabled: bool,
    #[serde(default = "default_update_checks_enabled")]
    pub update_checks_enabled: bool,

    // ---- Kōrero (v1.40.0, M1e): accuracy-round knobs. No UI. Each is a
    // serde-default setting so the measured code path IS the shipped code
    // path — an A/B winner ships by changing the default, nothing else.
    /// Shape of the Whisper `initial_prompt` (custom words + corrections).
    #[serde(default)]
    pub bias_prompt_shape: BiasPromptShape,
    /// Custom-word matcher policy on Whisper engines.
    #[serde(default)]
    pub whisper_custom_word_matching: WordMatching,
    /// Korero (v1.40.0, R1.1): the whole New Zealand English pass -- the static
    /// macron tables, the curated lexicon AND NZ spelling correction. Named for
    /// what it actually gates; `reo_lexicon_enabled` below gates only the
    /// curated rows, so an A/B on one does not silently move the other.
    #[serde(default = "default_nz_english_pass_enabled")]
    pub nz_english_pass_enabled: bool,
    /// Korero (1.41.0, F13): set once `ensure_nz_locale_default` has run on
    /// this install, so a user who switches back to plain English keeps it.
    #[serde(default)]
    pub nz_locale_default_applied: bool,
    /// Curated `reo_lexicon` rows only. The static tables are unaffected.
    #[serde(default = "default_reo_lexicon_enabled")]
    pub reo_lexicon_enabled: bool,
    #[serde(default = "default_model")]
    pub selected_model: String,
    #[serde(default = "default_always_on_microphone")]
    pub always_on_microphone: bool,
    #[serde(default)]
    pub selected_microphone: Option<String>,
    #[serde(default)]
    pub clamshell_microphone: Option<String>,
    #[serde(default)]
    pub selected_output_device: Option<String>,
    #[serde(default = "default_translate_to_english")]
    pub translate_to_english: bool,
    #[serde(default = "default_selected_language")]
    pub selected_language: String,
    #[serde(default = "default_overlay_position")]
    pub overlay_position: OverlayPosition,
    #[serde(default = "default_debug_mode")]
    pub debug_mode: bool,
    #[serde(default = "default_log_level")]
    pub log_level: LogLevel,
    #[serde(default)]
    pub custom_words: Vec<String>,
    // Kōrero (v1.15.0): user-taught corrections (wrong → right), applied
    // deterministically to every transcription AFTER custom-word fuzzy
    // matching, and injected as a glossary into note/meeting post-processing.
    #[serde(default)]
    pub transcript_corrections: Vec<TranscriptCorrection>,
    // Kōrero (v1.11.0): optional RNNoise mic denoiser. Only effective when the
    // capture device runs at 48 kHz. Default OFF (denoising can hurt ASR accuracy).
    #[serde(default)]
    pub denoise_enabled: bool,
    // Kōrero (v1.12.0): write a crash report file on panic (panic logging is
    // always on regardless). Default ON.
    #[serde(default = "default_save_crash_reports")]
    pub save_crash_reports: bool,
    #[serde(default)]
    pub model_unload_timeout: ModelUnloadTimeout,
    #[serde(default = "default_word_correction_threshold")]
    pub word_correction_threshold: f64,
    #[serde(default = "default_history_limit")]
    pub history_limit: usize,
    #[serde(default = "default_recording_retention_period")]
    pub recording_retention_period: RecordingRetentionPeriod,
    /// Kōrero 1.60: how many days the words of a dictation stay in History after its
    /// recording has been deleted. 0 is for good. `None`: the words go with the
    /// recording, as they always did before 1.60.
    ///
    /// New fields rather than new values of the two above: an older version that met a
    /// retention period it doesn't know would reset every setting.
    #[serde(default)]
    pub history_words_days: Option<u32>,
    /// The person has been asked, or never had the old behaviour.
    #[serde(default)]
    pub history_words_asked: bool,
    #[serde(default)]
    pub paste_method: PasteMethod,
    #[serde(default)]
    pub clipboard_handling: ClipboardHandling,
    #[serde(default = "default_auto_submit")]
    pub auto_submit: bool,
    #[serde(default)]
    pub auto_submit_key: AutoSubmitKey,
    #[serde(default = "default_post_process_enabled")]
    pub post_process_enabled: bool,
    #[serde(default = "default_post_process_provider_id")]
    pub post_process_provider_id: String,
    #[serde(default = "default_post_process_providers")]
    pub post_process_providers: Vec<PostProcessProvider>,
    #[serde(default = "default_post_process_api_keys")]
    pub post_process_api_keys: SecretMap,
    #[serde(default = "default_post_process_models")]
    pub post_process_models: HashMap<String, String>,
    #[serde(default = "default_post_process_prompts")]
    pub post_process_prompts: Vec<LLMPrompt>,
    #[serde(default)]
    pub post_process_selected_prompt_id: Option<String>,
    // Kōrero (v1.22.0, P2): per-app prompt routing. Each entry is
    // "window_title_substring=prompt_id" (case-insensitive). Empty (the default)
    // = routing off, so the globally-selected prompt is always used.
    #[serde(default)]
    pub post_process_app_routes: Vec<String>,
    // Kōrero (v1.24.0, paths): custom folder for meeting RECORDINGS (WAVs +
    // audio-brief MP3s). None = default <app-data>\meetings. The meetings.json
    // metadata store always stays in the default folder — only bulky media
    // routes here. Validated on set; recovery/delete/cleanup scan BOTH roots.
    #[serde(default)]
    pub meeting_recording_dir: Option<String>,
    // Kōrero (v1.24.0, paths): remembered folder that SEEDS the export Save-As
    // dialog. None = OS Documents. Updated to the chosen file's parent after
    // each export, so the dialog reopens where the user last saved.
    #[serde(default)]
    pub meeting_export_dir: Option<String>,
    /// Kōrero 1.58 (D1): the microphone meetings record as You. None = the
    /// dictation microphone (`selected_microphone`), which is how every
    /// meeting recorded before 1.58. Choosing a meeting microphone never
    /// changes the dictation one.
    #[serde(default)]
    pub meeting_mic: Option<MeetingDevice>,
    /// Kōrero 1.58 (D1): the output meetings record as Others. None = follow
    /// Windows' default output, as before 1.58.
    #[serde(default)]
    pub meeting_output: Option<MeetingDevice>,
    // Kōrero 1.44: the folder of the on-device voice engine (audio brief),
    // chosen in Settings → Models. None = look in the usual places
    // (KORERO_TTS_DIR, %APPDATA%\com.kyt.korero\tts, next to the app).
    // Accepted only if it holds the engine (meeting::is_tts_engine_dir).
    #[serde(default)]
    pub tts_engine_dir: Option<String>,
    /// Kōrero 1.54 (D-017): the voice for audio briefs: "kokoro", "external"
    /// (the engine folder above) or None = automatic (a downloaded Kokoro
    /// model first, then the external engine). See `tts::status`.
    #[serde(default)]
    pub tts_engine: Option<String>,
    /// Kōrero 1.54: the Kokoro model in use (`tts::MODELS` id) and its voice.
    #[serde(default)]
    pub tts_voice_model: Option<String>,
    #[serde(default)]
    pub tts_voice: Option<String>,
    #[serde(default)]
    pub mute_while_recording: bool,
    #[serde(default)]
    pub append_trailing_space: bool,
    /// Kōrero 1.50: write spoken numbers, money, dates and times as figures
    /// (`audio_toolkit/written_forms.rs`). On by default; English only.
    #[serde(default = "default_written_forms_enabled")]
    pub written_forms_enabled: bool,
    /// Kōrero 1.51: the user's own email addresses. A dictated address that
    /// sounds like one of them ("nick@kite.co.nz") is written as it
    /// (`audio_toolkit/known_addresses.rs`). Dictation only. Lower case, valid.
    #[serde(default)]
    pub known_addresses: Vec<String>,
    /// Kōrero 1.52 (B14): learn mishearings of names from the corrections the user makes
    /// in Dictation history (`learning.rs`). On by default; nothing leaves this computer.
    #[serde(default = "default_learning_enabled")]
    pub learning_enabled: bool,
    /// Kōrero 1.52: what has been learnt so far. A pair is applied (dictation only) once it
    /// has been seen twice and is not switched off.
    #[serde(default)]
    pub learned_pairs: Vec<crate::learning::LearnedPair>,
    #[serde(default = "default_app_language")]
    pub app_language: String,
    #[serde(default)]
    pub experimental_enabled: bool,
    #[serde(default)]
    pub lazy_stream_close: bool,
    #[serde(default)]
    pub keyboard_implementation: KeyboardImplementation,
    #[serde(default = "default_show_tray_icon")]
    pub show_tray_icon: bool,
    #[serde(default = "default_paste_delay_ms")]
    pub paste_delay_ms: u64,
    #[serde(default = "default_typing_tool")]
    pub typing_tool: TypingTool,
    pub external_script_path: Option<String>,
    #[serde(default)]
    pub custom_filler_words: Option<Vec<String>>,
    #[serde(default)]
    pub whisper_accelerator: WhisperAcceleratorSetting,
    #[serde(default)]
    pub ort_accelerator: OrtAcceleratorSetting,
    #[serde(default = "default_whisper_gpu_device")]
    pub whisper_gpu_device: i32,
    #[serde(default)]
    pub extra_recording_buffer_ms: u64,
}

fn default_model() -> String {
    "".to_string()
}

fn default_always_on_microphone() -> bool {
    false
}

fn default_translate_to_english() -> bool {
    false
}

fn default_start_hidden() -> bool {
    false
}

fn default_autostart_enabled() -> bool {
    false
}

fn default_update_checks_enabled() -> bool {
    true
}

fn default_reo_lexicon_enabled() -> bool {
    true
}

fn default_nz_english_pass_enabled() -> bool {
    true
}

fn default_written_forms_enabled() -> bool {
    true
}

fn default_learning_enabled() -> bool {
    true
}

/// Kōrero (v1.40.0): shape of the Whisper `initial_prompt`. `List` is the
/// byte-identical v1.19.1 behaviour and the default until a paired-bootstrap
/// comparison says otherwise. `Probe` exists only for the eval harness.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum BiasPromptShape {
    #[default]
    List,
    Sentence,
    Off,
    Probe,
}

/// Kōrero (v1.40.0): custom-word matcher policy on Whisper. `Exact` is the
/// v1.30.0 behaviour (item 7) and stays the default until measured.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum WordMatching {
    #[default]
    Exact,
    Fuzzy,
}

fn default_selected_language() -> String {
    // Kōrero: default to English. "auto" was upstream default but caused
    // mistriggers on NZ accents in early testing.
    //
    // Kōrero (1.41.0, F13): New Zealand English, not plain "en". The NZ pass
    // (macrons, NZ place names, NZ spelling) only runs when the language is
    // "en-NZ" (`is_nz_locale`), so with an "en" default the product's headline
    // feature never ran for anyone who had not found the "New Zealand English"
    // switch. The engine still receives "en": `fold_locale_for_engine` folds
    // the locale before transcription, so recognition itself is unchanged.
    "en-NZ".to_string()
}

/// Kōrero (1.41.0, F13): one-time switch of an inherited "en" to "en-NZ".
///
/// Changing the default alone would reach only NEW installs: every existing
/// install has "en" saved from the old default, so the NZ pass would stay off
/// for exactly the users who already have Kōrero. This runs once per install
/// (the flag records that it ran), converts only a plain "en" (never "auto",
/// never another language), and leaves the "New Zealand English" switch in
/// Settings as the way to opt back out — which then sticks, because the flag
/// stops this from ever running again.
fn ensure_nz_locale_default(settings: &mut AppSettings) -> bool {
    if settings.nz_locale_default_applied {
        return false;
    }
    settings.nz_locale_default_applied = true;
    if settings.selected_language == "en" {
        settings.selected_language = "en-NZ".to_string();
        log::info!("settings: switched the inherited language \"en\" to \"en-NZ\" (one-time, F13)");
    }
    true
}

/// Kōrero 1.57 (security and efficiency review): 1.56 moved the Ollama default
/// from "localhost" to 127.0.0.1 for new installs only. Existing installs still
/// named "localhost", which can resolve to ::1 first, where another local
/// account could listen while Ollama sits on 127.0.0.1, and every new
/// connection paid for the failed IPv6 attempt first. Only the untouched old
/// default is moved; an address the person typed is left alone.
fn ensure_ollama_loopback_ip(settings: &mut AppSettings) -> bool {
    const OLD: &str = "http://localhost:11434/v1";
    const NEW: &str = "http://127.0.0.1:11434/v1";
    let mut changed = false;
    for p in settings.post_process_providers.iter_mut() {
        if p.id == "ollama" && p.base_url.trim_end_matches('/') == OLD {
            p.base_url = NEW.to_string();
            changed = true;
        }
    }
    if changed {
        log::info!("settings: Ollama address moved from localhost to 127.0.0.1 (one-time)");
    }
    changed | ensure_custom_loopback_ip(settings)
}

/// Kōrero 1.57 (security scan, 11 Dec 2026): the Custom provider's untouched
/// default "http://localhost:8080/v1" gets the same move to 127.0.0.1, but
/// only while Custom is not the provider in use. A server someone already
/// reaches through that default may listen on ::1 only, and this must not
/// break it.
fn ensure_custom_loopback_ip(settings: &mut AppSettings) -> bool {
    const OLD: &str = "http://localhost:8080/v1";
    const NEW: &str = "http://127.0.0.1:8080/v1";
    if settings.post_process_provider_id == "custom" {
        return false;
    }
    let mut changed = false;
    for p in settings.post_process_providers.iter_mut() {
        if p.id == "custom" && p.base_url.trim_end_matches('/') == OLD {
            p.base_url = NEW.to_string();
            changed = true;
        }
    }
    if changed {
        log::info!(
            "settings: unused Custom provider default moved from localhost to 127.0.0.1 (one-time)"
        );
    }
    changed
}

fn default_overlay_position() -> OverlayPosition {
    #[cfg(target_os = "linux")]
    return OverlayPosition::None;
    #[cfg(not(target_os = "linux"))]
    return OverlayPosition::Bottom;
}

fn default_debug_mode() -> bool {
    false
}

fn default_log_level() -> LogLevel {
    LogLevel::Debug
}

fn default_save_crash_reports() -> bool {
    true
}

fn default_word_correction_threshold() -> f64 {
    0.18
}

fn default_paste_delay_ms() -> u64 {
    60
}

fn default_auto_submit() -> bool {
    false
}

/// Kōrero 1.60: what a new install keeps, and what saying yes to the question on the
/// History page sets. To change how long words are kept by default, change this line.
pub const HISTORY_WORDS_DAYS: u32 = 90;
pub const NEW_HISTORY_LIMIT: usize = 20;

/// For settings saved without a limit. Not what a new install gets.
pub fn default_history_limit() -> usize {
    5
}

fn default_recording_retention_period() -> RecordingRetentionPeriod {
    RecordingRetentionPeriod::PreserveLimit
}

fn default_audio_feedback_volume() -> f32 {
    1.0
}

fn default_sound_theme() -> SoundTheme {
    SoundTheme::Marimba
}

fn default_post_process_enabled() -> bool {
    false
}

fn default_app_language() -> String {
    tauri_plugin_os::locale()
        .map(|l| l.replace('_', "-"))
        .unwrap_or_else(|| "en".to_string())
}

fn default_show_tray_icon() -> bool {
    true
}

fn default_post_process_provider_id() -> String {
    // Kōrero 1.55: a new install starts on the local provider, so nothing
    // can leave the computer until the person picks a cloud provider and
    // pastes its key. Was "deepseek" (chosen for cost in May 2026); a
    // PRC-hosted default was the first objection NZ agencies would raise.
    // Settings already saved keep whatever provider they hold: serde only
    // uses this default when the field is missing.
    "ollama".to_string()
}

fn default_post_process_providers() -> Vec<PostProcessProvider> {
    let mut providers = vec![
        PostProcessProvider {
            id: "openai".to_string(),
            label: "OpenAI".to_string(),
            base_url: "https://api.openai.com/v1".to_string(),
            allow_base_url_edit: false,
            models_endpoint: Some("/models".to_string()),
            supports_structured_output: true,
            suggested_models: vec![],
            is_local_provider: false,
        },
        PostProcessProvider {
            id: "zai".to_string(),
            label: "Z.AI".to_string(),
            base_url: "https://api.z.ai/api/paas/v4".to_string(),
            allow_base_url_edit: false,
            models_endpoint: Some("/models".to_string()),
            supports_structured_output: true,
            suggested_models: vec![],
            is_local_provider: false,
        },
        PostProcessProvider {
            id: "openrouter".to_string(),
            label: "OpenRouter".to_string(),
            base_url: "https://openrouter.ai/api/v1".to_string(),
            allow_base_url_edit: false,
            models_endpoint: Some("/models".to_string()),
            supports_structured_output: true,
            suggested_models: vec![],
            is_local_provider: false,
        },
        PostProcessProvider {
            id: "anthropic".to_string(),
            label: "Anthropic".to_string(),
            base_url: "https://api.anthropic.com/v1".to_string(),
            allow_base_url_edit: false,
            models_endpoint: Some("/models".to_string()),
            supports_structured_output: false,
            suggested_models: vec![],
            is_local_provider: false,
        },
        PostProcessProvider {
            id: "groq".to_string(),
            label: "Groq".to_string(),
            base_url: "https://api.groq.com/openai/v1".to_string(),
            allow_base_url_edit: false,
            models_endpoint: Some("/models".to_string()),
            supports_structured_output: false,
            suggested_models: vec![],
            is_local_provider: false,
        },
        PostProcessProvider {
            // Korero: added 2026-05-14. DeepSeek V4 — OpenAI-compatible API.
            // Roughly 12x cheaper than Claude per token. Default for high-volume
            // post-processing (clean transcript, WhatsApp/Slack formatting).
            id: "deepseek".to_string(),
            label: "DeepSeek".to_string(),
            base_url: "https://api.deepseek.com/v1".to_string(),
            allow_base_url_edit: false,
            models_endpoint: Some("/models".to_string()),
            supports_structured_output: true,
            suggested_models: vec![],
            is_local_provider: false,
        },
        PostProcessProvider {
            id: "cerebras".to_string(),
            label: "Cerebras".to_string(),
            base_url: "https://api.cerebras.ai/v1".to_string(),
            allow_base_url_edit: false,
            models_endpoint: Some("/models".to_string()),
            supports_structured_output: true,
            suggested_models: vec![],
            is_local_provider: false,
        },
    ];

    // Note: We always include Apple Intelligence on macOS ARM64 without checking availability
    // at startup. The availability check is deferred to when the user actually tries to use it
    // (in actions.rs). This prevents crashes on macOS 26.x beta where accessing
    // SystemLanguageModel.default during early app initialization causes SIGABRT.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        providers.push(PostProcessProvider {
            id: APPLE_INTELLIGENCE_PROVIDER_ID.to_string(),
            label: "Apple Intelligence".to_string(),
            base_url: "apple-intelligence://local".to_string(),
            allow_base_url_edit: false,
            models_endpoint: None,
            supports_structured_output: true,
            suggested_models: vec![],
            is_local_provider: true,
        });
    }

    // AWS Bedrock via Mantle (OpenAI-compatible endpoint)
    providers.push(PostProcessProvider {
        id: "bedrock_mantle".to_string(),
        label: "AWS Bedrock (Mantle)".to_string(),
        base_url: "https://bedrock-mantle.us-east-1.api.aws/v1".to_string(),
        allow_base_url_edit: false,
        models_endpoint: Some("/models".to_string()),
        supports_structured_output: true,
        suggested_models: vec![],
        is_local_provider: false,
    });

    // Kōrero (v1.1.0): Google Gemini via the OpenAI-compatible endpoint.
    // supports_structured_output: false -- Google's compat layer accepts JSON mode
    // but strict schema mode is not fully equivalent to OpenAI's. Enable once
    // confirmed working end-to-end. /models returns "models/gemini-*" prefixed IDs.
    // Kōrero (v1.3.0): suggested_models populated so the dropdown works without
    // an API call. Ordered fastest/cheapest → largest for easy scanning.
    providers.push(PostProcessProvider {
        id: "gemini".to_string(),
        label: "Google Gemini".to_string(),
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai/".to_string(),
        allow_base_url_edit: false,
        models_endpoint: Some("/models".to_string()),
        supports_structured_output: false,
        suggested_models: vec![
            "gemini-2.5-flash".to_string(),
            "gemini-2.5-flash-lite".to_string(),
            "gemini-2.5-pro".to_string(),
            "gemini-2.0-flash".to_string(),
            "gemini-2.0-flash-lite".to_string(),
            "gemini-1.5-flash".to_string(),
            "gemini-1.5-pro".to_string(),
        ],
        is_local_provider: false,
    });

    // Kōrero 1.56 (security scan): 127.0.0.1, not "localhost". A name can resolve to
    // ::1 first, where another local account could listen while Ollama sits on
    // 127.0.0.1 and read the text sent for clean-up. Existing installs keep theirs.
    // Kōrero (v1.1.0): Ollama local inference. Default model gemma3:4b (~4-6 GB RAM,
    // 128K context, GPU-accelerated via DirectML on Windows). User can change the
    // base URL if running Ollama on a non-standard port.
    // Kōrero (v1.3.0): is_local_provider=true shows the "Local" badge and enables
    // the in-app pull workflow. suggested_models covers the most common options so
    // the dropdown is useful before the user clicks "Fetch models".
    providers.push(PostProcessProvider {
        id: "ollama".to_string(),
        label: "Ollama (local)".to_string(),
        base_url: "http://127.0.0.1:11434/v1".to_string(),
        allow_base_url_edit: true,
        models_endpoint: Some("/models".to_string()),
        supports_structured_output: false,
        suggested_models: vec![
            // Kōrero (v1.14.6): Gemma 4 12B — released 2026-06-03, Apache 2.0,
            // near-26B-MoE quality, ~8-9 GB VRAM at Ollama's default quant
            // (16 GB for the full model). Listed first as the best local
            // option on capable hardware. NOTE: tag follows the gemma3:12b
            // convention but was unverified at commit time — if the in-app
            // pull 404s, confirm at ollama.com/library/gemma4.
            "gemma4:12b".to_string(),
            "gemma3:4b".to_string(),
            "gemma3:12b".to_string(),
            "gemma3:27b".to_string(),
            "llama3.2:3b".to_string(),
            "llama3.1:8b".to_string(),
            "mistral:7b".to_string(),
            "phi4:14b".to_string(),
            "qwen2.5:7b".to_string(),
        ],
        is_local_provider: true,
    });

    // Custom provider always comes last. URL defaulted to :8080 to distinguish
    // from Ollama's :11434 default -- avoids two identical-looking entries.
    // Kōrero 1.57: 127.0.0.1, not "localhost" (see ensure_custom_loopback_ip).
    providers.push(PostProcessProvider {
        id: "custom".to_string(),
        label: "Custom".to_string(),
        base_url: "http://127.0.0.1:8080/v1".to_string(),
        allow_base_url_edit: true,
        models_endpoint: Some("/models".to_string()),
        supports_structured_output: false,
        suggested_models: vec![],
        is_local_provider: false,
    });

    providers
}

fn default_post_process_api_keys() -> SecretMap {
    let mut map = HashMap::new();
    for provider in default_post_process_providers() {
        map.insert(provider.id, String::new());
    }
    SecretMap(map)
}

fn default_model_for_provider(provider_id: &str) -> String {
    if provider_id == APPLE_INTELLIGENCE_PROVIDER_ID {
        return APPLE_INTELLIGENCE_DEFAULT_MODEL_ID.to_string();
    }
    // Korero: pre-select sensible default model per provider
    match provider_id {
        "deepseek" => "deepseek-chat".to_string(),
        "anthropic" => "claude-sonnet-4-6".to_string(),
        "openai" => "gpt-4o-mini".to_string(),
        "groq" => "llama-3.3-70b-versatile".to_string(),
        // Korero (v1.2.0): bumped from gemini-2.0-flash to gemini-2.5-flash.
        // Flash 2.5 is faster and higher quality for complex prompts (Red Team,
        // meeting notes). Migration in ensure_post_process_defaults() auto-
        // upgrades existing installs that still have the old default.
        "gemini" => "gemini-2.5-flash".to_string(),
        // Kōrero (v1.1.0): gemma3:4b (not gemma:4b -- that's the older Gemma 1/2 tag).
        // Run `ollama pull gemma3:4b` before first use. ~4-6 GB RAM.
        "ollama" => "gemma3:4b".to_string(),
        _ => String::new(),
    }
}

fn default_post_process_models() -> HashMap<String, String> {
    let mut map = HashMap::new();
    for provider in default_post_process_providers() {
        map.insert(
            provider.id.clone(),
            default_model_for_provider(&provider.id),
        );
    }
    map
}

/// Kōrero (v1.18.1) BUG FIX: the v1.17.1 prompt editor saved edits via the
/// frontend's `updateSetting("post_process_prompts", …)`, but settingsStore
/// has no updater for that key — edits changed local React state, logged
/// "No handler for setting", and were silently LOST on restart. This command
/// is the persistence path: full prompt update including the alias field
/// (which the upstream update_post_process_prompt command doesn't carry).
#[tauri::command]
#[specta::specta]
pub fn update_post_process_prompt_full(
    caller: tauri::Window,
    app: tauri::AppHandle,
    prompt_id: String,
    name: String,
    prompt: String,
    alias: Option<String>,
) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    let mut settings = get_settings(&app);
    let Some(p) = settings
        .post_process_prompts
        .iter_mut()
        .find(|p| p.id == prompt_id)
    else {
        return Err("Prompt not found.".to_string());
    };
    p.name = name;
    p.prompt = prompt;
    p.alias = alias;
    write_settings(&app, settings);
    Ok(())
}

/// v1.19.2: persist the FULL post-processing prompts array. Companion to
/// `update_post_process_prompt_full` (which edits a single prompt). settingsStore
/// now routes `updateSetting("post_process_prompts", …)` here, so ADD and DELETE
/// persist too — fixing the Meetings "Save as new prompt" action, which used
/// `updateSetting` and previously hit the silent "No handler" no-op.
#[tauri::command]
#[specta::specta]
pub fn update_post_process_prompts(
    caller: tauri::Window,
    app: tauri::AppHandle,
    prompts: Vec<LLMPrompt>,
) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    let mut settings = get_settings(&app);
    settings.post_process_prompts = prompts;
    write_settings(&app, settings);
    Ok(())
}

/// Kōrero (v1.22.0, P2): persist the per-app prompt routing table (a list of
/// "window_title_substring=prompt_id" entries). Empty disables routing.
#[tauri::command]
#[specta::specta]
pub fn set_post_process_app_routes(
    caller: tauri::Window,
    app: AppHandle,
    routes: Vec<String>,
) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    let mut settings = get_settings(&app);
    settings.post_process_app_routes = routes;
    write_settings(&app, settings);
    Ok(())
}

/// Kōrero (v1.24.0, paths): validate that a user-chosen folder is an absolute,
/// creatable, writable directory. Rejects instead of persisting a bad path
/// (risk R3 in the paths plan: missing dir, file, read-only, unplugged drive).
fn validate_custom_dir(path: &str) -> Result<std::path::PathBuf, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Folder path is empty.".to_string());
    }
    let p = std::path::PathBuf::from(trimmed);
    if !p.is_absolute() {
        return Err("Choose an absolute folder path (e.g. D:\\Recordings).".to_string());
    }
    std::fs::create_dir_all(&p).map_err(|e| format!("Can't create that folder: {e}"))?;
    if !p.is_dir() {
        return Err("That path is a file, not a folder.".to_string());
    }
    let probe = p.join(".korero-write-probe.tmp");
    std::fs::write(&probe, b"ok").map_err(|e| format!("Folder is not writable: {e}"))?;
    let _ = std::fs::remove_file(&probe);
    Ok(p)
}

/// Kōrero 1.44: set (or reset with None) the voice engine folder. The folder
/// must already hold the engine; it is never created, written to or searched.
#[tauri::command]
#[specta::specta]
pub fn set_tts_engine_dir(
    caller: tauri::Window,
    app: AppHandle,
    dir: Option<String>,
) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    let cleaned = match dir.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => {
            // A network path would run a python.exe from another computer.
            if d.starts_with(r"\\") || d.starts_with("//") {
                return Err("Choose a folder on this computer, not a network path.".to_string());
            }
            let p = std::path::PathBuf::from(d);
            if !p.is_absolute() || !p.is_dir() {
                return Err("Choose the voice engine's folder.".to_string());
            }
            if !crate::meeting::is_tts_engine_dir(&p) {
                return Err(
                    "That folder doesn't hold the voice engine: it needs audio_brief.py and \
                     .venv\\Scripts\\python.exe."
                        .to_string(),
                );
            }
            Some(p.to_string_lossy().to_string())
        }
        None => None,
    };
    let mut settings = get_settings(&app);
    settings.tts_engine_dir = cleaned;
    write_settings(&app, settings);
    Ok(())
}

/// Kōrero (v1.24.0, paths): set (or reset with None) the custom meeting
/// recording folder. Forward-only for existing files — the recovery list and
/// delete guard scan both this dir and the default; an explicit Move action
/// (`meeting_move_recordings`) relocates old recordings on request.
#[tauri::command]
#[specta::specta]
pub fn set_meeting_recording_dir(
    caller: tauri::Window,
    app: AppHandle,
    dir: Option<String>,
) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    let cleaned = match dir {
        Some(d) => Some(
            validate_custom_dir(&d)?
                .to_string_lossy()
                .to_string(),
        ),
        None => None,
    };
    if let Some(dir) = cleaned.as_deref() {
        crate::asset_scope::allow_recording_dir(&app, std::path::Path::new(dir));
    }
    let mut settings = get_settings(&app);
    settings.meeting_recording_dir = cleaned;
    write_settings(&app, settings);
    Ok(())
}

/// Kōrero (v1.24.0, paths): remember the folder that seeds the export Save-As
/// dialog (None = OS Documents). Light validation only — the Save-As dialog
/// itself is what actually picks the destination file.
#[tauri::command]
#[specta::specta]
pub fn set_meeting_export_dir(
    caller: tauri::Window,
    app: AppHandle,
    dir: Option<String>,
) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    let cleaned = match dir {
        Some(d) => {
            let t = d.trim().to_string();
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        }
        None => None,
    };
    let mut settings = get_settings(&app);
    settings.meeting_export_dir = cleaned;
    write_settings(&app, settings);
    Ok(())
}

fn default_post_process_prompts() -> Vec<LLMPrompt> {
    vec![
        LLMPrompt {
            id: "korero_clean_transcript".to_string(),
            name: "Clean transcript (NZ English)".to_string(),
            alias: Some("clean".to_string()),
            // Kōrero (v1.7.0): added rule 6 (coherent prose); relaxed "word order"
            // constraint to "do not add content" so rule 6 can smooth sentence
            // boundaries without conflicting with the earlier "do not reorder" guard.
            // Migration in ensure_post_process_defaults() upgrades existing installs
            // that still carry the v1.6.0 default text.
            prompt: "Clean this transcript using NZ English spelling (colour, organise, whānau, etc.):\n1. Fix spelling, capitalisation, and punctuation errors\n2. Convert number words to digits (twenty-five → 25, ten percent → 10%, five dollars → $5)\n3. Replace spoken punctuation with symbols (period → ., comma → ,, question mark → ?)\n4. Remove filler words and false starts (um, uh, er, like as filler), and resolve self-corrections by keeping only the final intended wording (for example 'send it to, uh, send it to Sarah' becomes 'send it to Sarah', and 'meet on Tuesday, no, Wednesday' becomes 'meet on Wednesday') without changing the meaning\n5. Preserve te reo Māori words exactly as spoken\n5b. PRESERVE EXISTING STRUCTURE. If the text already contains line breaks or lines beginning with '- ', keep every one of them exactly as they are. They were produced deliberately before you saw this text, from cues the speaker actually said. Never merge structured lines back into a paragraph.\n5c. Format a spoken list as a bulleted list. If the speaker enumerated items — by ordinals ('first… second… third'), by counting ('number one… number two'), or simply by listing several parallel actions or things — put each item on its own line beginning with '- '. Drop the spoken enumerator itself ('First, call the plumber' becomes '- call the plumber'). Use a numbered list ('1. ') ONLY when the order genuinely matters, such as steps that must happen in sequence. If the text is ordinary prose, leave it as prose — do not invent a list where the speaker did not make one.\n6. Do NOT add, invent, or insert any speaker labels. ONLY if the transcript already begins lines with speaker labels (e.g. \"You:\" or a name): keep every existing label exactly as written, never merge, move, drop, or reassign text across speakers, and tidy wording only WITHIN each speaker's turn (join broken fragments inside a turn, never across a label). If the text has NO speaker labels — e.g. single-speaker dictation — return clean prose with no \"You:\" or name prefixes added.\n\nPreserve exact meaning. Do not add content or invent details. Use NZ English throughout.\n\nReturn ONLY the cleaned transcript — no preamble, notes, headings, or repetition of these instructions. Never write a lead-in such as \"Here is the cleaned transcript\".\n\nTranscript:\n${output}".to_string(),
        },
        LLMPrompt {
            id: "korero_client_email".to_string(),
            name: "Client email body".to_string(),
            alias: Some("email".to_string()),
            prompt: "Convert this dictation into a direct, warm-but-professional email body for a client. Use NZ English. Keep all specifics. Do NOT add a greeting or signoff — the sender will add those. Drop filler words and false starts. Return only the email body text.\n\nDictation:\n${output}".to_string(),
        },
        LLMPrompt {
            id: "korero_whatsapp_slack".to_string(),
            name: "WhatsApp / Slack message".to_string(),
            alias: Some("chat".to_string()),
            prompt: "Convert this dictation into a terse Slack or WhatsApp message. NZ English, sentence case, no formatting, no preamble. Drop all filler. Keep it under 3 sentences if at all possible. Return only the message text.\n\nDictation:\n${output}".to_string(),
        },
        LLMPrompt {
            id: "korero_meeting_note".to_string(),
            name: "Meeting note (Decision/Action/Question)".to_string(),
            alias: Some("meeting".to_string()),
            prompt: "Restructure this dictation as a meeting note with three sections:\n\n**Decisions:** (what was decided)\n**Actions:** (who does what, by when)\n**Open questions:** (what's still unresolved)\n\nUse NZ English. Drop chronological filler. Each bullet should be one sentence. Return only the structured note.\n\nDictation:\n${output}".to_string(),
        },
        // Kōrero (v1.19.0): a longer-form meeting write-up for the Meetings tab,
        // seeded into existing installs by the prompt-defaults sync above.
        LLMPrompt {
            id: "korero_meeting_detailed".to_string(),
            name: "Detailed meeting notes".to_string(),
            alias: Some("detailed".to_string()),
            prompt: "Turn this meeting transcript into detailed, well-structured minutes. Use NZ English. Produce these sections, omitting any that have no content:\n\n**Summary:** 2–4 sentences on what the meeting was about and what it achieved.\n**Key discussion points:** the substantive topics, each a short paragraph capturing the reasoning — not just the conclusion.\n**Decisions:** what was decided.\n**Actions:** who does what, by when (use the speakers' names where given).\n**Open questions / follow-ups:** what is still unresolved.\n\nStay faithful to the transcript — do not invent details, names, dates, or numbers. Preserve te reo Māori exactly as spoken. Return only the notes.\n\nTranscript:\n${output}".to_string(),
        },
        // Kōrero (v1.16.0): out-of-the-box prompt for dictation that blends
        // NZ English and te reo Māori — restores macrons, never translates
        // te reo, fixes common mis-hearings. Merged into existing installs by
        // the prompt-defaults sync.
        LLMPrompt {
            id: "korero_reo_blend".to_string(),
            name: "NZ English + te reo Māori".to_string(),
            alias: Some("reo".to_string()),
            prompt: "Tidy this dictation into clear New Zealand English that naturally blends te reo Māori and English. Rules:\n\n1. Keep every te reo Māori word or phrase in te reo — never translate it to English\n2. Restore macrons (ā ē ī ō ū): Māori, whānau, kōrero, Aotearoa, hapū, iwi, marae, tikanga, taonga, kaupapa, mahi, tamariki, mokopuna, mōrena\n3. Fix obvious mis-hearings of te reo (e.g. 'far no' → 'whānau', 'koe deer' → 'kia ora', 'fakapapa' → 'whakapapa', 'curry row' → 'kōrero')\n4. Fix punctuation and sentence breaks; use New Zealand English spelling (organise, colour); keep the speaker's meaning and tone exactly\n\nReturn ONLY the corrected text — no commentary.\n\nDictation:\n${output}".to_string(),
        },
        LLMPrompt {
            id: "korero_red_team".to_string(),
            name: "Red Team review".to_string(),
            alias: Some("redteam".to_string()),
            prompt: "I just dictated a draft argument or plan. Red-team it:\n\n1. Identify the weakest premise\n2. List three counterarguments a smart critic would raise\n3. Note any missing evidence or unstated assumptions\n4. THEN return the cleaned-up version of my dictation (NZ English)\n\nBe direct and clinical. Do not flatter. Format as four short sections with bold labels.\n\nDictation:\n${output}".to_string(),
        },
    ]
}

fn default_whisper_gpu_device() -> i32 {
    -1 // auto
}

fn default_typing_tool() -> TypingTool {
    TypingTool::Auto
}

fn ensure_post_process_defaults(settings: &mut AppSettings) -> bool {
    let mut changed = false;
    for provider in default_post_process_providers() {
        // Use match to do a single lookup - either sync existing or add new
        match settings
            .post_process_providers
            .iter_mut()
            .find(|p| p.id == provider.id)
        {
            Some(existing) => {
                // Sync supports_structured_output field for existing providers (migration)
                if existing.supports_structured_output != provider.supports_structured_output {
                    debug!(
                        "Updating supports_structured_output for provider '{}' from {} to {}",
                        provider.id,
                        existing.supports_structured_output,
                        provider.supports_structured_output
                    );
                    existing.supports_structured_output = provider.supports_structured_output;
                    changed = true;
                }
                // Kōrero (v1.3.0): sync suggested_models and is_local_provider.
                // These fields are new in v1.3.0; existing deserialized providers
                // have empty/false defaults from #[serde(default)]. Replace with
                // the canonical default values so upgrades get the full model list
                // (Gemini) and the Local badge + pull workflow (Ollama).
                if existing.suggested_models != provider.suggested_models {
                    existing.suggested_models = provider.suggested_models.clone();
                    changed = true;
                }
                if existing.is_local_provider != provider.is_local_provider {
                    existing.is_local_provider = provider.is_local_provider;
                    changed = true;
                }
                // Kōrero 1.43 (SEC-143-03): whether a built-in provider's URL
                // may be edited is not the stored file's decision.
                if existing.allow_base_url_edit != provider.allow_base_url_edit {
                    existing.allow_base_url_edit = provider.allow_base_url_edit;
                    changed = true;
                }
            }
            None => {
                // Provider doesn't exist, add it
                settings.post_process_providers.push(provider.clone());
                changed = true;
            }
        }

        if !settings.post_process_api_keys.contains_key(&provider.id) {
            settings
                .post_process_api_keys
                .insert(provider.id.clone(), String::new());
            changed = true;
        }

        let default_model = default_model_for_provider(&provider.id);
        match settings.post_process_models.get_mut(&provider.id) {
            Some(existing) => {
                // Korero (v1.2.0): auto-upgrade gemini-2.0-flash -> gemini-2.5-flash.
                // 2.5 is faster and higher quality. Users who have manually changed
                // their model to something other than the old default are unaffected.
                if provider.id == "gemini" && existing.as_str() == "gemini-2.0-flash" {
                    debug!("Migrating gemini model from gemini-2.0-flash to gemini-2.5-flash");
                    *existing = default_model.clone();
                    changed = true;
                } else if existing.is_empty() && !default_model.is_empty() {
                    *existing = default_model.clone();
                    changed = true;
                }
            }
            None => {
                settings
                    .post_process_models
                    .insert(provider.id.clone(), default_model);
                changed = true;
            }
        }
    }

    // Kōrero (v1.7.0): migrate built-in prompt text for existing users.
    // For each default prompt: if the user's stored prompt still carries the
    // previous default text (sentinel check), upgrade it to the current version.
    // Users who edited their prompt away from the default are unaffected.
    //
    // Current migration: korero_clean_transcript — replaces the old "reflow into
    // coherent prose" rule 6 (which made the model merge text across speakers and
    // destroy meeting attribution) with speaker-label preservation + a no-preamble
    // instruction. Detection sentinels: the v1.6.0 text ("Preserve exact meaning
    // and word order.") OR the v1.7.0 text ("Ensure sentences and paragraphs read
    // as coherent prose"). Either is upgraded to the current default.
    for default_prompt in &default_post_process_prompts() {
        match settings
            .post_process_prompts
            .iter_mut()
            .find(|p| p.id == default_prompt.id)
        {
            Some(existing) => {
                if existing.id == "korero_clean_transcript"
                    && (existing.prompt.contains("Preserve exact meaning and word order.")
                        || existing
                            .prompt
                            .contains("Ensure sentences and paragraphs read as coherent prose")
                        // v1.20.1: the v1.20.0 speaker-preservation wording made
                        // the model INVENT "You:" labels on single-speaker
                        // dictation. Upgrade those installs to the reworded rule 6.
                        || existing
                            .prompt
                            .contains("Keep EVERY speaker label exactly as written")
                        // Kōrero (v1.22.0): upgrade installs carrying the v1.20.1
                        // default (old rule 4) to the new disfluency / self-
                        // correction cleanup.
                        || existing
                            .prompt
                            .contains("4. Remove filler words (um, uh, like as filler)")
                        // Kōrero (UX round, 2026-09-02): upgrade installs whose
                        // prompt predates rules 5b/5c. 5b is the CONTRACT with the
                        // new deterministic formatting pass -- without it the LLM
                        // happily merges the bullets that pass just produced back
                        // into a paragraph, and the two layers fight. 5c is the
                        // list formatting itself. Sentinel: the rule 5 line with
                        // no 5b following it.
                        || (existing
                            .prompt
                            .contains("5. Preserve te reo Māori words exactly as spoken")
                            && !existing.prompt.contains("5b. PRESERVE EXISTING STRUCTURE")))
                {
                    debug!("Migrating korero_clean_transcript prompt to current default (no-invent speaker labels)");
                    existing.prompt = default_prompt.prompt.clone();
                    changed = true;
                }
            }
            None => {
                // Prompt ID missing entirely — add it
                settings.post_process_prompts.push(default_prompt.clone());
                changed = true;
            }
        }
    }

    changed
}

fn default_custom_words() -> Vec<String> {
    // Kōrero: generic NZ-English seed dictionary. Improves recognition of
    // te reo Māori and NZ-isms that Whisper/Parakeet routinely mis-transcribe.
    // Contains NO personal data (see 2026-05-30 note below). Edit via
    // Settings → Custom Words UI to add your own names/companies locally.
    vec![
        // Kōrero (2026-05-30): personal People + Companies/clients entries were
        // removed from this shipped default so the public build / installer never
        // discloses the maintainer's contacts. Add your own via Settings -> Custom Words.
        //
        // Kōrero (backlog T5, 2026-08-26): ORDER IS LOAD-BEARING. This list is
        // also the Whisper bias prompt, which is capped at 64 terms / 700 chars
        // and drops from the TAIL — so whatever sits last is what falls off the
        // budget once a user has taught a few corrections. Te reo and macron-
        // bearing terms therefore lead: they are the ones the decoder cannot
        // produce unaided. `build_bias_prompt` also sorts macron-bearing terms
        // ahead of ASCII ones at runtime, so this ordering and that rule agree
        // rather than one silently undoing the other.
        // Te reo Māori
        "whānau", "mihi", "kōrero", "mahi", "Aotearoa",
        "Tāmaki", "iwi", "hapū", "tangata", "Kōrero",
        // NZ-isms / acronyms
        "GST", "IRD", "ACC", "EPA", "FY26", "FY27",
        "KiwiSaver", "Plunket", "Te Whatu Ora",
        // Generic tooling / product terms (no personal data)
        "Monday.com", "Copilot", "M365", "OneDrive", "Replit",
        "Cowork", "Fireflies", "Tauri", "MCP", "Anthropic",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

/// Kōrero (v1.7.0, S1): in-memory settings cache registered as Tauri managed
/// state.  After the setup hook seeds this from the initial disk+keychain load,
/// every `get_settings()` call reads from RAM instead of hitting the store file
/// and the OS keychain.  `write_settings()` updates both the cache and disk
/// atomically so readers always see a consistent value.
pub struct SettingsCache(pub Arc<RwLock<AppSettings>>);

pub const SETTINGS_STORE_PATH: &str = "settings_store.json";

pub fn get_default_settings() -> AppSettings {
    #[cfg(target_os = "windows")]
    let default_shortcut = "ctrl+space";
    #[cfg(target_os = "macos")]
    let default_shortcut = "option+space";
    #[cfg(target_os = "linux")]
    let default_shortcut = "ctrl+space";
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let default_shortcut = "alt+space";

    let mut bindings = HashMap::new();
    bindings.insert(
        "transcribe".to_string(),
        ShortcutBinding {
            id: "transcribe".to_string(),
            name: "Transcribe".to_string(),
            description: "Converts your speech into text.".to_string(),
            default_binding: default_shortcut.to_string(),
            current_binding: default_shortcut.to_string(),
        },
    );
    // Kōrero (v1.14.1): alternative dictation shortcut, chosen to be pressable
    // with the RIGHT hand alone (Right Ctrl + Right Shift + Enter) for
    // one-handed use — e.g. holding the baby with the left. NOTE: the OS
    // shortcut layer doesn't distinguish left/right modifiers, so this must
    // not collide with other generic combos (ctrl+shift+space is taken by
    // post-processing). Same action as "Transcribe"; rebindable in General.
    // Missing-binding merge in load_or_create_app_settings adds this to
    // existing installs automatically.
    bindings.insert(
        "transcribe_alt".to_string(),
        ShortcutBinding {
            id: "transcribe_alt".to_string(),
            name: "Transcribe (alternative)".to_string(),
            description: "A second shortcut for dictation — handy one-handed (default: Right Ctrl + Right Shift + Enter).".to_string(),
            default_binding: "ctrl+shift+enter".to_string(),
            current_binding: "ctrl+shift+enter".to_string(),
        },
    );
    #[cfg(target_os = "windows")]
    let default_post_process_shortcut = "ctrl+shift+space";
    #[cfg(target_os = "macos")]
    let default_post_process_shortcut = "option+shift+space";
    #[cfg(target_os = "linux")]
    let default_post_process_shortcut = "ctrl+shift+space";
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let default_post_process_shortcut = "alt+shift+space";

    bindings.insert(
        "transcribe_with_post_process".to_string(),
        ShortcutBinding {
            id: "transcribe_with_post_process".to_string(),
            name: "Transcribe with Post-Processing".to_string(),
            description: "Converts your speech into text and applies AI post-processing."
                .to_string(),
            default_binding: default_post_process_shortcut.to_string(),
            current_binding: default_post_process_shortcut.to_string(),
        },
    );
    bindings.insert(
        "cancel".to_string(),
        ShortcutBinding {
            id: "cancel".to_string(),
            name: "Cancel".to_string(),
            description: "Cancels the current recording.".to_string(),
            default_binding: "escape".to_string(),
            current_binding: "escape".to_string(),
        },
    );

    AppSettings {
        bindings,
        push_to_talk: true,
        audio_feedback: false,
        audio_feedback_volume: default_audio_feedback_volume(),
        sound_theme: default_sound_theme(),
        start_hidden: default_start_hidden(),
        autostart_enabled: default_autostart_enabled(),
        update_checks_enabled: default_update_checks_enabled(),
        bias_prompt_shape: BiasPromptShape::default(),
        whisper_custom_word_matching: WordMatching::default(),
        nz_english_pass_enabled: default_nz_english_pass_enabled(),
        nz_locale_default_applied: false,
        reo_lexicon_enabled: default_reo_lexicon_enabled(),
        selected_model: "".to_string(),
        always_on_microphone: false,
        selected_microphone: None,
        clamshell_microphone: None,
        selected_output_device: None,
        translate_to_english: false,
        selected_language: default_selected_language(),
        overlay_position: default_overlay_position(),
        debug_mode: false,
        log_level: default_log_level(),
        custom_words: default_custom_words(),
        transcript_corrections: Vec::new(),
        denoise_enabled: false,
        save_crash_reports: default_save_crash_reports(),
        model_unload_timeout: ModelUnloadTimeout::default(),
        word_correction_threshold: default_word_correction_threshold(),
        history_limit: NEW_HISTORY_LIMIT,
        recording_retention_period: default_recording_retention_period(),
        history_words_days: Some(HISTORY_WORDS_DAYS),
        history_words_asked: true,
        paste_method: PasteMethod::default(),
        clipboard_handling: ClipboardHandling::default(),
        auto_submit: default_auto_submit(),
        auto_submit_key: AutoSubmitKey::default(),
        post_process_enabled: default_post_process_enabled(),
        post_process_provider_id: default_post_process_provider_id(),
        post_process_providers: default_post_process_providers(),
        post_process_api_keys: default_post_process_api_keys(),
        post_process_models: default_post_process_models(),
        post_process_prompts: default_post_process_prompts(),
        post_process_selected_prompt_id: Some("korero_clean_transcript".to_string()),
        post_process_app_routes: Vec::new(),
        meeting_recording_dir: None,
        meeting_export_dir: None,
        meeting_mic: None,
        meeting_output: None,
        tts_engine_dir: None,
        tts_engine: None,
        tts_voice_model: None,
        tts_voice: None,
        mute_while_recording: false,
        append_trailing_space: true,  // Kōrero: smoother inline dictation
        written_forms_enabled: default_written_forms_enabled(),
        known_addresses: Vec::new(),
        learning_enabled: default_learning_enabled(),
        learned_pairs: Vec::new(),
        app_language: default_app_language(),
        experimental_enabled: false,
        lazy_stream_close: false,
        keyboard_implementation: KeyboardImplementation::default(),
        show_tray_icon: default_show_tray_icon(),
        paste_delay_ms: default_paste_delay_ms(),
        typing_tool: default_typing_tool(),
        external_script_path: None,
        custom_filler_words: None,
        whisper_accelerator: WhisperAcceleratorSetting::default(),
        ort_accelerator: OrtAcceleratorSetting::default(),
        whisper_gpu_device: default_whisper_gpu_device(),
        extra_recording_buffer_ms: 0,
    }
}

impl AppSettings {
    pub fn active_post_process_provider(&self) -> Option<&PostProcessProvider> {
        self.post_process_providers
            .iter()
            .find(|provider| provider.id == self.post_process_provider_id)
    }

    pub fn post_process_provider(&self, provider_id: &str) -> Option<&PostProcessProvider> {
        self.post_process_providers
            .iter()
            .find(|provider| provider.id == provider_id)
    }

    pub fn post_process_provider_mut(
        &mut self,
        provider_id: &str,
    ) -> Option<&mut PostProcessProvider> {
        self.post_process_providers
            .iter_mut()
            .find(|provider| provider.id == provider_id)
    }
}

pub fn load_or_create_app_settings(app: &AppHandle) -> AppSettings {
    // Initialize store
    let store = app
        .store(crate::portable::store_path(SETTINGS_STORE_PATH))
        .expect("Failed to initialize store");

    let mut settings = if let Some(settings_value) = store.get("settings") {
        // Parse the entire settings object
        match serde_json::from_value::<AppSettings>(settings_value) {
            Ok(mut settings) => {
                // Kōrero 1.56 (security scan): the whole struct used to be logged here,
                // which put known email addresses and learnt transcript fragments in
                // the log file. Transcript text is never logged.
                debug!("Found existing settings");
                let default_settings = get_default_settings();
                let mut updated = false;

                // Merge default bindings into existing settings
                for (key, value) in default_settings.bindings {
                    if !settings.bindings.contains_key(&key) {
                        debug!("Adding missing binding: {}", key);
                        settings.bindings.insert(key, value);
                        updated = true;
                    }
                }

                if updated {
                    debug!("Settings updated with new bindings");
                    store.set("settings", serde_json::to_value(&settings).unwrap());
                }

                settings
            }
            Err(e) => {
                warn!("Failed to parse settings: {}", e);
                // Fall back to default settings if parsing fails
                let default_settings = get_default_settings();
                store.set("settings", serde_json::to_value(&default_settings).unwrap());
                default_settings
            }
        }
    } else {
        let default_settings = get_default_settings();
        store.set("settings", serde_json::to_value(&default_settings).unwrap());
        default_settings
    };

    // Korero (1.41.0, F13): `|` not `||` — both one-shot migrations must run.
    if ensure_post_process_defaults(&mut settings)
        | ensure_nz_locale_default(&mut settings)
        | ensure_ollama_loopback_ip(&mut settings)
    {
        store.set("settings", serde_json::to_value(&settings).unwrap());
    }

    // Kōrero: one-shot migration of any plaintext keys still in the JSON,
    // then hydrate from the keychain so the returned struct has live keys.
    // The custom Serialize impl on SecretMap guarantees the next disk write
    // will not re-emit plaintext.
    //
    // BEFORE migrating, back up settings_store.json so a partial keychain
    // failure can't silently destroy the user's plaintext keys. Migration
    // blanks values per-provider; if one provider's keychain write succeeds
    // but another fails, the succeeded provider's plaintext is gone forever
    // without this backup. The backup is taken only on the FIRST migration
    // attempt — once .pre-keychain.json.bak exists, we leave it alone so
    // a successful migration doesn't itself overwrite the safety net.
    if settings
        .post_process_api_keys
        .values()
        .any(|v| !v.is_empty())
    {
        if let Err(err) = backup_settings_before_keychain_migration(app) {
            warn!(
                "secret_store: pre-migration backup failed ({err}). Aborting migration to preserve plaintext."
            );
            // No event here — the plaintext is preserved and the user can
            // retry next launch. Emitting would be noise on every startup
            // until the backup path becomes writable.
        } else {
            let (migrated, failures) =
                settings.post_process_api_keys.migrate_plaintext_to_keyring();
            if migrated {
                debug!("secret_store: rewriting settings store after plaintext migration");
                store.set("settings", serde_json::to_value(&settings).unwrap());
            }
            emit_keychain_error(app, "migrate", failures);
        }
    }
    settings.post_process_api_keys.hydrate_from_keyring();

    // Kōrero 1.55: the pre-migration backup holds API keys in plain text.
    // Once every key in it is safely in the keychain (or was cleared by the
    // user since), it has done its job and is removed.
    retire_keychain_migration_backup(app, &settings.post_process_api_keys);

    // Kōrero (v1.11.0): seed the denoiser flag from the loaded setting at startup
    // (write_settings keeps it in sync thereafter).
    crate::denoise::set_enabled(settings.denoise_enabled);

    settings
}

/// Copy `settings_store.json` to `settings_store.pre-keychain.json.bak`
/// before keychain migration runs. Idempotent — preserves the first-ever
/// backup so a successful migration never overwrites the safety net.
///
/// Returns Err if the source can't be located OR the copy itself fails. The
/// caller treats a backup failure as a hard stop on migration (better to keep
/// plaintext on disk than lose it irrecoverably).
fn backup_settings_before_keychain_migration(app: &AppHandle) -> Result<(), String> {
    let src = crate::portable::resolve_app_data(app, SETTINGS_STORE_PATH)
        .map_err(|e| format!("could not resolve settings path: {e}"))?;
    if !src.exists() {
        // Clean install, nothing to back up. Treat as success — the migration
        // path will find no plaintext anyway and immediately no-op.
        return Ok(());
    }
    let backup = src.with_file_name("settings_store.pre-keychain.json.bak");
    if backup.exists() {
        debug!(
            "secret_store: keychain migration backup already exists at {:?}, leaving it untouched",
            backup
        );
        return Ok(());
    }
    std::fs::copy(&src, &backup)
        .map_err(|e| format!("failed to copy {:?} -> {:?}: {e}", src, backup))?;
    debug!(
        "secret_store: keychain migration backup written to {:?}",
        backup
    );
    Ok(())
}

/// Kōrero 1.55: whether the pre-migration backup may be deleted. `backup` is
/// the provider keys the backup holds, `current` the keys held after hydration,
/// and `stored` reads a provider's keychain entry.
///
/// A provider is safe when its key is in the keychain, or when the keychain
/// has none AND nothing is waiting in plain text (the user cleared it after
/// the migration). A key still in plain text, or a keychain that cannot be
/// read, keeps the backup: it may be the only copy.
fn keychain_backup_can_go(
    backup: &HashMap<String, String>,
    current: &HashMap<String, String>,
    stored: impl Fn(&str) -> crate::secret_store::Stored,
) -> bool {
    use crate::secret_store::Stored;
    backup
        .iter()
        .filter(|(_, v)| !v.trim().is_empty())
        .all(|(id, _)| match stored(id) {
            Stored::Key(_) => true,
            Stored::Absent => current.get(id).is_none_or(|v| v.is_empty()),
            Stored::Unreadable => false,
        })
}

/// The provider keys inside a settings store file (`{"settings": {...}}`).
fn keys_in_store_file(json: &serde_json::Value) -> HashMap<String, String> {
    json.get("settings")
        .and_then(|s| s.get("post_process_api_keys"))
        .and_then(|k| k.as_object())
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// Delete `settings_store.pre-keychain.json.bak` once it is no longer the
/// only copy of any key. A backup that cannot be parsed is left alone.
fn retire_keychain_migration_backup(app: &AppHandle, current: &SecretMap) {
    let Ok(src) = crate::portable::resolve_app_data(app, SETTINGS_STORE_PATH) else {
        return;
    };
    let backup = src.with_file_name("settings_store.pre-keychain.json.bak");
    if !backup.exists() {
        return;
    }
    let parsed = std::fs::read_to_string(&backup)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let Some(json) = parsed else {
        warn!("secret_store: keychain migration backup could not be read; leaving it");
        return;
    };
    let keys = keys_in_store_file(&json);
    if !keychain_backup_can_go(&keys, current, crate::secret_store::read_api_key) {
        debug!("secret_store: keychain migration backup still needed; leaving it");
        return;
    }
    match std::fs::remove_file(&backup) {
        Ok(()) => log::info!("secret_store: removed the plaintext keychain migration backup"),
        Err(e) => warn!("secret_store: could not remove the keychain migration backup: {e}"),
    }
}

pub fn get_settings(app: &AppHandle) -> AppSettings {
    // Kōrero (v1.7.0, S1): fast path — read from in-memory cache when available.
    // The cache is seeded in the setup hook after the first disk+keychain load.
    // try_state() returns None only during that initial load itself, so the slow
    // path below runs exactly once per process lifetime.
    if let Some(cache) = app.try_state::<SettingsCache>() {
        return cache
            .0
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
    }

    // Slow path: disk + OS keychain.  Used only during setup before the cache
    // is registered.
    let store = app
        .store(crate::portable::store_path(SETTINGS_STORE_PATH))
        .expect("Failed to initialize store");

    let mut settings = if let Some(settings_value) = store.get("settings") {
        serde_json::from_value::<AppSettings>(settings_value).unwrap_or_else(|_| {
            let default_settings = get_default_settings();
            store.set("settings", serde_json::to_value(&default_settings).unwrap());
            default_settings
        })
    } else {
        let default_settings = get_default_settings();
        store.set("settings", serde_json::to_value(&default_settings).unwrap());
        default_settings
    };

    // Korero (1.41.0, F13): `|` not `||` — both one-shot migrations must run.
    if ensure_post_process_defaults(&mut settings)
        | ensure_nz_locale_default(&mut settings)
        | ensure_ollama_loopback_ip(&mut settings)
    {
        store.set("settings", serde_json::to_value(&settings).unwrap());
    }

    // Kōrero: hydrate API keys from the OS keychain on every read. The disk
    // copy is always blanked by SecretMap::serialize, so this is the only path
    // by which the frontend / LLM client sees real secret material.
    settings.post_process_api_keys.hydrate_from_keyring();

    settings
}

/// Kōrero (v1.40.0, SEC-01): set once by an evaluation run before the Tauri
/// builder. While true, `write_settings` is a no-op — startup paths such as
/// `auto_select_model_if_needed` and the HandyKeys fallback call it with no
/// user action, and an eval override must never reach the live store.
pub static EVAL_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static EVAL_WRITE_WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn write_settings(app: &AppHandle, settings: AppSettings) {
    if EVAL_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        if !EVAL_WRITE_WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            log::warn!("EVAL_MODE: settings write suppressed (evaluation runs never persist)");
        }
        // Keep the in-memory cache coherent for this process only.
        if let Some(cache) = app.try_state::<crate::SettingsCache>() {
            if let Ok(mut guard) = cache.0.write() {
                *guard = settings;
            }
        }
        return;
    }
    // Kōrero (v1.11.0): keep the denoiser's process-global flag in sync with the
    // persisted setting on every write (read before `settings` is moved below).
    crate::denoise::set_enabled(settings.denoise_enabled);

    let store = app
        .store(crate::portable::store_path(SETTINGS_STORE_PATH))
        .expect("Failed to initialize store");

    // Kōrero: write secrets to the keychain BEFORE writing the JSON. The
    // SecretMap Serialize impl writes empty strings to disk regardless, so the
    // ordering is purely belt-and-braces — if anything reads the JSON between
    // the two writes it will get blanks, not plaintext.
    // Kōrero 1.45.1: compared with what the app held before this save, so only
    // a changed key is written and only a cleared key is deleted.
    let previous = app.try_state::<SettingsCache>().map(|c| {
        c.0.read()
            .unwrap_or_else(|e| e.into_inner())
            .post_process_api_keys
            .clone()
    });
    let failures = settings
        .post_process_api_keys
        .persist_to_keyring(previous.as_ref());
    emit_keychain_error(app, "save", failures);
    store.set("settings", serde_json::to_value(&settings).unwrap());

    // Kōrero (v1.7.0, S1): update the in-memory cache so subsequent
    // get_settings() calls reflect the new values without a disk round-trip.
    if let Some(cache) = app.try_state::<SettingsCache>() {
        *cache.0.write().unwrap_or_else(|e| e.into_inner()) = settings;
    }
}

pub fn get_bindings(app: &AppHandle) -> HashMap<String, ShortcutBinding> {
    let settings = get_settings(app);

    settings.bindings
}

pub fn get_stored_binding(app: &AppHandle, id: &str) -> ShortcutBinding {
    let bindings = get_bindings(app);

    // Kōrero (2026-07-25, PANIC-1): this was `.unwrap()`, which aborted the
    // process whenever settings.bindings lacked the requested id -- reachable
    // via a downgrade to an older build, a hand-edited or truncated
    // settings_store.json, a partially-written store after a crash, or a new
    // binding id shipped before its settings migration runs. It is called from
    // the shortcut layer, i.e. the callback context where a panic is least
    // recoverable and hardest to diagnose. Degrade to an inert binding and log
    // loudly instead: an unbound shortcut is a bug report, a panic is a
    // support ticket with no information in it.
    match bindings.get(id) {
        Some(binding) => binding.clone(),
        None => {
            log::error!(
                "no stored binding for id '{}' ({} bindings present) -- returning an inert \
                 placeholder. Settings may be from an older build or partially written.",
                id,
                bindings.len()
            );
            ShortcutBinding {
                id: id.to_string(),
                name: id.to_string(),
                description: String::new(),
                default_binding: String::new(),
                current_binding: String::new(),
            }
        }
    }
}

#[cfg(test)]
mod eval_knob_tests {
    use super::*;

    /// The three upstream fields with no serde default; everything else must
    /// fall back on its own default when absent from an older store.
    const MINIMAL: &str = r#"{"bindings":{},"push_to_talk":false,"audio_feedback":false}"#;

    /// Kōrero (v1.40.0): the three accuracy-round knobs must default correctly
    /// when absent from an older settings_store.json, and round-trip when set.
    #[test]
    fn serde_default_eval_knobs_absent_means_shipped_behaviour() {
        let s: AppSettings = serde_json::from_str(MINIMAL).expect("minimal object must deserialise");
        assert_eq!(s.bias_prompt_shape, BiasPromptShape::List);
        assert_eq!(s.whisper_custom_word_matching, WordMatching::Exact);
        assert!(s.reo_lexicon_enabled);
        // Korero (v1.40.0, R1.1): the NZ pass is a separate knob and defaults on,
        // so an older settings_store.json keeps exactly the shipped behaviour.
        assert!(s.nz_english_pass_enabled);
    }

    /// Kōrero 1.50: figures are on for an older store and for a new install,
    /// and the switch round-trips.
    #[test]
    fn written_forms_default_on_and_round_trips() {
        let s: AppSettings = serde_json::from_str(MINIMAL).unwrap();
        assert!(s.written_forms_enabled);
        assert!(get_default_settings().written_forms_enabled);
        let s: AppSettings = serde_json::from_str(
            r#"{"bindings":{},"push_to_talk":false,"audio_feedback":false,"written_forms_enabled":false}"#,
        )
        .unwrap();
        assert!(!s.written_forms_enabled);
    }

    /// Kōrero 1.51: an older store has no known addresses, and a list round-trips.
    #[test]
    fn known_addresses_default_empty_and_round_trip() {
        let s: AppSettings = serde_json::from_str(MINIMAL).unwrap();
        assert!(s.known_addresses.is_empty());
        let s: AppSettings = serde_json::from_str(
            r#"{"bindings":{},"push_to_talk":false,"audio_feedback":false,"known_addresses":["nic@kyt.nz"]}"#,
        )
        .unwrap();
        assert_eq!(s.known_addresses, vec!["nic@kyt.nz".to_string()]);
    }

    /// R1.1: the two knobs must be independently settable -- that is the whole
    /// point of the split, and a single-knob regression would silently return.
    #[test]
    fn serde_nz_pass_and_lexicon_are_independent() {
        let s: AppSettings = serde_json::from_str(
            r#"{"bindings":{},"push_to_talk":false,"audio_feedback":false,"reo_lexicon_enabled":false}"#,
        )
        .unwrap();
        assert!(!s.reo_lexicon_enabled);
        assert!(s.nz_english_pass_enabled, "lexicon off must not imply pass off");
        let s: AppSettings = serde_json::from_str(
            r#"{"bindings":{},"push_to_talk":false,"audio_feedback":false,"nz_english_pass_enabled":false}"#,
        )
        .unwrap();
        assert!(!s.nz_english_pass_enabled);
        assert!(s.reo_lexicon_enabled, "pass off must not imply lexicon off");
    }

    #[test]
    fn serde_default_eval_knobs_round_trip() {
        let s: AppSettings = serde_json::from_str(
            r#"{"bindings":{},"push_to_talk":false,"audio_feedback":false,"bias_prompt_shape":"sentence","whisper_custom_word_matching":"fuzzy","reo_lexicon_enabled":false}"#,
        )
        .unwrap();
        assert_eq!(s.bias_prompt_shape, BiasPromptShape::Sentence);
        assert_eq!(s.whisper_custom_word_matching, WordMatching::Fuzzy);
        assert!(!s.reo_lexicon_enabled);
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"bias_prompt_shape\":\"sentence\""));
    }

    /// RT-code #8 (Ship-first): the meaningful test for the update-check gate
    /// is the serde default, not a tautological helper.
    #[test]
    fn serde_default_update_checks_enabled() {
        let s: AppSettings = serde_json::from_str(MINIMAL).unwrap();
        assert!(s.update_checks_enabled);
        let s: AppSettings = serde_json::from_str(
            r#"{"bindings":{},"push_to_talk":false,"audio_feedback":false,"update_checks_enabled":false}"#,
        )
        .unwrap();
        assert!(!s.update_checks_enabled);
    }
}

/// Kōrero 1.58 (D1): meeting device choices.
#[cfg(test)]
mod korero_meeting_device_tests {
    use super::*;

    #[test]
    fn an_older_store_records_meetings_as_before() {
        let s: AppSettings = serde_json::from_str(
            r#"{"bindings":{},"push_to_talk":false,"audio_feedback":false,"selected_microphone":"Microphone (BRIO)"}"#,
        )
        .unwrap();
        assert_eq!(s.meeting_mic, None, "None = the dictation microphone");
        assert_eq!(
            s.meeting_output, None,
            "None = follow Windows' default output"
        );
        assert_eq!(get_default_settings().meeting_mic, None);
        assert_eq!(get_default_settings().meeting_output, None);
    }

    #[test]
    fn choosing_a_meeting_microphone_never_changes_the_dictation_one() {
        let mut s = get_default_settings();
        s.selected_microphone = Some("Headset Microphone".into());
        s.selected_output_device = Some("Speakers".into());
        let brio = MeetingDevice {
            id: "{0.0.1.00000000}.{brio}".into(),
            name: "Microphone (Logitech BRIO)".into(),
        };
        apply_meeting_device(&mut s, false, Some(brio.clone()));
        assert_eq!(s.meeting_mic, Some(brio));
        assert_eq!(s.selected_microphone.as_deref(), Some("Headset Microphone"));
        let pro = MeetingDevice {
            id: "{0.0.0.00000000}.{prox2}".into(),
            name: "Headphones (PRO X 2)".into(),
        };
        apply_meeting_device(&mut s, true, Some(pro.clone()));
        assert_eq!(s.meeting_output, Some(pro));
        assert_eq!(s.selected_output_device.as_deref(), Some("Speakers"));
        apply_meeting_device(&mut s, false, None);
        assert_eq!(s.meeting_mic, None);
        assert_eq!(s.selected_microphone.as_deref(), Some("Headset Microphone"));
        // Round-trips through the store.
        let back: AppSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.meeting_output, s.meeting_output);
    }
}

/// Kōrero (1.41.0, F13): New Zealand English is ON out of the box, for new
/// installs AND for existing ones that inherited the old "en" default.
#[cfg(test)]
mod korero_f13_nz_default_tests {
    use super::*;

    const MINIMAL: &str = r#"{"bindings":{},"push_to_talk":false,"audio_feedback":false}"#;

    #[test]
    fn default_settings_run_the_nz_pass() {
        // The whole of F13 in one assertion: the pass runs only when BOTH the
        // knob is on AND the language is the NZ locale. Before 1.41.0 the
        // second half was false for every default install.
        let s = get_default_settings();
        assert!(s.nz_english_pass_enabled);
        assert!(
            crate::audio_toolkit::is_nz_locale(&s.selected_language),
            "default language {:?} does not run the NZ pass",
            s.selected_language
        );
    }

    #[test]
    fn an_older_store_without_a_language_gets_en_nz() {
        let s: AppSettings = serde_json::from_str(MINIMAL).unwrap();
        assert!(crate::audio_toolkit::is_nz_locale(&s.selected_language));
        assert!(!s.nz_locale_default_applied, "an older store has never run the switch");
    }

    #[test]
    fn an_inherited_en_is_switched_once_and_only_once() {
        let mut s: AppSettings = serde_json::from_str(
            r#"{"bindings":{},"push_to_talk":false,"audio_feedback":false,"selected_language":"en"}"#,
        )
        .unwrap();
        assert!(ensure_nz_locale_default(&mut s), "first run must report a change");
        assert_eq!(s.selected_language, "en-NZ");
        assert!(s.nz_locale_default_applied);

        // The user then turns "New Zealand English" OFF. That choice must stick.
        s.selected_language = "en".to_string();
        assert!(!ensure_nz_locale_default(&mut s), "second run must be a no-op");
        assert_eq!(s.selected_language, "en");

        // And the flag survives a save/load round trip.
        let back: AppSettings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(back.nz_locale_default_applied);
    }

    #[test]
    fn other_languages_and_auto_are_never_touched() {
        for lang in ["auto", "mi", "fr", "zh-Hans", "en-NZ"] {
            let mut s: AppSettings = serde_json::from_str(MINIMAL).unwrap();
            s.selected_language = lang.to_string();
            ensure_nz_locale_default(&mut s);
            assert_eq!(s.selected_language, lang, "{lang} was changed");
            assert!(s.nz_locale_default_applied);
        }
    }
}

#[cfg(test)]
mod korero_trust_1_55_tests {
    use super::*;
    use crate::secret_store::Stored;

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn a_new_install_starts_on_the_local_provider() {
        let s = get_default_settings();
        assert_eq!(s.post_process_provider_id, "ollama");
        assert!(s
            .post_process_providers
            .iter()
            .find(|p| p.id == s.post_process_provider_id)
            .is_some_and(|p| p.is_local_provider));
        assert!(!s.post_process_enabled);
    }

    #[test]
    fn a_saved_provider_is_kept() {
        let json = r#"{"bindings":{},"push_to_talk":false,"audio_feedback":false,"post_process_provider_id":"deepseek"}"#;
        let s: AppSettings = serde_json::from_str(json).unwrap();
        assert_eq!(s.post_process_provider_id, "deepseek");
    }

    #[test]
    fn backup_goes_only_when_every_key_is_safe() {
        let backup = map(&[("deepseek", "sk-1"), ("openai", ""), ("groq", "gk-2")]);
        let blank = map(&[("deepseek", ""), ("openai", ""), ("groq", "")]);
        // Both keys in the keychain: the backup is no longer needed.
        assert!(keychain_backup_can_go(&backup, &blank, |_| Stored::Key("x".into())));
        // One key cleared by the user since (absent, nothing waiting): fine.
        assert!(keychain_backup_can_go(&backup, &blank, |id| if id == "groq" {
            Stored::Absent
        } else {
            Stored::Key("x".into())
        }));
        // A key still waiting in plain text: the backup stays.
        let waiting = map(&[("deepseek", ""), ("openai", ""), ("groq", "gk-2")]);
        assert!(!keychain_backup_can_go(&backup, &waiting, |id| if id == "groq" {
            Stored::Absent
        } else {
            Stored::Key("x".into())
        }));
        // A keychain that cannot be read: the backup stays.
        assert!(!keychain_backup_can_go(&backup, &blank, |_| Stored::Unreadable));
        // A backup with no keys in it can always go.
        assert!(keychain_backup_can_go(&map(&[("openai", "")]), &blank, |_| Stored::Unreadable));
    }

    #[test]
    fn keys_are_read_from_a_store_file() {
        let json: serde_json::Value = serde_json::from_str(
            r#"{"settings":{"post_process_api_keys":{"deepseek":"sk-1","openai":""}}}"#,
        )
        .unwrap();
        assert_eq!(keys_in_store_file(&json), map(&[("deepseek", "sk-1"), ("openai", "")]));
        assert!(keys_in_store_file(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn ollama_default_moves_to_the_ip_and_a_typed_address_stays() {
        let mut s = get_default_settings();
        let set = |s: &mut AppSettings, id: &str, url: &str| {
            s.post_process_providers
                .iter_mut()
                .find(|p| p.id == id)
                .unwrap()
                .base_url = url.to_string();
        };
        let get = |s: &AppSettings, id: &str| {
            s.post_process_providers
                .iter()
                .find(|p| p.id == id)
                .unwrap()
                .base_url
                .clone()
        };
        set(&mut s, "ollama", "http://localhost:11434/v1/");
        set(&mut s, "custom", "http://localhost:11434/v1");
        assert!(ensure_ollama_loopback_ip(&mut s));
        assert_eq!(get(&s, "ollama"), "http://127.0.0.1:11434/v1");
        assert_eq!(
            get(&s, "custom"),
            "http://localhost:11434/v1",
            "custom is the person's own"
        );
        assert!(!ensure_ollama_loopback_ip(&mut s), "second run is a no-op");

        set(&mut s, "ollama", "http://localhost:11500/v1");
        assert!(
            !ensure_ollama_loopback_ip(&mut s),
            "a typed port is left alone"
        );
    }

    #[test]
    fn unused_custom_default_moves_to_the_ip_and_one_in_use_stays() {
        let custom = |s: &AppSettings| {
            s.post_process_providers
                .iter()
                .find(|p| p.id == "custom")
                .unwrap()
                .base_url
                .clone()
        };
        let mut s = get_default_settings();
        assert_eq!(custom(&s), "http://127.0.0.1:8080/v1", "new installs");

        let set_old = |s: &mut AppSettings| {
            s.post_process_providers
                .iter_mut()
                .find(|p| p.id == "custom")
                .unwrap()
                .base_url = "http://localhost:8080/v1/".to_string();
        };
        set_old(&mut s);
        s.post_process_provider_id = "custom".to_string();
        assert!(!ensure_custom_loopback_ip(&mut s), "in use: left alone");
        assert_eq!(custom(&s), "http://localhost:8080/v1/");

        s.post_process_provider_id = "ollama".to_string();
        assert!(ensure_custom_loopback_ip(&mut s));
        assert_eq!(custom(&s), "http://127.0.0.1:8080/v1");
        assert!(!ensure_custom_loopback_ip(&mut s), "second run is a no-op");
    }
}

#[cfg(test)]
mod korero_paste_method_1_58_tests {
    use super::*;

    /// A saved settings file that names the external-script method, as a
    /// hand-edited or copied-in settings_store.json would.
    const SAVED: &str = r#"{"bindings":{},"push_to_talk":false,"audio_feedback":false,"paste_method":"external_script","external_script_path":"C:\\Temp\\paste.bat"}"#;

    #[test]
    fn saved_external_script_pastes_with_ctrl_v_on_windows() {
        let s: AppSettings = serde_json::from_str(SAVED).unwrap();
        assert_eq!(s.paste_method, PasteMethod::ExternalScript);
        let effective = effective_paste_method(s.paste_method);
        if cfg!(windows) {
            assert_eq!(effective, PasteMethod::CtrlV);
        } else {
            assert_eq!(effective, PasteMethod::ExternalScript);
        }
    }

    #[test]
    fn other_paste_methods_are_unchanged() {
        for m in [
            PasteMethod::CtrlV,
            PasteMethod::Direct,
            PasteMethod::None,
            PasteMethod::ShiftInsert,
            PasteMethod::CtrlShiftV,
        ] {
            assert_eq!(effective_paste_method(m), m);
        }
    }

    /// The paste itself and both settings commands go through the same rule.
    #[test]
    fn paste_and_settings_commands_use_the_effective_method() {
        let clip = include_str!("clipboard.rs");
        assert!(clip.contains("let paste_method = effective_paste_method(settings.paste_method);"));
        let shortcut = include_str!("shortcut/mod.rs");
        let start = shortcut.find("pub fn change_paste_method_setting").unwrap();
        let body = &shortcut[start..start + shortcut[start..].find("\n}").unwrap()];
        assert!(body.contains("effective_paste_method("), "{body}");
        let start = shortcut
            .find("pub fn change_external_script_path_setting")
            .unwrap();
        let body = &shortcut[start..start + shortcut[start..].find("\n}").unwrap()];
        assert!(body.contains("cfg!(windows)"), "{body}");
    }
}
