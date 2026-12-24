use crate::audio_toolkit::{apply_custom_words, filter_transcription_output};
use crate::managers::audio::AudioRecordingManager;
use crate::managers::engine_slot::{EngineSlot, Lease, NoEngine};
use crate::managers::model::{EngineType, ModelManager};
use crate::settings::{
    get_settings, ModelUnloadTimeout, OrtAcceleratorSetting, WhisperAcceleratorSetting,
};
use anyhow::Result;
use log::{debug, error, info, warn};
use serde::Serialize;
use specta::Type;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime};
use tauri::{AppHandle, Emitter, Manager};
use transcribe_rs::{
    onnx::{
        canary::CanaryModel,
        cohere::CohereModel,
        gigaam::GigaAMModel,
        moonshine::{MoonshineModel, MoonshineVariant, StreamingModel},
        parakeet::{ParakeetModel, ParakeetParams, TimestampGranularity},
        sense_voice::{SenseVoiceModel, SenseVoiceParams},
        Quantization,
    },
    whisper_cpp::{WhisperEngine, WhisperInferenceParams},
    SpeechModel, TranscribeOptions,
};

/// The longest one job waits for another to finish with the speech engine.
/// Background jobs use it a piece at a time, so a wait is normally seconds.
const ENGINE_WAIT: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, Serialize)]
pub struct ModelStateEvent {
    pub event_type: String,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub error: Option<String>,
}

enum LoadedEngine {
    Whisper(WhisperEngine),
    Parakeet(ParakeetModel),
    Moonshine(MoonshineModel),
    MoonshineStreaming(StreamingModel),
    SenseVoice(SenseVoiceModel),
    GigaAM(GigaAMModel),
    Canary(CanaryModel),
    Cohere(CohereModel),
    Cohere2(crate::cohere2::Cohere2Model),
}

/// RAII guard that clears the `is_loading` flag and notifies waiters on drop.
/// Ensures the loading flag is always reset, even on early returns or panics.
pub struct LoadingGuard {
    is_loading: Arc<Mutex<bool>>,
    loading_condvar: Arc<Condvar>,
}

impl Drop for LoadingGuard {
    fn drop(&mut self) {
        let mut is_loading = self.is_loading.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *is_loading = false;
        self.loading_condvar.notify_all();
    }
}

/// Kōrero 1.61: claims the loading slot, waiting up to `limit` for a load in
/// progress to end first. None if it is still loading by then.
fn claim_loading(
    is_loading: &Arc<Mutex<bool>>,
    loading_condvar: &Arc<Condvar>,
    limit: Duration,
) -> Option<LoadingGuard> {
    let flag = is_loading
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut flag, _) = loading_condvar
        .wait_timeout_while(flag, limit, |busy| *busy)
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if *flag {
        return None;
    }
    *flag = true;
    Some(LoadingGuard {
        is_loading: Arc::clone(is_loading),
        loading_condvar: Arc::clone(loading_condvar),
    })
}

#[cfg(test)]
mod claim_loading_tests {
    use super::*;

    #[test]
    fn a_claim_waits_for_the_load_in_progress_then_takes_the_slot() {
        let (flag, cv) = (Arc::new(Mutex::new(false)), Arc::new(Condvar::new()));
        let first = claim_loading(&flag, &cv, Duration::ZERO).expect("the slot was free");
        assert!(claim_loading(&flag, &cv, Duration::ZERO).is_none(), "taken");
        assert!(
            claim_loading(&flag, &cv, Duration::from_millis(20)).is_none(),
            "still taken"
        );
        let ends = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(first);
        });
        let t = std::time::Instant::now();
        let second = claim_loading(&flag, &cv, Duration::from_secs(10));
        assert!(second.is_some(), "it went on once the first load ended");
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(*flag.lock().unwrap());
        drop(second);
        assert!(!*flag.lock().unwrap());
        ends.join().unwrap();
    }
}

/// Kōrero (v1.40.0, M1d): what the engine said versus what the user gets.
/// `raw` is the engine text before `collapse_repeats`; `text` is the final
/// output of the same post-engine chain dictation uses.
#[derive(Debug, Clone, Default)]
pub struct TranscribeTrace {
    pub raw: String,
    pub text: String,
    /// The exact `initial_prompt` handed to whisper.cpp (None on Parakeet).
    pub initial_prompt: Option<String>,
    /// The language the engine was actually asked for ("auto" when detected).
    pub effective_language: String,
    /// True when the M3 echo guard removed a leading prompt echo.
    pub echo_stripped: bool,
}

#[derive(Clone)]
pub struct TranscriptionManager {
    /// Kōrero (v1.40.0, M1d): traces from `transcribe_traced`, drained once by
    /// the eval harness so callers through `transcribe()` stay unchanged.
    ///
    /// A Vec, not a slot: `transcribe_wav_chunked` splits at 300 s
    /// (`meeting.rs` CHUNK_SAMPLES), so a ~10-minute evaluation take calls
    /// `transcribe()` twice and a single slot would keep only the last chunk —
    /// halving the raw text the macron-restored metric is computed from.
    traces: Arc<Mutex<Vec<TranscribeTrace>>>,
    engine: Arc<EngineSlot<LoadedEngine>>,
    model_manager: Arc<ModelManager>,
    app_handle: AppHandle,
    current_model_id: Arc<Mutex<Option<String>>>,
    last_activity: Arc<AtomicU64>,
    shutdown_signal: Arc<AtomicBool>,
    watcher_handle: Arc<Mutex<Option<thread::JoinHandle<()>>>>,
    is_loading: Arc<Mutex<bool>>,
    loading_condvar: Arc<Condvar>,
}

/// Kōrero 1.60: New Zealand English is English to a model, and most lists say only "en".
/// Compared unfolded, "en-NZ" was refused and the model guessed the language itself.
fn model_takes_language(supported: &[String], chosen: &str) -> bool {
    let engine = crate::audio_toolkit::fold_locale_for_engine(chosen);
    supported.is_empty() || supported.iter().any(|l| l == chosen || l == engine)
}

#[cfg(test)]
mod language_tests {
    use super::model_takes_language;

    #[test]
    fn nz_english_is_english_to_a_model() {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(model_takes_language(&list(&["en", "fr"]), "en-NZ"));
        assert!(!model_takes_language(&list(&["fr"]), "en-NZ"));
        assert!(!model_takes_language(&list(&["en"]), "mi"));
        assert!(model_takes_language(&list(&["zh-Hans"]), "zh-Hans"));
        assert!(model_takes_language(&[], "en-NZ"));
    }
}

impl TranscriptionManager {
    pub fn new(app_handle: &AppHandle, model_manager: Arc<ModelManager>) -> Result<Self> {
        let manager = Self {
            engine: Arc::new(EngineSlot::new()),
            model_manager,
            app_handle: app_handle.clone(),
            current_model_id: Arc::new(Mutex::new(None)),
            last_activity: Arc::new(AtomicU64::new(Self::now_ms())),
            shutdown_signal: Arc::new(AtomicBool::new(false)),
            watcher_handle: Arc::new(Mutex::new(None)),
            is_loading: Arc::new(Mutex::new(false)),
            loading_condvar: Arc::new(Condvar::new()),
            traces: Arc::new(Mutex::new(Vec::new())),
        };

        // Start the idle watcher
        {
            let app_handle_cloned = app_handle.clone();
            let manager_cloned = manager.clone();
            let shutdown_signal = manager.shutdown_signal.clone();
            let handle = thread::spawn(move || {
                debug!("Idle watcher thread started");
                while !shutdown_signal.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_secs(10)); // Check every 10 seconds

                    // Check shutdown signal again after sleep
                    if shutdown_signal.load(Ordering::Relaxed) {
                        break;
                    }

                    let settings = get_settings(&app_handle_cloned);
                    let timeout = settings.model_unload_timeout;

                    // Skip Immediately â€” that variant is handled by
                    // maybe_unload_immediately() after each transcription.
                    // Treating it as 0s here would unload the model mid-recording.
                    if timeout == ModelUnloadTimeout::Immediately {
                        continue;
                    }

                    // While recording, keep the idle timer fresh so the
                    // model is never unloaded mid-session.
                    let is_recording = app_handle_cloned
                        .try_state::<Arc<AudioRecordingManager>>()
                        .map_or(false, |a| a.is_recording());
                    if is_recording
                        || crate::meeting::is_meeting_active()
                        || manager_cloned.engine.is_busy()
                    {
                        manager_cloned.touch_activity();
                        continue;
                    }

                    if let Some(limit_seconds) = timeout.to_seconds() {
                        let last = manager_cloned.last_activity.load(Ordering::Relaxed);
                        let now_ms = TranscriptionManager::now_ms();
                        let idle_ms = now_ms.saturating_sub(last);
                        let limit_ms = limit_seconds * 1000;

                        if idle_ms > limit_ms {
                            // idle -> unload
                            if manager_cloned.is_model_loaded() {
                                let unload_start = std::time::Instant::now();
                                info!(
                                    "Model idle for {}s (limit: {}s), unloading",
                                    idle_ms / 1000,
                                    limit_seconds
                                );
                                if manager_cloned.unload_if_idle() {
                                    let unload_duration = unload_start.elapsed();
                                    info!(
                                        "Model unloaded due to inactivity (took {}ms)",
                                        unload_duration.as_millis()
                                    );
                                }
                            }
                        }
                    }
                }
                debug!("Idle watcher thread shutting down gracefully");
            });
            *manager.watcher_handle.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(handle);
        }

        Ok(manager)
    }

    /// A speech model is loaded. True while a job is using it too.
    pub fn is_model_loaded(&self) -> bool {
        self.engine.is_loaded()
    }

    /// Atomically check whether a model load is in progress and, if not, mark
    /// one as starting. Returns a [`LoadingGuard`] whose [`Drop`] impl will
    /// clear the flag and wake waiters. Returns `None` if a load is already in
    /// progress.
    pub fn try_start_loading(&self) -> Option<LoadingGuard> {
        claim_loading(&self.is_loading, &self.loading_condvar, Duration::ZERO)
    }

    /// Kōrero 1.61: as `try_start_loading`, but first waits up to `limit` for a
    /// load in progress, such as the one at start-up, to end.
    pub fn start_loading_when_free(&self, limit: Duration) -> Option<LoadingGuard> {
        claim_loading(&self.is_loading, &self.loading_condvar, limit)
    }

    pub fn unload_model(&self) -> Result<()> {
        let unload_start = std::time::Instant::now();
        debug!("Starting to unload model");

        // A job still using the engine finishes on it; it is freed after that.
        self.engine.clear();
        self.note_unloaded();

        let unload_duration = unload_start.elapsed();
        debug!(
            "Model unloaded manually (took {}ms)",
            unload_duration.as_millis()
        );
        Ok(())
    }

    /// Kōrero 1.59: unload only if no job has the engine or is waiting for it.
    /// For every unload the person didn't ask for.
    fn unload_if_idle(&self) -> bool {
        let Some(engine) = self.engine.take_if_idle() else {
            return false;
        };
        drop(engine);
        self.note_unloaded();
        true
    }

    fn note_unloaded(&self) {
        *self
            .current_model_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        let _ = self.app_handle.emit(
            "model-state-changed",
            ModelStateEvent {
                event_type: "unloaded".to_string(),
                model_id: None,
                model_name: None,
                error: None,
            },
        );
    }

    /// Kōrero 1.43 (F-143-VRAM): free the speech model's graphics memory so a
    /// local AI model about to read a long transcript has the card to itself.
    /// Measured on the test laptop: with the speech model resident, a 12 GB
    /// card overflowed and the local model read prompts at 71 tokens/s instead
    /// of 1,414.
    ///
    /// Never waits and never interrupts: if a load is under way or a
    /// transcription holds the engine, it does nothing and returns false.
    /// Holding `is_loading` for the whole step means no load can start
    /// half-way. The next dictation or transcription reloads the model, as it
    /// does after the idle unload.
    pub fn release_for_local_llm(&self) -> bool {
        let is_loading = self
            .is_loading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *is_loading {
            return false;
        }
        let freed = self.unload_if_idle();
        drop(is_loading);
        freed
    }

    fn now_ms() -> u64 {
        // Korero: unwrap_or_default returns Duration::ZERO on the impossible
        // case of a pre-1970 system clock. The idle-timer keeps working
        // with stale data rather than panicking.
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }

    /// Reset the idle timer to now.
    fn touch_activity(&self) {
        self.last_activity.store(Self::now_ms(), Ordering::Relaxed);
    }

    /// Unloads the model immediately if the setting is enabled and the model is loaded
    pub fn maybe_unload_immediately(&self, context: &str) {
        let settings = get_settings(&self.app_handle);
        if settings.model_unload_timeout == ModelUnloadTimeout::Immediately
            && self.unload_if_idle()
        {
            info!("Unloaded the model immediately after {}", context);
        }
    }

    pub fn load_model(&self, model_id: &str) -> Result<()> {
        let load_start = std::time::Instant::now();
        debug!("Starting to load model: {}", model_id);

        // Emit loading started event
        let _ = self.app_handle.emit(
            "model-state-changed",
            ModelStateEvent {
                event_type: "loading_started".to_string(),
                model_id: Some(model_id.to_string()),
                model_name: None,
                error: None,
            },
        );

        let model_info = self
            .model_manager
            .get_model_info(model_id)
            .ok_or_else(|| anyhow::anyhow!("Model not found: {}", model_id))?;

        if !model_info.is_downloaded {
            let error_msg = "Model not downloaded";
            let _ = self.app_handle.emit(
                "model-state-changed",
                ModelStateEvent {
                    event_type: "loading_failed".to_string(),
                    model_id: Some(model_id.to_string()),
                    model_name: Some(model_info.name.clone()),
                    error: Some(error_msg.to_string()),
                },
            );
            return Err(anyhow::anyhow!(error_msg));
        }

        let model_path = self.model_manager.get_model_path(model_id)?;

        // Create appropriate engine based on model type
        let emit_loading_failed = |error_msg: &str| {
            let _ = self.app_handle.emit(
                "model-state-changed",
                ModelStateEvent {
                    event_type: "loading_failed".to_string(),
                    model_id: Some(model_id.to_string()),
                    model_name: Some(model_info.name.clone()),
                    error: Some(error_msg.to_string()),
                },
            );
        };

        // Korero (v1.19.3): Canary's NeMo conformer-aed ONNX graph has a Reshape
        // node the DirectML execution provider cannot run (inference fails with
        // "Non-zero status ... Reshape node 'node_view'", 0x8007023E). It runs
        // correctly on CPU, so force the CPU EP for Canary regardless of the
        // user's ort_accelerator setting -- and re-apply their preference for
        // every other engine. Must happen BEFORE load: the EP is chosen when the
        // ONNX session is created.
        if matches!(model_info.engine_type, EngineType::Canary) {
            transcribe_rs::accel::set_ort_accelerator(transcribe_rs::accel::OrtAccelerator::CpuOnly);
            log::warn!(
                "Canary model: forcing CPU execution provider (DirectML is incompatible with its ONNX graph)."
            );
        } else {
            apply_accelerator_settings(&self.app_handle);
        }

        let loaded_engine = match model_info.engine_type {
            EngineType::Whisper => {
                let engine = WhisperEngine::load(&model_path).map_err(|e| {
                    let error_msg = format!("Failed to load whisper model {}: {}", model_id, e);
                    emit_loading_failed(&error_msg);
                    anyhow::anyhow!(error_msg)
                })?;
                LoadedEngine::Whisper(engine)
            }
            EngineType::Parakeet => {
                let engine =
                    ParakeetModel::load(&model_path, &Quantization::Int8).map_err(|e| {
                        let error_msg =
                            format!("Failed to load parakeet model {}: {}", model_id, e);
                        emit_loading_failed(&error_msg);
                        anyhow::anyhow!(error_msg)
                    })?;
                LoadedEngine::Parakeet(engine)
            }
            EngineType::Moonshine => {
                let engine = MoonshineModel::load(
                    &model_path,
                    MoonshineVariant::Base,
                    &Quantization::default(),
                )
                .map_err(|e| {
                    let error_msg = format!("Failed to load moonshine model {}: {}", model_id, e);
                    emit_loading_failed(&error_msg);
                    anyhow::anyhow!(error_msg)
                })?;
                LoadedEngine::Moonshine(engine)
            }
            EngineType::MoonshineStreaming => {
                let engine = StreamingModel::load(&model_path, 0, &Quantization::default())
                    .map_err(|e| {
                        let error_msg = format!(
                            "Failed to load moonshine streaming model {}: {}",
                            model_id, e
                        );
                        emit_loading_failed(&error_msg);
                        anyhow::anyhow!(error_msg)
                    })?;
                LoadedEngine::MoonshineStreaming(engine)
            }
            EngineType::SenseVoice => {
                let engine =
                    SenseVoiceModel::load(&model_path, &Quantization::Int8).map_err(|e| {
                        let error_msg =
                            format!("Failed to load SenseVoice model {}: {}", model_id, e);
                        emit_loading_failed(&error_msg);
                        anyhow::anyhow!(error_msg)
                    })?;
                LoadedEngine::SenseVoice(engine)
            }
            EngineType::GigaAM => {
                let engine = GigaAMModel::load(&model_path, &Quantization::Int8).map_err(|e| {
                    let error_msg = format!("Failed to load gigaam model {}: {}", model_id, e);
                    emit_loading_failed(&error_msg);
                    anyhow::anyhow!(error_msg)
                })?;
                LoadedEngine::GigaAM(engine)
            }
            EngineType::Canary => {
                let engine = CanaryModel::load(&model_path, &Quantization::Int8).map_err(|e| {
                    let error_msg = format!("Failed to load canary model {}: {}", model_id, e);
                    emit_loading_failed(&error_msg);
                    anyhow::anyhow!(error_msg)
                })?;
                LoadedEngine::Canary(engine)
            }
            EngineType::Cohere => {
                let engine = CohereModel::load(&model_path, &Quantization::Int8).map_err(|e| {
                    let error_msg = format!("Failed to load cohere model {}: {}", model_id, e);
                    emit_loading_failed(&error_msg);
                    anyhow::anyhow!(error_msg)
                })?;
                LoadedEngine::Cohere(engine)
            }
            EngineType::Cohere2 => {
                let engine = crate::cohere2::Cohere2Model::load(&model_path).map_err(|e| {
                    let error_msg =
                        format!("Failed to load Cohere Transcribe 2 {}: {}", model_id, e);
                    emit_loading_failed(&error_msg);
                    anyhow::anyhow!(error_msg)
                })?;
                LoadedEngine::Cohere2(engine)
            }
        };

        // Update the current engine and model ID
        self.engine.set(loaded_engine);
        {
            let mut current_model = self.current_model_id.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            *current_model = Some(model_id.to_string());
        }

        // Reset idle timer so the watcher doesn't immediately unload a just-loaded model
        self.touch_activity();

        // Emit loading completed event
        let _ = self.app_handle.emit(
            "model-state-changed",
            ModelStateEvent {
                event_type: "loading_completed".to_string(),
                model_id: Some(model_id.to_string()),
                model_name: Some(model_info.name.clone()),
                error: None,
            },
        );

        let load_duration = load_start.elapsed();
        debug!(
            "Successfully loaded transcription model: {} (took {}ms)",
            model_id,
            load_duration.as_millis()
        );
        Ok(())
    }

    /// Kicks off the model loading in a background thread if it is not already loaded.
    ///
    /// korero-initiate-load-guard: claims the loading slot via the RAII
    /// LoadingGuard so the is_loading flag is ALWAYS cleared (and waiters on
    /// loading_condvar woken) when loading finishes -- including if load_model
    /// PANICS inside native engine code (e.g. a DirectML/Parakeet reload failure
    /// after an idle unload). The previous version set/cleared the flag by hand
    /// in the spawned thread; an unwinding panic skipped the clear, leaving
    /// is_loading = true forever, so every later transcribe() blocked on the
    /// condvar indefinitely -- shortcuts recorded but produced no text until the
    /// app was restarted. Mirrors switch_active_model's guard usage.
    pub fn initiate_model_load(&self) {
        // Claim the slot. None => a load is already in progress.
        let guard = match self.try_start_loading() {
            Some(g) => g,
            None => return,
        };
        // Already loaded -> nothing to do; guard drops here and clears the flag.
        if self.is_model_loaded() {
            return;
        }
        let self_clone = self.clone();
        thread::spawn(move || {
            // Move the guard in: its Drop clears is_loading and notifies waiters
            // on EVERY exit path, including an unwinding panic from load_model.
            let _guard = guard;
            let settings = get_settings(&self_clone.app_handle);
            if let Err(e) = self_clone.load_model(&settings.selected_model) {
                error!("Failed to load model: {}", e);
            }
        });
    }

    /// Wait for a load in progress to end, however it ends.
    fn wait_for_load(&self) {
        let mut is_loading = self
            .is_loading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *is_loading {
            is_loading = self
                .loading_condvar
                .wait(is_loading)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Kōrero 1.59 (N1): the engine, for one job. `is_loading` is never held
    /// while waiting: a dictation that starts meanwhile must not block on it.
    fn borrow_engine(&self) -> Result<Lease<'_, LoadedEngine>> {
        let got = self.engine.borrow(
            ENGINE_WAIT,
            || self.wait_for_load(),
            || self.initiate_model_load(),
        );
        got.map_err(|why| match why {
            NoEngine::Empty => anyhow::anyhow!("Model is not loaded for transcription."),
            NoEngine::TimedOut => {
                anyhow::anyhow!("The speech model is still busy with other work.")
            }
        })
    }

    pub fn get_current_model(&self) -> Option<String> {
        let current_model = self.current_model_id.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        current_model.clone()
    }

    pub fn transcribe(&self, audio: Vec<f32>) -> Result<String> {
        self.transcribe_traced(audio).map(|t| t.text)
    }

    /// Kōrero (v1.40.0, M1d): drain the accumulated traces, merged into one
    /// (eval harness only). `raw` and `text` are the chunks joined in order —
    /// so a multi-chunk file yields the WHOLE raw transcript, not the tail.
    /// `initial_prompt` and `effective_language` come from the first chunk
    /// (they are identical across chunks of one run); `echo_stripped` is true
    /// if the guard fired on any chunk.
    pub fn take_traces(&self) -> Option<TranscribeTrace> {
        let mut guard = self
            .traces
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let all = std::mem::take(&mut *guard);
        if all.is_empty() {
            return None;
        }
        let chunks = all.len();
        let echo_stripped = all.iter().any(|t| t.echo_stripped);
        let initial_prompt = all[0].initial_prompt.clone();
        let effective_language = all[0].effective_language.clone();
        let join = |parts: Vec<String>| -> String {
            parts
                .into_iter()
                .filter(|p| !p.trim().is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let raw = join(all.iter().map(|t| t.raw.clone()).collect());
        let text = join(all.iter().map(|t| t.text.clone()).collect());
        if chunks > 1 {
            log::info!("eval: merged {chunks} chunk traces");
        }
        Some(TranscribeTrace {
            raw,
            text,
            initial_prompt,
            effective_language,
            echo_stripped,
        })
    }

    /// Kōrero (v1.40.0, M1d): the body of `transcribe`, returning the raw engine
    /// text and the prompt/language actually used alongside the final text.
    pub fn transcribe_traced(&self, mut audio: Vec<f32>) -> Result<TranscribeTrace> {
        // Korero (v1.22.0): loudness-normalise quiet recordings before ASR.
        crate::corrections::normalize_for_asr(&mut audio);
        #[cfg(debug_assertions)]
        if std::env::var("HANDY_FORCE_TRANSCRIPTION_FAILURE").is_ok() {
            return Err(anyhow::anyhow!(
                "Simulated transcription failure (HANDY_FORCE_TRANSCRIPTION_FAILURE)"
            ));
        }

        // Update last activity timestamp
        self.touch_activity();

        let st = std::time::Instant::now();

        debug!("Audio vector length: {}", audio.len());

        if audio.is_empty() {
            debug!("Empty audio vector");
            self.maybe_unload_immediately("empty audio");
            return Ok(TranscribeTrace::default());
        }

        // Get current settings for configuration
        let settings = get_settings(&self.app_handle);

        // Validate selected language against the model's supported languages.
        // If the language isn't supported, fall back to "auto" to prevent errors.
        //
        // Korero (P0-NZ / D-2, 2026-09-02): the SHAPE check below runs first and is
        // deliberately independent of the model. This block used to fail open twice --
        // an unknown model id fell to .unwrap_or(true), and a registered model with an
        // empty supported_languages (every custom .bin Whisper model) satisfied
        // is_empty() -- so an arbitrary string could reach the engine. whisper.cpp does
        // not reject it: whisper_lang_id misses g_lang and returns -1, and
        // whisper_token_lang(ctx, -1) is token_sot, so the start token is emitted twice
        // in the language slot, silently.
        let validated_language = if !crate::audio_toolkit::is_well_formed_locale(
            &settings.selected_language,
        ) {
            warn!(
                "Language '{}' is not a well-formed locale code, falling back to auto-detect",
                settings.selected_language
            );
            "auto".to_string()
        } else if settings.selected_language == "auto" {
            "auto".to_string()
        } else {
            let is_supported = self
                .model_manager
                .get_model_info(&settings.selected_model)
                .map(|info| {
                    model_takes_language(&info.supported_languages, &settings.selected_language)
                })
                .unwrap_or(true);

            if is_supported {
                settings.selected_language.clone()
            } else {
                warn!(
                    "Language '{}' not supported by current model, falling back to auto-detect",
                    settings.selected_language
                );
                "auto".to_string()
            }
        };

        // Korero (P0-NZ / D-9, 2026-09-02): fold a Korero locale tag to a bare engine language
        // HERE, once, rather than inside a single match arm. Shadowing the binding means every
        // engine arm below is structurally incapable of seeing "en-NZ".
        let validated_language =
            crate::audio_toolkit::fold_locale_for_engine(&validated_language).to_string();

        // Kōrero (v1.40.0, M1d/M1e): the prompt is built ONCE here so the trace
        // records exactly what the engine was given, shaped by the setting.
        let bias_prompt: Option<String> = crate::corrections::build_bias_prompt_shaped(
            &settings.custom_words,
            &settings.transcript_corrections,
            settings.bias_prompt_shape,
        );
        let effective_language = validated_language.clone();
        let mut trace_prompt: Option<String> = None;

        // Perform transcription with the appropriate engine.
        // We use catch_unwind to prevent engine panics from poisoning the mutex,
        // which would make the app hang indefinitely on subsequent operations.
        let result = {
            // Kōrero 1.59: waits its turn if another job has the engine, and
            // loads it if nothing is loaded. No lock is held while it works.
            let mut lease = self.borrow_engine()?;
            let engine = lease.engine();

            let transcribe_result = catch_unwind(AssertUnwindSafe(
                || -> Result<transcribe_rs::TranscriptionResult> {
                    match engine {
                        LoadedEngine::Whisper(whisper_engine) => {
                            let whisper_language = if validated_language == "auto" {
                                None
                            } else {
                                let normalized = if validated_language == "zh-Hans"
                                    || validated_language == "zh-Hant"
                                {
                                    "zh".to_string()
                                } else {
                                    validated_language.clone()
                                };
                                Some(normalized)
                            };

                            let params = WhisperInferenceParams {
                                language: whisper_language,
                                translate: settings.translate_to_english,
                                // Korero (v1.19.1): closed-loop context biasing -- seed the
                                // decoder with custom words AND taught corrections (deduped +
                                // bounded). See corrections::build_bias_prompt.
                                initial_prompt: bias_prompt.clone(),
                                ..Default::default()
                            };
                            trace_prompt = bias_prompt.clone();

                            whisper_engine
                                .transcribe_with(&audio, &params)
                                .map_err(|e| anyhow::anyhow!("Whisper transcription failed: {}", e))
                        }
                        LoadedEngine::Parakeet(parakeet_engine) => {
                            let params = ParakeetParams {
                                timestamp_granularity: Some(TimestampGranularity::Segment),
                                ..Default::default()
                            };
                            parakeet_engine
                                .transcribe_with(&audio, &params)
                                .map_err(|e| {
                                    anyhow::anyhow!("Parakeet transcription failed: {}", e)
                                })
                        }
                        LoadedEngine::Moonshine(moonshine_engine) => moonshine_engine
                            .transcribe(&audio, &TranscribeOptions::default())
                            .map_err(|e| anyhow::anyhow!("Moonshine transcription failed: {}", e)),
                        LoadedEngine::MoonshineStreaming(streaming_engine) => streaming_engine
                            .transcribe(&audio, &TranscribeOptions::default())
                            .map_err(|e| {
                                anyhow::anyhow!("Moonshine streaming transcription failed: {}", e)
                            }),
                        LoadedEngine::SenseVoice(sense_voice_engine) => {
                            let language = match validated_language.as_str() {
                                "zh" | "zh-Hans" | "zh-Hant" => Some("zh".to_string()),
                                "en" => Some("en".to_string()),
                                "ja" => Some("ja".to_string()),
                                "ko" => Some("ko".to_string()),
                                "yue" => Some("yue".to_string()),
                                _ => None,
                            };
                            let params = SenseVoiceParams {
                                language,
                                use_itn: Some(true),
                            };
                            sense_voice_engine
                                .transcribe_with(&audio, &params)
                                .map_err(|e| {
                                    anyhow::anyhow!("SenseVoice transcription failed: {}", e)
                                })
                        }
                        LoadedEngine::GigaAM(gigaam_engine) => gigaam_engine
                            .transcribe(&audio, &TranscribeOptions::default())
                            .map_err(|e| anyhow::anyhow!("GigaAM transcription failed: {}", e)),
                        LoadedEngine::Canary(canary_engine) => {
                            let lang = if validated_language == "auto" {
                                None
                            } else {
                                Some(validated_language.clone())
                            };
                            let options = TranscribeOptions {
                                language: lang,
                                translate: settings.translate_to_english,
                                ..Default::default()
                            };
                            canary_engine
                                .transcribe(&audio, &options)
                                .map_err(|e| anyhow::anyhow!("Canary transcription failed: {}", e))
                        }
                        LoadedEngine::Cohere(cohere_engine) => {
                            let lang = if validated_language == "auto" {
                                None
                            } else if validated_language == "zh-Hans"
                                || validated_language == "zh-Hant"
                            {
                                Some("zh".to_string())
                            } else {
                                Some(validated_language.clone())
                            };
                            let options = TranscribeOptions {
                                language: lang,
                                ..Default::default()
                            };
                            cohere_engine
                                .transcribe(&audio, &options)
                                .map_err(|e| anyhow::anyhow!("Cohere transcription failed: {}", e))
                        }
                        LoadedEngine::Cohere2(cohere2_engine) => {
                            // "auto" (or a language the model lacks) lets it detect.
                            let lang = if validated_language == "auto" {
                                None
                            } else {
                                Some(validated_language.clone())
                            };
                            let options = TranscribeOptions {
                                language: lang,
                                ..Default::default()
                            };
                            cohere2_engine.transcribe(&audio, &options).map_err(|e| {
                                anyhow::anyhow!("Cohere Transcribe 2 transcription failed: {}", e)
                            })
                        }
                    }
                },
            ));

            match transcribe_result {
                Ok(inner_result) => {
                    // Success or normal error: give the engine back
                    lease.give_back();
                    // The idle timer runs from the end of a long job, not its start.
                    self.touch_activity();
                    inner_result?
                }
                Err(panic_payload) => {
                    // Engine panicked: do NOT give it back (it's in an unknown state).
                    let was_current = lease.discard();
                    let panic_msg = if let Some(s) = panic_payload.downcast_ref::<&str>() {
                        s.to_string()
                    } else if let Some(s) = panic_payload.downcast_ref::<String>() {
                        s.clone()
                    } else {
                        "unknown panic".to_string()
                    };
                    error!(
                        "Transcription engine panicked: {}. Model has been unloaded.",
                        panic_msg
                    );

                    // A model loaded meanwhile is not the one that failed.
                    if was_current {
                        // Clear the model ID so it will be reloaded on next attempt
                        {
                            let mut current_model = self
                                .current_model_id
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            *current_model = None;
                        }

                        let _ = self.app_handle.emit(
                            "model-state-changed",
                            ModelStateEvent {
                                event_type: "unloaded".to_string(),
                                model_id: None,
                                model_name: None,
                                error: Some(format!("Engine panicked: {}", panic_msg)),
                            },
                        );
                    }

                    return Err(anyhow::anyhow!(
                        "Transcription engine panicked: {}. The model has been unloaded and will reload on next attempt.",
                        panic_msg
                    ));
                }
            }
        };

        // korero-item5-dictation-loop-guard (v1.30.0): collapse decoder loops on
        // the DICTATION path. This ran on meetings only; a model emitting a
        // repeated n-gram instead of speech went straight into the user's
        // document. Deliberately first, on raw engine output.
        let raw_engine_text = result.text.clone();
        let result_text = crate::meeting::collapse_repeats(&result.text);

        // Apply word correction if custom words are configured.
        // Skip for Whisper models since custom words are already passed as initial_prompt.
        let is_whisper = self
            .model_manager
            .get_model_info(&settings.selected_model)
            .map(|info| matches!(info.engine_type, EngineType::Whisper))
            .unwrap_or(false);

        // korero-item7-whisper-exact-match (v1.30.0).
        //
        // find_best_match accepts on `combined_score < threshold` -- STRICTLY
        // less than -- and an exact match after normalisation scores exactly
        // 0.0. A threshold of 0.0 would therefore accept NOTHING. This epsilon
        // is the smallest value that admits an exact match while excluding every
        // near-miss: one edit on a six-character word scores 0.167, or 0.05 once
        // the phonetic discount applies, both orders of magnitude above it.
        const EXACT_MATCH_ONLY: f64 = 1e-9;

        // Kōrero (v1.40.0, M3 echo guard): strip a leading prompt echo BEFORE
        // custom-word matching so an echoed term list is not "corrected" into
        // the transcript. Whisper branch only (Parakeet has no prompt).
        let (result_text, echo_stripped) = if is_whisper {
            let stripped =
                crate::corrections::strip_prompt_echo(&result_text, trace_prompt.as_deref());
            let fired = stripped.len() != result_text.len();
            if fired {
                info!("Prompt echo stripped from the start of the transcript");
            }
            (stripped, fired)
        } else {
            (result_text, false)
        };

        // Kōrero (v1.40.0, M1e): the Whisper matcher policy is a setting so the
        // fuzzy-vs-exact trade (backlog item 7) can be measured, not assumed.
        let whisper_exact = matches!(
            settings.whisper_custom_word_matching,
            crate::settings::WordMatching::Exact
        );
        let corrected_result = if settings.custom_words.is_empty() {
            result_text
        } else if is_whisper && whisper_exact {
            // Whisper already gets the custom words as initial_prompt, so fuzzy
            // correction would fight the decoder. Exact matching does not: it is
            // a deterministic normaliser that restores the user's own spelling
            // -- overwhelmingly macrons -- when the model emitted it bare.
            apply_custom_words(&result_text, &settings.custom_words, EXACT_MATCH_ONLY)
        } else {
            apply_custom_words(
                &result_text,
                &settings.custom_words,
                settings.word_correction_threshold,
            )
        };

        // Filter out filler words and hallucinations.
        //
        // Korero (D-1, 2026-09-02): this passed settings.app_language, the i18n UI
        // locale, not the dictation language. The NZ tag-particle protection therefore
        // held only while the interface was English; changing the UI language silently
        // changed what was deleted from transcripts.
        let filtered_result = filter_transcription_output(
            &corrected_result,
            &settings.selected_language,
            &settings.custom_filler_words,
        );

        // Korero (P0-NZ, 2026-09-02): the New Zealand English locale pass -- macron
        // restoration, NZ place names, NZ spelling. Deterministic, offline, and applied
        // for EVERY engine, which is the whole point: Parakeet accepts no bias prompt
        // and no language hint, so this is the only NZ machinery that can reach it.
        // Gated on the RAW selected_language, mirroring maybe_convert_chinese_variant.
        //
        // custom_words is passed in so the user's own vocabulary SUPPRESSES this pass
        // (D-8). Round one claimed a user's corrections always win; that was true of
        // transcript_corrections and false of custom_words, which apply_custom_words
        // restores above only for this pass to overwrite -- so a user named Awhina got
        // macronised with no way to opt out.
        let filtered_result =
            if settings.nz_english_pass_enabled
                && crate::audio_toolkit::is_nz_locale(&settings.selected_language)
            {
                // Korero (v1.40.0, R1.1): the pass is gated by
                // `nz_english_pass_enabled`; only the curated lexicon rows are
                // gated by `reo_lexicon_enabled`, so the A/B on one does not
                // silently move NZ spelling with it.
                crate::audio_toolkit::apply_nz_english_opts(
                    &filtered_result,
                    &settings.custom_words,
                    settings.reo_lexicon_enabled,
                )
            } else {
                filtered_result
            };

        // Korero (UX round, 2026-09-02): deterministic dictation formatting.
        // Only what a spoken cue makes unambiguous -- it never guesses, and it
        // returns the input verbatim when nothing matched. The LLM layer infers
        // the lists that were not cued; this is the floor, not the ceiling.
        let filtered_result = crate::audio_toolkit::apply_dictation_format(&filtered_result);

        // Kōrero 1.50: spoken numbers, money, dates and times written as figures
        // ("one thousand two hundred" -> "1,200"). Deterministic and offline, so it
        // runs on both shortcuts. After the list formatter (which reads "First,"
        // cues as words) and before the user's corrections, which always win. The
        // user's own words and corrections are never touched. "Translate to
        // English" output is English whatever was spoken. A panic in the pass
        // keeps the text as it was rather than losing the dictation.
        let filtered_result = if settings.written_forms_enabled
            && (settings.translate_to_english
                || crate::audio_toolkit::is_english_writing(&settings.selected_language))
        {
            let mut protected = settings.custom_words.clone();
            for c in &settings.transcript_corrections {
                protected.push(c.wrong.clone());
                protected.push(c.right.clone());
            }
            let opts = crate::audio_toolkit::WrittenFormsOptions {
                us_dates: settings.selected_language == "en-US",
                protected,
                address_names: settings
                    .known_addresses
                    .iter()
                    .filter_map(|a| a.split_once('@').map(|(n, _)| n.to_lowercase()))
                    .collect(),
            };
            match std::panic::catch_unwind(|| {
                crate::audio_toolkit::apply_written_forms(&filtered_result, &opts)
            }) {
                Ok(text) => text,
                Err(_) => {
                    error!("written forms pass panicked; dictation kept as transcribed");
                    filtered_result
                }
            }
        } else {
            filtered_result
        };

        // Korero (v1.15.0): deterministic user-taught corrections (wrong -> right),
        // applied last so they win over fuzzy matching and filtering.
        let filtered_result = crate::corrections::apply_corrections(
            &filtered_result,
            &settings.transcript_corrections,
        );

        let et = std::time::Instant::now();
        let translation_note = if settings.translate_to_english {
            " (translated)"
        } else {
            ""
        };
        info!(
            "Transcription completed in {}ms{}",
            (et - st).as_millis(),
            translation_note
        );

        let final_result = filtered_result;

        if final_result.is_empty() {
            info!("Transcription result is empty");
        } else {
            // SEC-143-06: never the text itself (independent review, 1.51).
            let chars = final_result.chars().count();
            info!("Transcription result: {chars} chars");
        }

        self.maybe_unload_immediately("transcription");

        let trace = TranscribeTrace {
            raw: raw_engine_text,
            text: final_result,
            initial_prompt: trace_prompt,
            effective_language,
            echo_stripped,
        };
        // Korero (v1.40.0, R1.6): only `eval::run` ever drains this stash, so
        // pushing on every dictation left every transcript of the session
        // resident in a tray process that runs for days. Eval runs only.
        if crate::settings::EVAL_MODE.load(std::sync::atomic::Ordering::Relaxed) {
            if let Ok(mut slot) = self.traces.lock() {
                slot.push(trace.clone());
            }
        }
        Ok(trace)
    }
}

/// Apply the user's accelerator preferences to the transcribe-rs global atomics.
/// Called on startup and whenever the user changes the setting.
pub fn apply_accelerator_settings(app: &tauri::AppHandle) {
    use transcribe_rs::accel;

    let settings = get_settings(app);

    let whisper_pref = match settings.whisper_accelerator {
        WhisperAcceleratorSetting::Auto => accel::WhisperAccelerator::Auto,
        WhisperAcceleratorSetting::Cpu => accel::WhisperAccelerator::CpuOnly,
        WhisperAcceleratorSetting::Gpu => accel::WhisperAccelerator::Gpu,
    };
    accel::set_whisper_accelerator(whisper_pref);
    accel::set_whisper_gpu_device(settings.whisper_gpu_device);
    info!(
        "Whisper accelerator set to: {}, gpu_device: {}",
        whisper_pref,
        if settings.whisper_gpu_device == accel::GPU_DEVICE_AUTO {
            "auto".to_string()
        } else {
            settings.whisper_gpu_device.to_string()
        }
    );

    let ort_pref = match settings.ort_accelerator {
        OrtAcceleratorSetting::Auto => accel::OrtAccelerator::Auto,
        OrtAcceleratorSetting::Cpu => accel::OrtAccelerator::CpuOnly,
        OrtAcceleratorSetting::Cuda => accel::OrtAccelerator::Cuda,
        OrtAcceleratorSetting::DirectMl => accel::OrtAccelerator::DirectMl,
        OrtAcceleratorSetting::Rocm => accel::OrtAccelerator::Rocm,
    };
    accel::set_ort_accelerator(ort_pref);
    info!("ORT accelerator set to: {}", ort_pref);
}

#[derive(Serialize, Clone, Debug, Type)]
pub struct GpuDeviceOption {
    pub id: i32,
    pub name: String,
    pub total_vram_mb: usize,
}

static GPU_DEVICES: OnceLock<Vec<GpuDeviceOption>> = OnceLock::new();

fn cached_gpu_devices() -> &'static [GpuDeviceOption] {
    use transcribe_rs::whisper_cpp::gpu::list_gpu_devices;

    GPU_DEVICES.get_or_init(|| {
        // ggml's Vulkan backend uses FMA3 instructions internally.
        // On older CPUs without FMA3 (e.g. Sandy Bridge Xeons) this causes
        // a SIGILL crash that cannot be caught. Skip enumeration entirely
        // on those CPUs â€” GPU-accelerated whisper won't work there anyway.
        #[cfg(target_arch = "x86_64")]
        if !std::arch::is_x86_feature_detected!("fma") {
            warn!("CPU lacks FMA3 support â€” skipping GPU device enumeration");
            return Vec::new();
        }

        list_gpu_devices()
            .into_iter()
            .map(|d| GpuDeviceOption {
                id: d.id,
                name: d.name,
                total_vram_mb: d.total_vram / (1024 * 1024),
            })
            .collect()
    })
}

#[derive(Serialize, Clone, Debug, Type)]
pub struct AvailableAccelerators {
    pub whisper: Vec<String>,
    pub ort: Vec<String>,
    pub gpu_devices: Vec<GpuDeviceOption>,
}

/// Return which accelerators are compiled into this build.
pub fn get_available_accelerators() -> AvailableAccelerators {
    use transcribe_rs::accel::OrtAccelerator;

    let ort_options: Vec<String> = OrtAccelerator::available()
        .into_iter()
        .map(|a| a.to_string())
        .collect();

    let whisper_options = vec!["auto".to_string(), "cpu".to_string(), "gpu".to_string()];

    AvailableAccelerators {
        whisper: whisper_options,
        ort: ort_options,
        gpu_devices: cached_gpu_devices().to_vec(),
    }
}

impl Drop for TranscriptionManager {
    fn drop(&mut self) {
        // Skip shutdown unless this is the very last clone. TranscriptionManager
        // is cloned by initiate_model_load() and the watcher thread â€” those
        // clones dropping must not kill the watcher. The watcher thread holds
        // its own clone, so engine's strong_count is always >= 2 while the
        // watcher is alive. When it reaches 1, only this instance remains
        // and we can safely shut down.
        if Arc::strong_count(&self.engine) > 1 {
            return;
        }

        // Signal the watcher thread to shutdown
        self.shutdown_signal.store(true, Ordering::Relaxed);

        // Wait for the thread to finish gracefully
        if let Some(handle) = self.watcher_handle.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
            if let Err(e) = handle.join() {
                warn!("Failed to join idle watcher thread: {:?}", e);
            } else {
                debug!("Idle watcher thread joined successfully");
            }
        }
    }
}

#[cfg(test)]
mod trace_merge_tests {
    use super::TranscribeTrace;

    /// VERIFY-M1 DEFECT-2: `transcribe_wav_chunked` splits at 300 s, so a
    /// ~10-minute evaluation take produces several traces. Merging must yield
    /// the WHOLE raw transcript — the earlier single-slot stash kept only the
    /// last chunk, silently halving the macron-restored evidence.
    ///
    /// The merge is exercised here on the same shape `take_traces` builds,
    /// without needing an engine or an AppHandle.
    fn merge(all: Vec<TranscribeTrace>) -> Option<TranscribeTrace> {
        if all.is_empty() {
            return None;
        }
        let echo_stripped = all.iter().any(|t| t.echo_stripped);
        let initial_prompt = all[0].initial_prompt.clone();
        let effective_language = all[0].effective_language.clone();
        let join = |parts: Vec<String>| -> String {
            parts
                .into_iter()
                .filter(|p| !p.trim().is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        };
        Some(TranscribeTrace {
            raw: join(all.iter().map(|t| t.raw.clone()).collect()),
            text: join(all.iter().map(|t| t.text.clone()).collect()),
            initial_prompt,
            effective_language,
            echo_stripped,
        })
    }

    fn t(raw: &str, text: &str, echo: bool) -> TranscribeTrace {
        TranscribeTrace {
            raw: raw.to_string(),
            text: text.to_string(),
            initial_prompt: Some("whanau, korero".to_string()),
            effective_language: "en".to_string(),
            echo_stripped: echo,
        }
    }

    #[test]
    fn traces_merge_keeps_every_chunk_not_just_the_last() {
        let merged = merge(vec![
            t("chunk one raw", "chunk one text", false),
            t("chunk two raw", "chunk two text", false),
        ])
        .unwrap();
        assert_eq!(merged.raw, "chunk one raw chunk two raw");
        assert_eq!(merged.text, "chunk one text chunk two text");
        assert_eq!(merged.effective_language, "en");
        assert!(!merged.echo_stripped);
    }

    #[test]
    fn traces_merge_flags_echo_from_any_chunk_and_skips_empties() {
        let merged = merge(vec![
            t("first", "first", false),
            t("", "", false),
            t("third", "third", true),
        ])
        .unwrap();
        assert_eq!(merged.raw, "first third");
        assert!(merged.echo_stripped, "echo on any chunk must survive the merge");
        assert!(merge(vec![]).is_none());
    }
}
