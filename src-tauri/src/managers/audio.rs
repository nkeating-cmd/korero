use crate::audio_toolkit::{
    audio::VadSlot, list_input_devices, vad::SmoothedVad, AudioRecorder, SileroVad,
    VoiceActivityDetector,
};
use crate::helpers::clamshell;
use crate::managers::recording_gate::{RecordingGate, RecordingState};
use crate::settings::{get_settings, AppSettings};
use crate::utils;
use log::{debug, error, info};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::Manager;

const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Is the computer's sound already muted? `false` where we can't tell.
fn is_muted() -> bool {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::{
            Media::Audio::{
                eMultimedia, eRender, Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator,
                MMDeviceEnumerator,
            },
            System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
        };
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let read = || -> windows::core::Result<bool> {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let speaker = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let volume = speaker.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)?;
            Ok(volume.GetMute()?.as_bool())
        };
        read().unwrap_or(false)
    }
    #[cfg(not(target_os = "windows"))]
    false
}

fn set_mute(mute: bool) {
    // Expected behavior:
    // - Windows: works on most systems using standard audio drivers.
    // - Linux: works on many systems (PipeWire, PulseAudio, ALSA),
    //   but some distros may lack the tools used.
    // - macOS: works on most standard setups via AppleScript.
    // If unsupported, fails silently.

    #[cfg(target_os = "windows")]
    {
        unsafe {
            use windows::Win32::{
                Media::Audio::{
                    eMultimedia, eRender, Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator,
                    MMDeviceEnumerator,
                },
                System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
            };

            macro_rules! unwrap_or_return {
                ($expr:expr) => {
                    match $expr {
                        Ok(val) => val,
                        Err(_) => return,
                    }
                };
            }

            // Initialize the COM library for this thread.
            // If already initialized (e.g., by another library like Tauri), this does nothing.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

            let all_devices: IMMDeviceEnumerator =
                unwrap_or_return!(CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL));
            let default_device =
                unwrap_or_return!(all_devices.GetDefaultAudioEndpoint(eRender, eMultimedia));
            let volume_interface = unwrap_or_return!(
                default_device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
            );

            let _ = volume_interface.SetMute(mute, std::ptr::null());
        }
    }

    #[cfg(target_os = "linux")]
    {
        use std::process::Command;

        let mute_val = if mute { "1" } else { "0" };
        let amixer_state = if mute { "mute" } else { "unmute" };

        // Try multiple backends to increase compatibility
        // 1. PipeWire (wpctl)
        if Command::new("wpctl")
            .args(["set-mute", "@DEFAULT_AUDIO_SINK@", mute_val])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return;
        }

        // 2. PulseAudio (pactl)
        if Command::new("pactl")
            .args(["set-sink-mute", "@DEFAULT_SINK@", mute_val])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return;
        }

        // 3. ALSA (amixer)
        let _ = Command::new("amixer")
            .args(["set", "Master", amixer_state])
            .output();
    }

    #[cfg(target_os = "macos")]
    {
        use std::process::Command;
        let script = format!(
            "set volume output muted {}",
            if mute { "true" } else { "false" }
        );
        let _ = Command::new("osascript").args(["-e", &script]).output();
    }
}

const WHISPER_SAMPLE_RATE: usize = 16000;

/* â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€ */

/// How long a cancelled dictation can be brought back. Kept in memory only, never on
/// disk: people cancel private speech too.
pub const UNDO_CANCEL: Duration = Duration::from_secs(10);

/// Less speech than this is a slip of the finger, not worth offering back.
const WORTH_UNDOING: usize = WHISPER_SAMPLE_RATE / 2;

/// Kōrero 1.60: a dictation the person cancelled, for as long as Undo is offered.
#[derive(Default)]
struct HeldDictation {
    /// Goes up each time, so an old timer can't drop a newer dictation.
    id: u64,
    held: Option<Cancelled>,
}

#[derive(Debug, PartialEq)]
pub struct Cancelled {
    /// The shortcut it was started by.
    pub binding_id: String,
    pub samples: Vec<f32>,
    /// Where its words were going.
    pub window: Option<isize>,
}

impl HeldDictation {
    /// Keep it if it can be brought back. Returns the id its timer drops.
    fn keep(&mut self, binding_id: &str, samples: Vec<f32>, window: Option<isize>) -> Option<u64> {
        self.id += 1;
        self.held = (crate::transcription_coordinator::is_transcribe_binding(binding_id)
            && samples.len() >= WORTH_UNDOING)
            .then(|| Cancelled {
                binding_id: binding_id.to_string(),
                samples,
                window,
            });
        self.held.is_some().then_some(self.id)
    }

    fn drop_if(&mut self, id: u64) -> bool {
        self.id == id && self.held.take().is_some()
    }
}

/// A recording this short is padded: the speech models need a second or so.
fn pad_short(mut samples: Vec<f32>) -> Vec<f32> {
    if !samples.is_empty() && samples.len() < WHISPER_SAMPLE_RATE {
        samples.resize(WHISPER_SAMPLE_RATE * 5 / 4, 0.0);
    }
    samples
}

#[derive(Clone, Debug)]
pub enum MicrophoneMode {
    AlwaysOn,
    OnDemand,
}

/* â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€ */

/// Kōrero 1.61 (B-160-05): the voice detector. On its own it is made in well
/// under a second, but while the speech model was loading it took 8 to 22 s on
/// Legion, so nothing waits for it: see `VadSlot`.
fn make_vad(
    app_handle: &tauri::AppHandle,
) -> Result<Box<dyn VoiceActivityDetector>, anyhow::Error> {
    let vad_path = app_handle
        .path()
        .resolve(
            "resources/models/silero_vad_v4.onnx",
            tauri::path::BaseDirectory::Resource,
        )
        .map_err(|e| anyhow::anyhow!("Failed to resolve VAD path: {}", e))?;
    let silero = SileroVad::new(&vad_path, 0.3)
        .map_err(|e| anyhow::anyhow!("Failed to create SileroVad: {}", e))?;
    Ok(Box::new(SmoothedVad::new(Box::new(silero), 15, 15, 2)))
}

fn create_audio_recorder(
    vad: Arc<VadSlot>,
    app_handle: &tauri::AppHandle,
) -> Result<AudioRecorder, anyhow::Error> {
    // Recorder with VAD plus a spectrum-level callback that forwards updates to
    // the frontend.
    let recorder = AudioRecorder::new()
        .map_err(|e| anyhow::anyhow!("Failed to create AudioRecorder: {}", e))?
        .with_vad_slot(vad)
        .with_level_callback({
            let app_handle = app_handle.clone();
            move |levels| {
                utils::emit_levels(&app_handle, &levels);
            }
        })
        // Kōrero 1.59 (N2): the microphone went away mid-dictation. Finish now,
        // as the Stop button would, rather than let the person talk to nothing.
        .with_lost_callback({
            let app_handle = app_handle.clone();
            move || {
                if let Some(c) = app_handle.try_state::<crate::TranscriptionCoordinator>() {
                    c.notify_microphone_lost();
                }
            }
        });

    Ok(recorder)
}

/* â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€ */

#[derive(Clone)]
pub struct AudioRecordingManager {
    state: Arc<RecordingGate>,
    mode: Arc<Mutex<MicrophoneMode>>,
    app_handle: tauri::AppHandle,

    recorder: Arc<Mutex<Option<AudioRecorder>>>,
    /// Kōrero 1.61: the recorder's voice detector, made once on its own thread.
    vad: Arc<VadSlot>,
    vad_started: Arc<AtomicBool>,
    is_open: Arc<Mutex<bool>>,
    is_recording: Arc<Mutex<bool>>,
    did_mute: Arc<Mutex<bool>>,
    close_generation: Arc<AtomicU64>,
    /// The microphone went away during the recording that just stopped.
    lost_mid_recording: Arc<AtomicBool>,
    held: Arc<Mutex<HeldDictation>>,
    /// The window the person was in when this recording started.
    started_in: Arc<Mutex<Option<isize>>>,
    stand_in: Arc<Mutex<Option<String>>>,
}

/// Why a dictation can't start while a note is being dictated.
pub const ALREADY_RECORDING: &str = "Already recording";

/// Kōrero 1.60: the default microphone's name, when the chosen one isn't in the list.
fn stand_in_for<'a>(
    chosen: &str,
    mut connected: impl Iterator<Item = (&'a str, bool)> + Clone,
) -> Option<String> {
    if connected.clone().any(|(name, _)| name == chosen) {
        return None;
    }
    connected
        .find(|(_, is_default)| *is_default)
        .map(|(name, _)| name.to_string())
}

impl AudioRecordingManager {
    /* ---------- construction ------------------------------------------------ */

    pub fn new(app: &tauri::AppHandle) -> Result<Self, anyhow::Error> {
        let settings = get_settings(app);
        let mode = if settings.always_on_microphone {
            MicrophoneMode::AlwaysOn
        } else {
            MicrophoneMode::OnDemand
        };

        let manager = Self {
            state: Arc::new(RecordingGate::new()),
            mode: Arc::new(Mutex::new(mode.clone())),
            app_handle: app.clone(),

            recorder: Arc::new(Mutex::new(None)),
            vad: VadSlot::loading(),
            vad_started: Arc::new(AtomicBool::new(false)),
            is_open: Arc::new(Mutex::new(false)),
            is_recording: Arc::new(Mutex::new(false)),
            did_mute: Arc::new(Mutex::new(false)),
            close_generation: Arc::new(AtomicU64::new(0)),
            lost_mid_recording: Arc::new(AtomicBool::new(false)),
            held: Arc::new(Mutex::new(HeldDictation::default())),
            started_in: Arc::new(Mutex::new(None)),
            stand_in: Arc::new(Mutex::new(None)),
        };

        // Always-on?  Open immediately.
        if matches!(mode, MicrophoneMode::AlwaysOn) {
            manager.start_microphone_stream()?;
        }

        Ok(manager)
    }

    /* ---------- helper methods --------------------------------------------- */

    pub fn is_recording_binding(&self, binding_id: &str) -> bool {
        self.state.is_recording_binding(binding_id)
    }

    /// Kōrero 1.60: the microphone in use because the chosen one isn't connected.
    pub fn stand_in_microphone(&self) -> Option<String> {
        self.stand_in.lock().unwrap().clone()
    }

    fn get_effective_microphone_device(&self, settings: &AppSettings) -> Option<cpal::Device> {
        *self.stand_in.lock().unwrap() = None;
        // Check if we're in clamshell mode and have a clamshell microphone configured
        let use_clamshell_mic = if let Ok(is_clamshell) = clamshell::is_clamshell() {
            is_clamshell && settings.clamshell_microphone.is_some()
        } else {
            false
        };

        let device_name = if use_clamshell_mic {
            settings.clamshell_microphone.as_ref().unwrap()
        } else {
            settings.selected_microphone.as_ref()?
        };

        // Find the device by name
        match list_input_devices() {
            Ok(devices) => {
                let names = devices.iter().map(|d| (d.name.as_str(), d.is_default));
                let stand_in = stand_in_for(device_name, names);
                if let Some(name) = &stand_in {
                    info!("The chosen microphone isn't connected; using '{name}'");
                }
                *self.stand_in.lock().unwrap() = stand_in;
                devices
                    .into_iter()
                    .find(|d| d.name == *device_name)
                    .map(|d| d.device)
            }
            Err(e) => {
                debug!("Failed to list devices, using default: {}", e);
                None
            }
        }
    }

    fn schedule_lazy_close(&self) {
        let gen = self.close_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let app = self.app_handle.clone();
        std::thread::spawn(move || {
            std::thread::sleep(STREAM_IDLE_TIMEOUT);
            let rm = app.state::<Arc<AudioRecordingManager>>();
            // Hold state lock across the check AND close to serialize against
            // try_start_recording, preventing a race where the stream is closed
            // under an active recording.
            let state = rm.state.lock();
            if rm.close_generation.load(Ordering::SeqCst) == gen
                && matches!(*state, RecordingState::Idle)
            {
                // stop_microphone_stream does not acquire the state lock,
                // so holding it here is safe (no deadlock).
                info!(
                    "Closing idle microphone stream after {:?}",
                    STREAM_IDLE_TIMEOUT
                );
                rm.stop_microphone_stream();
            }
        });
    }

    /* ---------- microphone life-cycle -------------------------------------- */

    /// Applies mute if mute_while_recording is enabled and stream is open
    ///
    /// Kōrero 1.60: only while something is being recorded. This runs after the start
    /// sound, by which time a short dictation can be over, and the computer then stayed
    /// muted. Sound the person had already muted is left alone, so it stays muted after.
    pub fn apply_mute(&self) {
        let settings = get_settings(&self.app_handle);
        // Held until the mute is noted, so a stop (which changes the state first and
        // unmutes after) can't fall in between.
        let state = self.state.lock();
        if !matches!(*state, RecordingState::Recording { .. }) {
            return;
        }
        // Read first: opening and closing the microphone lock these two the other way round.
        let is_open = *self.is_open.lock().unwrap();
        let mut did_mute_guard = self.did_mute.lock().unwrap();

        if settings.mute_while_recording
            && is_open
            && !*did_mute_guard
            && !is_muted()
        {
            set_mute(true);
            *did_mute_guard = true;
            debug!("Mute applied");
        }
    }

    /// Removes mute if it was applied
    pub fn remove_mute(&self) {
        let mut did_mute_guard = self.did_mute.lock().unwrap();
        if *did_mute_guard {
            set_mute(false);
            *did_mute_guard = false;
            debug!("Mute removed");
        }
    }

    /// Makes the recorder, which is quick, and starts making its voice detector,
    /// which can be slow. Kōrero 1.61 (B-160-05): nothing waits for the detector.
    pub fn preload_vad(&self) -> Result<(), anyhow::Error> {
        self.load_vad();
        let mut recorder_opt = self.recorder.lock().unwrap();
        if recorder_opt.is_none() {
            *recorder_opt = Some(create_audio_recorder(
                Arc::clone(&self.vad),
                &self.app_handle,
            )?);
        }
        Ok(())
    }

    /// Starts making the voice detector, once, on its own thread.
    fn load_vad(&self) {
        if self.vad_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let slot = Arc::clone(&self.vad);
        let app = self.app_handle.clone();
        let spawned = std::thread::Builder::new()
            .name("korero-vad".into())
            .spawn(move || {
                let started = Instant::now();
                let made =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make_vad(&app)));
                match made {
                    Ok(Ok(vad)) => {
                        info!(
                            "Voice detector ready in {} ms",
                            started.elapsed().as_millis()
                        );
                        slot.fill(Some(vad));
                    }
                    Ok(Err(e)) => {
                        error!("No voice detector, so dictations keep everything heard: {e}");
                        slot.fill(None);
                    }
                    Err(_) => {
                        error!(
                            "Making the voice detector failed; dictations keep everything heard"
                        );
                        slot.fill(None);
                    }
                }
            });
        if let Err(e) = spawned {
            error!("Could not start making the voice detector: {e}");
            self.vad.fill(None);
        }
    }

    /// Waits up to `limit` for the voice detector. False if it is still being made.
    pub fn wait_for_vad(&self, limit: Duration) -> bool {
        self.vad.wait(limit)
    }

    pub fn start_microphone_stream(&self) -> Result<(), anyhow::Error> {
        let mut open_flag = self.is_open.lock().unwrap();
        if *open_flag {
            debug!("Microphone stream already active");
            return Ok(());
        }

        let start_time = Instant::now();

        // Don't mute immediately - caller will handle muting after audio feedback
        let mut did_mute_guard = self.did_mute.lock().unwrap();
        *did_mute_guard = false;

        // Get the selected device from settings, considering clamshell mode
        let settings = get_settings(&self.app_handle);
        let selected_device = self.get_effective_microphone_device(&settings);

        // Pre-flight check: if no device was selected/configured AND no devices
        // exist at all, fail early with a clear error instead of letting cpal
        // produce a cryptic backend-specific message.
        if selected_device.is_none() {
            let has_any_device = list_input_devices()
                .map(|devices| !devices.is_empty())
                .unwrap_or(false);
            if !has_any_device {
                return Err(anyhow::anyhow!("No input device found"));
            }
        }

        let devices_ms = start_time.elapsed().as_millis();

        // The recorder, if it isn't made yet. Its voice detector may still be on
        // the way: the microphone opens without it (Kōrero 1.61, B-160-05).
        self.preload_vad()?;
        let recorder_ms = start_time.elapsed().as_millis() - devices_ms;

        let mut recorder_opt = self.recorder.lock().unwrap();
        if let Some(rec) = recorder_opt.as_mut() {
            rec.open(selected_device)
                .map_err(|e| anyhow::anyhow!("Failed to open recorder: {}", e))?;
        }

        *open_flag = true;
        // This timing covers through cpal's stream.play() returning â€” i.e. the
        // point cpal surfaces as "stream running." It does NOT guarantee the
        // host audio device is producing samples yet; the first input callback
        // fires asynchronously one buffer period later (hardware dependent,
        // typically ~10â€“200ms on macOS, longer on Bluetooth/USB).
        // Kōrero 1.61: in parts, so a slow start shows where the time went.
        let total_ms = start_time.elapsed().as_millis();
        info!(
            "Microphone stream initialized in {total_ms} ms (devices {devices_ms} ms, recorder {recorder_ms} ms, opening {} ms)",
            total_ms - devices_ms - recorder_ms
        );
        Ok(())
    }

    pub fn stop_microphone_stream(&self) {
        let mut open_flag = self.is_open.lock().unwrap();
        if !*open_flag {
            return;
        }

        let mut did_mute_guard = self.did_mute.lock().unwrap();
        if *did_mute_guard {
            set_mute(false);
        }
        *did_mute_guard = false;

        if let Some(rec) = self.recorder.lock().unwrap().as_mut() {
            // If still recording, stop first.
            if *self.is_recording.lock().unwrap() {
                let _ = rec.stop();
                *self.is_recording.lock().unwrap() = false;
            }
            let _ = rec.close();
        }

        *open_flag = false;
        debug!("Microphone stream stopped");
    }

    /* ---------- mode switching --------------------------------------------- */

    pub fn update_mode(&self, new_mode: MicrophoneMode) -> Result<(), anyhow::Error> {
        let cur_mode = self.mode.lock().unwrap().clone();

        match (cur_mode, &new_mode) {
            (MicrophoneMode::AlwaysOn, MicrophoneMode::OnDemand) => {
                // Held across the close, so nothing starts recording in between.
                let state = self.state.lock_after_stop();
                if matches!(*state, RecordingState::Idle) {
                    self.close_generation.fetch_add(1, Ordering::SeqCst);
                    self.stop_microphone_stream();
                }
            }
            (MicrophoneMode::OnDemand, MicrophoneMode::AlwaysOn) => {
                self.close_generation.fetch_add(1, Ordering::SeqCst);
                self.start_microphone_stream()?;
            }
            _ => {}
        }

        *self.mode.lock().unwrap() = new_mode;
        Ok(())
    }

    fn stream_lost(&self) -> bool {
        self.recorder
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(AudioRecorder::stream_lost)
    }

    /// Kōrero 1.59: true once after a recording whose microphone went away.
    pub fn take_microphone_lost(&self) -> bool {
        self.lost_mid_recording.swap(false, Ordering::SeqCst)
    }

    /* ---------- recording --------------------------------------------------- */

    pub fn try_start_recording(&self, binding_id: &str) -> Result<(), String> {
        // Kōrero 1.60: a dictation that is still stopping lets go of the microphone first.
        let mut state = self.state.lock_after_stop();

        if let RecordingState::Idle = *state {
            // Moving on: a cancelled dictation can no longer be brought back.
            self.held.lock().unwrap().held = None;
            *self.started_in.lock().unwrap() = crate::window_info::typing_window();
            self.lost_mid_recording.store(false, Ordering::SeqCst);
            // Kōrero 1.59 (N2): a stream whose device went away still counts as
            // open. Close it, so it is opened again (always-on included).
            if self.stream_lost() {
                info!("The microphone stream had ended; opening it again");
                self.stop_microphone_stream();
            }
            // Open it unless it is open, whatever the mode: an always-on stream may
            // have failed to open (no microphone then), and this is the next chance.
            // Cancel any pending lazy close first.
            self.close_generation.fetch_add(1, Ordering::SeqCst);
            if let Err(e) = self.start_microphone_stream() {
                let msg = format!("{e}");
                error!("Failed to open microphone stream: {msg}");
                return Err(msg);
            }

            if let Some(rec) = self.recorder.lock().unwrap().as_ref() {
                if rec.start().is_ok() {
                    *self.is_recording.lock().unwrap() = true;
                    *state = RecordingState::Recording {
                        binding_id: binding_id.to_string(),
                    };
                    debug!("Recording started for binding {binding_id}");
                    return Ok(());
                }
            }
            Err("Recorder not available".to_string())
        } else {
            Err(ALREADY_RECORDING.to_string())
        }
    }

    pub fn update_selected_device(&self) -> Result<(), anyhow::Error> {
        // If currently open, restart the microphone stream to use the new device
        if *self.is_open.lock().unwrap() {
            self.close_generation.fetch_add(1, Ordering::SeqCst);
            self.stop_microphone_stream();
            self.start_microphone_stream()?;
        }
        Ok(())
    }

    /// Kōrero 1.60: call as soon as the person asks to stop, before `stop_recording`,
    /// so a new dictation pressed straight after waits its turn.
    pub fn request_stop(&self, binding_id: &str) {
        self.state.request_stop(binding_id);
    }

    pub fn stop_recording(&self, binding_id: &str) -> Option<Vec<f32>> {
        if !self.state.claim_stop(binding_id) {
            return None;
        }

        // Optionally keep recording for a bit longer to capture trailing audio
        let settings = get_settings(&self.app_handle);
        if settings.extra_recording_buffer_ms > 0 {
            debug!(
                "Extra recording buffer: sleeping {}ms before stopping",
                settings.extra_recording_buffer_ms
            );
            std::thread::sleep(Duration::from_millis(settings.extra_recording_buffer_ms));
        }
        Some(pad_short(self.collect_and_release()))
    }

    /// Fetch the samples, let go of the microphone, and only then let the next
    /// recording begin. The caller has claimed the recording.
    fn collect_and_release(&self) -> Vec<f32> {
        let samples = match self.recorder.lock().unwrap().as_ref().map(|r| r.stop()) {
            Some(Ok(buf)) => buf,
            Some(Err(e)) => {
                error!("stop() failed: {e}");
                Vec::new()
            }
            None => {
                error!("Recorder not available");
                Vec::new()
            }
        };
        self.lost_mid_recording
            .store(self.stream_lost(), Ordering::SeqCst);
        *self.is_recording.lock().unwrap() = false;

        // In on-demand mode, close the mic (lazily if the setting is enabled)
        if matches!(*self.mode.lock().unwrap(), MicrophoneMode::OnDemand) {
            if get_settings(&self.app_handle).lazy_stream_close {
                self.schedule_lazy_close();
            } else {
                self.stop_microphone_stream();
            }
        }
        self.state.released();
        samples
    }

    pub fn is_recording(&self) -> bool {
        self.state.is_recording()
    }

    /// Cancel any ongoing recording. Returns true when it can be brought back with
    /// `take_cancelled`, which it can for `UNDO_CANCEL`.
    pub fn cancel_recording(&self) -> bool {
        let Some(binding_id) = self.state.claim_cancel() else {
            return false;
        };
        // Cancelled from the tray menu, the person's own window no longer has the keyboard.
        let window = crate::window_info::typing_window().or(*self.started_in.lock().unwrap());
        let samples = self.collect_and_release();
        // Kōrero 1.60: only a finished dictation used to do this, so with an always-on
        // microphone the computer stayed muted until the next one.
        self.remove_mute();

        let Some(id) = self.held.lock().unwrap().keep(&binding_id, samples, window) else {
            return false;
        };
        let held = Arc::clone(&self.held);
        let app = self.app_handle.clone();
        std::thread::spawn(move || {
            std::thread::sleep(UNDO_CANCEL);
            // Its own statement: the lock is let go before the menu is rebuilt.
            let dropped = held.lock().unwrap().drop_if(id);
            if dropped {
                debug!("The cancelled dictation is gone");
                crate::tray::refresh_idle_menu(&app);
            }
        });
        true
    }

    /// The dictation that was just cancelled.
    pub fn take_cancelled(&self) -> Option<Cancelled> {
        self.held.lock().unwrap().held.take()
    }

    pub fn can_undo_cancel(&self) -> bool {
        self.held.lock().unwrap().held.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stand_in_is_named_only_when_the_chosen_microphone_is_missing() {
        let connected = [("Headset", false), ("Laptop", true)];
        let on = |chosen| stand_in_for(chosen, connected.into_iter());
        assert_eq!(on("Headset"), None);
        assert_eq!(on("Laptop"), None);
        assert_eq!(on("BRIO"), Some("Laptop".to_string()));
        assert_eq!(stand_in_for("BRIO", std::iter::empty()), None);
    }

    #[test]
    fn a_cancelled_dictation_comes_back_whole() {
        let mut h = HeldDictation::default();
        let speech = vec![0.25; WHISPER_SAMPLE_RATE * 3];
        assert!(h.keep("transcribe_alt", speech.clone(), Some(7)).is_some());
        assert_eq!(h.held.take(), Some(Cancelled {
            binding_id: "transcribe_alt".to_string(),
            samples: speech,
            window: Some(7),
        }));
    }

    /// Undo pastes at the cursor. A note's words belong in the note.
    #[test]
    fn a_note_or_a_slip_is_not_offered_back() {
        let mut h = HeldDictation::default();
        assert_eq!(h.keep("korero_note_dictation", vec![0.1; 99_999], None), None);
        assert!(h.held.is_none());
        assert_eq!(h.keep("transcribe", vec![0.1; 100], None), None);
        assert!(h.held.is_none());
    }

    #[test]
    fn an_old_timer_does_not_drop_a_newer_dictation() {
        let mut h = HeldDictation::default();
        let first = h.keep("transcribe", vec![0.1; 20_000], None).unwrap();
        let second = h.keep("transcribe", vec![0.2; 20_000], None).unwrap();
        assert!(!h.drop_if(first));
        assert!(h.held.is_some());
        assert!(h.drop_if(second));
        assert!(h.held.is_none());
    }

    #[test]
    fn only_short_speech_is_padded() {
        assert!(pad_short(Vec::new()).is_empty());
        assert_eq!(pad_short(vec![0.1; 10]).len(), WHISPER_SAMPLE_RATE * 5 / 4);
        assert_eq!(pad_short(vec![0.1; 40_000]).len(), 40_000);
    }
}
