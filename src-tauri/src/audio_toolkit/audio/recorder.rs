use std::{
    io::Error,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError,
    },
    time::Duration,
};

use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    Device, Sample, SizedSample,
};

use crate::audio_toolkit::{
    audio::{AudioVisualiser, FrameResampler},
    constants,
    vad::{SmoothedVad, VadFrame},
    VoiceActivityDetector,
};

/// Kōrero 1.61: the pill is sent at most this many sound levels a second.
const LEVELS_PER_SECOND: u64 = 30;
/// Kōrero 1.61: a first sound later than this after Start is logged.
const SLOW_FIRST_SOUND: Duration = Duration::from_millis(300);

/// Kōrero 1.61: whether to work out and send a sound level now. Only while
/// recording, and no more often than `LEVELS_PER_SECOND`.
fn level_due(recording: bool, last: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    recording
        && last.is_none_or(|t| {
            now.saturating_duration_since(t) >= Duration::from_millis(1000 / LEVELS_PER_SECOND)
        })
}

enum Cmd {
    Start,
    Stop(mpsc::Sender<Vec<f32>>),
    Shutdown,
}

enum AudioChunk {
    Samples(Vec<f32>),
    EndOfStream,
}

const CLOSED: &str = "The microphone is not open";

pub struct AudioRecorder {
    device: Option<Device>,
    cmd_tx: Option<mpsc::Sender<Cmd>>,
    worker_handle: Option<std::thread::JoinHandle<()>>,
    vad: Option<Arc<VadSlot>>,
    level_cb: Option<Arc<dyn Fn(Vec<f32>) + Send + Sync + 'static>>,
    lost_cb: Option<LostCallback>,
    /// Set by the worker when the open device stopped for good (unplugged).
    lost: Arc<AtomicBool>,
}

/// Called once, on the worker thread, when the microphone goes away while it
/// is recording. It must not call back into the recorder.
type LostCallback = Arc<dyn Fn() + Send + Sync + 'static>;

/// Kōrero 1.61: how long Stop waits for a voice detector that is still being
/// made. After that, everything heard is kept.
const VAD_LATE_LIMIT: Duration = Duration::from_secs(5);

/// Kōrero 1.61: without the voice detector, a 30 ms frame quieter than this
/// counts as silence. Low, so quiet speech is kept: far-field speech in a room
/// has median frames of 0.0024 to 0.0029 (meetings, 1.45 B3), and a dictation's
/// loudest frames are well above that.
const QUIET_RMS: f32 = 0.003;

/// Hears speech in any frame louder than `QUIET_RMS`. Used, smoothed as the
/// voice detector is, only when that detector is late or can't be made, so a
/// silent dictation isn't handed to the speech model as if someone spoke.
struct LoudEnough;

impl VoiceActivityDetector for LoudEnough {
    fn push_frame<'a>(&'a mut self, frame: &'a [f32]) -> anyhow::Result<VadFrame<'a>> {
        let power = frame.iter().map(|s| s * s).sum::<f32>() / frame.len().max(1) as f32;
        Ok(if power.sqrt() >= QUIET_RMS {
            VadFrame::Speech(frame)
        } else {
            VadFrame::Noise
        })
    }
}

fn quiet_gate() -> SmoothedVad {
    // The same prefill, hangover and onset as the dictation's voice detector.
    SmoothedVad::new(Box::new(LoudEnough), 15, 15, 2)
}

/// Kōrero 1.61 (B-160-05): the voice detector, which can arrive after the
/// microphone has opened. Just after Kōrero opens it waits for ONNX Runtime's
/// first set-up, which on Windows lists every device on the computer (since
/// ONNX Runtime 1.22: microsoft/onnxruntime#32220). That took 13.6 to 18 s on
/// Legion, and the microphone used to wait too, so a dictation in the first
/// half-minute began that late and lost its first words. Now the microphone
/// opens at once, and what it hears is held until the detector can judge it.
pub struct VadSlot {
    state: Mutex<VadState>,
    settled: Condvar,
}

enum VadState {
    /// Still being made.
    Loading,
    Ready(Box<dyn VoiceActivityDetector>),
    /// It could not be made, so everything heard is kept.
    Unavailable,
}

impl VadSlot {
    /// A detector still being made: `fill` the slot once it is.
    pub fn loading() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(VadState::Loading),
            settled: Condvar::new(),
        })
    }

    pub fn ready(vad: Box<dyn VoiceActivityDetector>) -> Arc<Self> {
        let slot = Self::loading();
        slot.fill(Some(vad));
        slot
    }

    /// The detector is made, or `None`: it could not be. Only the first fill counts.
    pub fn fill(&self, vad: Option<Box<dyn VoiceActivityDetector>>) {
        let mut state = self.lock();
        if matches!(*state, VadState::Loading) {
            *state = match vad {
                Some(v) => VadState::Ready(v),
                None => VadState::Unavailable,
            };
        }
        drop(state);
        self.settled.notify_all();
    }

    /// Waits up to `limit` for the detector to be made, or given up on.
    /// False if it is still being made.
    pub fn wait(&self, limit: Duration) -> bool {
        let state = self.lock();
        let (state, _) = self
            .settled
            .wait_timeout_while(state, limit, |s| matches!(s, VadState::Loading))
            .unwrap_or_else(PoisonError::into_inner);
        !matches!(*state, VadState::Loading)
    }

    fn lock(&self) -> MutexGuard<'_, VadState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Kōrero 1.61: what a recording keeps of each 30 ms frame. With a voice
/// detector, the speech; while it is still being made, every frame, held for it;
/// without one, everything louder than silence.
struct Keeper {
    vad: Option<Arc<VadSlot>>,
    held: Vec<Vec<f32>>,
    quiet: SmoothedVad,
}

impl Keeper {
    fn new(vad: Option<Arc<VadSlot>>) -> Self {
        Self {
            vad,
            held: Vec::new(),
            quiet: quiet_gate(),
        }
    }

    fn frame(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        let Some(slot) = &self.vad else {
            out.extend_from_slice(samples);
            return;
        };
        let mut state = slot.lock();
        match &mut *state {
            VadState::Loading => self.held.push(samples.to_vec()),
            VadState::Ready(det) => {
                if !self.held.is_empty() {
                    log::info!(
                        "The voice detector arrived {} ms into the dictation; what was heard before it is kept",
                        held_ms(&self.held)
                    );
                }
                for f in self.held.drain(..) {
                    keep(det.as_mut(), &f, out);
                }
                keep(det.as_mut(), samples, out);
            }
            VadState::Unavailable => {
                for f in self.held.drain(..) {
                    keep(&mut self.quiet, &f, out);
                }
                keep(&mut self.quiet, samples, out);
            }
        }
    }

    /// At Stop: what is still held goes through the detector if it arrives
    /// within `limit`. If it doesn't, everything louder than silence is kept.
    fn settle(&mut self, out: &mut Vec<f32>, limit: Duration) {
        let Some(slot) = &self.vad else { return };
        if self.held.is_empty() {
            return;
        }
        if !slot.wait(limit) {
            log::warn!(
                "The voice detector was not ready {} ms after the dictation stopped; keeping what was louder than silence in the {} ms heard",
                limit.as_millis(),
                held_ms(&self.held)
            );
        }
        let mut state = slot.lock();
        match &mut *state {
            VadState::Ready(det) => {
                for f in self.held.drain(..) {
                    keep(det.as_mut(), &f, out);
                }
            }
            VadState::Loading | VadState::Unavailable => {
                for f in self.held.drain(..) {
                    keep(&mut self.quiet, &f, out);
                }
            }
        }
    }

    /// A new recording: nothing held, and the detector starts afresh.
    fn reset(&mut self) {
        self.held.clear();
        self.quiet.reset();
        if let Some(slot) = &self.vad {
            if let VadState::Ready(det) = &mut *slot.lock() {
                det.reset();
            }
        }
    }
}

fn keep(det: &mut dyn VoiceActivityDetector, samples: &[f32], out: &mut Vec<f32>) {
    match det.push_frame(samples).unwrap_or(VadFrame::Speech(samples)) {
        VadFrame::Speech(buf) => out.extend_from_slice(buf),
        VadFrame::Noise => {}
    }
}

fn held_ms(held: &[Vec<f32>]) -> usize {
    held.iter().map(Vec::len).sum::<usize>() * 1000 / constants::WHISPER_SAMPLE_RATE as usize
}

impl AudioRecorder {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        Ok(AudioRecorder {
            device: None,
            cmd_tx: None,
            worker_handle: None,
            vad: None,
            level_cb: None,
            lost_cb: None,
            lost: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn with_vad(mut self, vad: Box<dyn VoiceActivityDetector>) -> Self {
        self.vad = Some(VadSlot::ready(vad));
        self
    }

    /// Kōrero 1.61: a voice detector that may arrive after the microphone opens.
    pub fn with_vad_slot(mut self, vad: Arc<VadSlot>) -> Self {
        self.vad = Some(vad);
        self
    }

    pub fn with_level_callback<F>(mut self, cb: F) -> Self
    where
        F: Fn(Vec<f32>) + Send + Sync + 'static,
    {
        self.level_cb = Some(Arc::new(cb));
        self
    }

    /// Kōrero 1.59 (N2): what to do when the microphone goes away mid-recording.
    pub fn with_lost_callback<F>(mut self, cb: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        self.lost_cb = Some(Arc::new(cb));
        self
    }

    /// The open device has stopped for good. `close` then `open` to go on:
    /// `open` alone returns early while the old worker is still there.
    pub fn stream_lost(&self) -> bool {
        self.worker_handle.is_some() && self.lost.load(Ordering::SeqCst)
    }

    pub fn open(&mut self, device: Option<Device>) -> Result<(), Box<dyn std::error::Error>> {
        if self.worker_handle.is_some() {
            return Ok(()); // already open
        }

        let (sample_tx, sample_rx) = mpsc::channel::<AudioChunk>();
        let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), String>>(1);

        let host = crate::audio_toolkit::get_cpal_host();
        let device = match device {
            Some(dev) => dev,
            None => host
                .default_input_device()
                .ok_or_else(|| Error::new(std::io::ErrorKind::NotFound, "No input device found"))?,
        };

        let thread_device = device.clone();
        let vad = self.vad.clone();
        // Move the optional level callback into the worker thread
        let level_cb = self.level_cb.clone();
        let lost_cb = self.lost_cb.clone();
        self.lost = Arc::new(AtomicBool::new(false));
        let lost = self.lost.clone();

        let worker = std::thread::spawn(move || {
            let stop_flag = Arc::new(AtomicBool::new(false));
            let stop_flag_for_stream = stop_flag.clone();
            let init_result = (|| -> Result<(cpal::Stream, u32), String> {
                let config = AudioRecorder::get_preferred_config(&thread_device)
                    .map_err(|e| format!("Failed to fetch preferred config: {e}"))?;

                let sample_rate = config.sample_rate().0;
                let channels = config.channels() as usize;

                log::info!(
                    "Using device: {:?}\nSample rate: {}\nChannels: {}\nFormat: {:?}",
                    thread_device.name(),
                    sample_rate,
                    channels,
                    config.sample_format()
                );

                let stream = match config.sample_format() {
                    cpal::SampleFormat::U8 => AudioRecorder::build_stream::<u8>(
                        &thread_device,
                        &config,
                        sample_tx,
                        channels,
                        stop_flag_for_stream,
                    )
                    .map_err(|e| format!("Failed to build input stream: {e}"))?,
                    cpal::SampleFormat::I8 => AudioRecorder::build_stream::<i8>(
                        &thread_device,
                        &config,
                        sample_tx,
                        channels,
                        stop_flag_for_stream,
                    )
                    .map_err(|e| format!("Failed to build input stream: {e}"))?,
                    cpal::SampleFormat::I16 => AudioRecorder::build_stream::<i16>(
                        &thread_device,
                        &config,
                        sample_tx,
                        channels,
                        stop_flag_for_stream,
                    )
                    .map_err(|e| format!("Failed to build input stream: {e}"))?,
                    cpal::SampleFormat::I32 => AudioRecorder::build_stream::<i32>(
                        &thread_device,
                        &config,
                        sample_tx,
                        channels,
                        stop_flag_for_stream,
                    )
                    .map_err(|e| format!("Failed to build input stream: {e}"))?,
                    cpal::SampleFormat::F32 => AudioRecorder::build_stream::<f32>(
                        &thread_device,
                        &config,
                        sample_tx,
                        channels,
                        stop_flag_for_stream,
                    )
                    .map_err(|e| format!("Failed to build input stream: {e}"))?,
                    sample_format => {
                        return Err(format!("Unsupported sample format: {sample_format:?}"));
                    }
                };

                stream
                    .play()
                    .map_err(|e| format!("Failed to start microphone stream: {e}"))?;

                Ok((stream, sample_rate))
            })();

            match init_result {
                Ok((stream, sample_rate)) => {
                    let _ = init_tx.send(Ok(()));
                    // Keep the stream alive while we process samples.
                    run_consumer(
                        sample_rate,
                        vad,
                        sample_rx,
                        cmd_rx,
                        level_cb,
                        stop_flag,
                        lost_cb,
                        lost,
                    );
                    drop(stream);
                }
                Err(error_message) => {
                    log::error!("{error_message}");
                    let _ = init_tx.send(Err(error_message));
                }
            }
        });

        match init_rx.recv() {
            Ok(Ok(())) => {
                self.device = Some(device);
                self.cmd_tx = Some(cmd_tx);
                self.worker_handle = Some(worker);
                Ok(())
            }
            Ok(Err(error_message)) => {
                let _ = worker.join();
                let kind = if is_microphone_access_denied(&error_message) {
                    std::io::ErrorKind::PermissionDenied
                } else {
                    std::io::ErrorKind::Other
                };
                Err(Box::new(Error::new(kind, error_message)))
            }
            Err(recv_error) => {
                let _ = worker.join();
                Err(Box::new(Error::new(
                    std::io::ErrorKind::Other,
                    format!("Failed to initialize microphone worker: {recv_error}"),
                )))
            }
        }
    }

    pub fn start(&self) -> Result<(), Box<dyn std::error::Error>> {
        // Kōrero 1.59: closed is an error. It used to be "started", and `stop`
        // then waited for ever for samples nobody was recording.
        self.cmd_tx.as_ref().ok_or(CLOSED)?.send(Cmd::Start)?;
        Ok(())
    }

    pub fn stop(&self) -> Result<Vec<f32>, Box<dyn std::error::Error>> {
        let (resp_tx, resp_rx) = mpsc::channel();
        self.cmd_tx.as_ref().ok_or(CLOSED)?.send(Cmd::Stop(resp_tx))?;
        Ok(resp_rx.recv()?) // wait for the samples
    }

    pub fn close(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(Cmd::Shutdown);
        }
        if let Some(h) = self.worker_handle.take() {
            let _ = h.join();
        }
        self.device = None;
        Ok(())
    }

    fn build_stream<T>(
        device: &cpal::Device,
        config: &cpal::SupportedStreamConfig,
        sample_tx: mpsc::Sender<AudioChunk>,
        channels: usize,
        stop_flag: Arc<AtomicBool>,
    ) -> Result<cpal::Stream, cpal::BuildStreamError>
    where
        T: Sample + SizedSample + Send + 'static,
        f32: cpal::FromSample<T>,
    {
        let mut output_buffer = Vec::new();
        let mut eos_sent = false;

        let stream_cb = move |data: &[T], _: &cpal::InputCallbackInfo| {
            if stop_flag.load(Ordering::Relaxed) {
                if !eos_sent {
                    let _ = sample_tx.send(AudioChunk::EndOfStream);
                    eos_sent = true;
                }
                return;
            }
            eos_sent = false;

            output_buffer.clear();

            if channels == 1 {
                output_buffer.extend(data.iter().map(|&sample| sample.to_sample::<f32>()));
            } else {
                let frame_count = data.len() / channels;
                output_buffer.reserve(frame_count);

                for frame in data.chunks_exact(channels) {
                    let mono_sample = frame
                        .iter()
                        .map(|&sample| sample.to_sample::<f32>())
                        .sum::<f32>()
                        / channels as f32;
                    output_buffer.push(mono_sample);
                }
            }

            if sample_tx
                .send(AudioChunk::Samples(output_buffer.clone()))
                .is_err()
            {
                log::error!("Failed to send samples");
            }
        };

        device.build_input_stream(
            &config.clone().into(),
            stream_cb,
            |err| log::error!("Stream error: {}", err),
            None,
        )
    }

    fn get_preferred_config(
        device: &cpal::Device,
    ) -> Result<cpal::SupportedStreamConfig, Box<dyn std::error::Error>> {
        // Use the device's native/default sample rate and let the FrameResampler
        // in run_consumer() downsample to 16kHz. This avoids forcing hardware into
        // a non-native rate which can cause issues on some devices (Bluetooth
        // codecs, certain ALSA drivers, etc.).
        let default_config = match device.default_input_config() {
            Ok(c) => c,
            // Korero (v1.13.0): output devices expose no input config; fall back
            // to the output config so we can open a WASAPI loopback (input) stream
            // on the default output device and capture system audio ("Others").
            Err(_) => device.default_output_config()?,
        };
        let target_rate = default_config.sample_rate();

        // Try to find the best sample format at the device's default rate
        let supported_configs = match device.supported_input_configs() {
            Ok(configs) => configs,
            Err(e) => {
                log::warn!("Could not enumerate input configs ({e}), using device default");
                return Ok(default_config);
            }
        };
        let mut best_config: Option<cpal::SupportedStreamConfigRange> = None;

        for config_range in supported_configs {
            if config_range.min_sample_rate() <= target_rate
                && config_range.max_sample_rate() >= target_rate
            {
                match best_config {
                    None => best_config = Some(config_range),
                    Some(ref current) => {
                        // Prioritize F32 > I16 > I32 > others
                        let score = |fmt: cpal::SampleFormat| match fmt {
                            cpal::SampleFormat::F32 => 4,
                            cpal::SampleFormat::I16 => 3,
                            cpal::SampleFormat::I32 => 2,
                            _ => 1,
                        };

                        if score(config_range.sample_format()) > score(current.sample_format()) {
                            best_config = Some(config_range);
                        }
                    }
                }
            }
        }

        if let Some(config) = best_config {
            return Ok(config.with_sample_rate(target_rate));
        }

        // Fall back to device default if no config matched (exotic/virtual devices)
        log::warn!(
            "No supported config matched device default rate {:?}, using default config",
            target_rate
        );
        Ok(default_config)
    }
}

pub fn is_microphone_access_denied(error_message: &str) -> bool {
    let normalized = error_message.to_lowercase();
    normalized.contains("access is denied")
        || normalized.contains("permission denied")
        || normalized.contains("0x80070005")
}

pub fn is_no_input_device_error(error_message: &str) -> bool {
    let normalized = error_message.to_lowercase();
    normalized.contains("no input device found")
        || (normalized.contains("failed to fetch preferred config")
            && normalized.contains("coreaudio"))
}

#[cfg(test)]
mod tests {
    use super::{is_microphone_access_denied, is_no_input_device_error};

    #[test]
    fn detects_access_is_denied() {
        assert!(is_microphone_access_denied("Access is denied"));
    }

    #[test]
    fn detects_permission_denied() {
        assert!(is_microphone_access_denied("permission denied"));
    }

    #[test]
    fn detects_windows_error_code() {
        assert!(is_microphone_access_denied("WASAPI error: 0x80070005"));
    }

    #[test]
    fn does_not_match_unrelated_errors() {
        assert!(!is_microphone_access_denied("device not found"));
    }

    #[test]
    fn detects_no_input_device() {
        assert!(is_no_input_device_error("No input device found"));
    }

    #[test]
    fn detects_coreaudio_config_error() {
        assert!(is_no_input_device_error(
            "Failed to fetch preferred config: A backend-specific error has occurred: An unknown error unknown to the coreaudio-rs API occurred"
        ));
    }

    #[test]
    fn does_not_match_other_errors_for_no_device() {
        assert!(!is_no_input_device_error("permission denied"));
        assert!(!is_no_input_device_error("device not found"));
    }
}

/// How long to wait for audio before looking at the commands anyway, so Stop
/// still works when a device goes quiet without reporting an error.
const STALL_POLL: Duration = Duration::from_millis(250);

#[allow(clippy::too_many_arguments)]
fn run_consumer(
    in_sample_rate: u32,
    vad: Option<Arc<VadSlot>>,
    sample_rx: mpsc::Receiver<AudioChunk>,
    cmd_rx: mpsc::Receiver<Cmd>,
    level_cb: Option<Arc<dyn Fn(Vec<f32>) + Send + Sync + 'static>>,
    stop_flag: Arc<AtomicBool>,
    lost_cb: Option<LostCallback>,
    lost: Arc<AtomicBool>,
) {
    let mut frame_resampler = FrameResampler::new(
        in_sample_rate as usize,
        constants::WHISPER_SAMPLE_RATE as usize,
        Duration::from_millis(30),
    );

    let mut processed_samples = Vec::<f32>::new();
    let mut keeper = Keeper::new(vad);
    let mut recording = false;
    // Kōrero 1.61: when this dictation started, until its first sound arrives.
    let mut started_at: Option<std::time::Instant> = None;
    // Kōrero 1.61: when the pill was last sent a sound level.
    let mut last_level: Option<std::time::Instant> = None;

    // korero-denoise-init: optional RNNoise denoiser, 48 kHz capture only.
    let mut denoiser = if in_sample_rate == crate::denoise::REQUIRED_SAMPLE_RATE {
        Some(crate::denoise::Denoiser::new())
    } else {
        None
    };

    // ---------- spectrum visualisation setup ---------------------------- //
    const BUCKETS: usize = 16;
    const WINDOW_SIZE: usize = 512;
    let mut visualizer = AudioVisualiser::new(
        in_sample_rate,
        WINDOW_SIZE,
        BUCKETS,
        400.0,  // vocal_min_hz
        4000.0, // vocal_max_hz
    );

    fn handle_frame(samples: &[f32], recording: bool, keeper: &mut Keeper, out_buf: &mut Vec<f32>) {
        if recording {
            keeper.frame(samples, out_buf);
        }
    }

    loop {
        // Kōrero 1.59 (N2): when the device goes away the audio channel closes.
        // The worker used to end there, taking everything recorded so far with
        // it. Now it stays to answer Stop with what it has.
        let raw = if lost.load(Ordering::SeqCst) {
            None
        } else {
            match sample_rx.recv_timeout(STALL_POLL) {
                Ok(AudioChunk::Samples(s)) => Some(s),
                Ok(AudioChunk::EndOfStream) => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    log::warn!("The microphone stream ended (recording: {recording})");
                    lost.store(true, Ordering::SeqCst);
                    if recording {
                        if let Some(cb) = &lost_cb {
                            cb();
                        }
                    }
                    None
                }
            }
        };

        if let Some(raw) = raw {
            if recording {
                if let Some(at) = started_at.take() {
                    let waited = at.elapsed();
                    if waited >= SLOW_FIRST_SOUND {
                        log::info!(
                            "First sound from the microphone {} ms after the dictation started",
                            waited.as_millis()
                        );
                    }
                }
            }
            // ---------- spectrum processing ---------------------------------- //
            // Kōrero 1.61: only the pill shows these, and only while recording. They
            // used to be worked out for every buffer (50 to 100 a second) whenever the
            // microphone was open, including the 30 s it stays open after a dictation.
            if level_due(recording, last_level, std::time::Instant::now()) {
                if let Some(buckets) = visualizer.feed(&raw) {
                    last_level = Some(std::time::Instant::now());
                    if let Some(cb) = &level_cb {
                        cb(buckets);
                    }
                }
            }

            // ---------- existing pipeline ------------------------------------ //
            // korero-denoise-main: denoise the raw 48 kHz stream before resampling.
            // Gated on `recording` so we never burn CPU (or advance RNNoise state)
            // on idle/always-on audio when the user isn't dictating.
            let raw = match denoiser.as_mut() {
                Some(d) if recording && crate::denoise::is_enabled() => d.process(&raw),
                _ => raw,
            };
            frame_resampler.push(&raw, &mut |frame: &[f32]| {
                handle_frame(frame, recording, &mut keeper, &mut processed_samples)
            });
        }

        // Commands: checked between chunks, or waited for once there are no more.
        loop {
            let cmd = if lost.load(Ordering::SeqCst) {
                match cmd_rx.recv() {
                    Ok(cmd) => cmd,
                    Err(_) => return, // the recorder is gone
                }
            } else {
                match cmd_rx.try_recv() {
                    Ok(cmd) => cmd,
                    Err(_) => break,
                }
            };
            match cmd {
                Cmd::Start => {
                    stop_flag.store(false, Ordering::Relaxed);
                    processed_samples.clear();
                    recording = true;
                    started_at = Some(std::time::Instant::now());
                    last_level = None;
                    visualizer.reset();
                    keeper.reset();
                    // Started just as the device went away: say so at once.
                    if lost.load(Ordering::SeqCst) {
                        if let Some(cb) = &lost_cb {
                            cb();
                        }
                    }
                }
                Cmd::Stop(reply_tx) => {
                    recording = false;
                    started_at = None;
                    stop_flag.store(true, Ordering::Relaxed);

                    // Drain all remaining audio until the producer confirms end-of-stream.
                    // The cpal callback sees the stop flag, sends EndOfStream, and goes
                    // silent — guaranteeing every captured sample is in the channel
                    // ahead of the sentinel.
                    loop {
                        match sample_rx.recv_timeout(Duration::from_secs(2)) {
                            Ok(AudioChunk::Samples(remaining)) => {
                                // korero-denoise-drain
                                let remaining = match denoiser.as_mut() {
                                    Some(d) if crate::denoise::is_enabled() => d.process(&remaining),
                                    _ => remaining,
                                };
                                frame_resampler.push(&remaining, &mut |frame: &[f32]| {
                                    handle_frame(frame, true, &mut keeper, &mut processed_samples)
                                });
                            }
                            Ok(AudioChunk::EndOfStream) => break,
                            // The device went away: every sample it sent is in.
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                log::warn!("Timed out waiting for EndOfStream from audio callback");
                                break;
                            }
                        }
                    }

                    // korero-denoise-flush: push the denoiser's buffered tail.
                    if let Some(d) = denoiser.as_mut() {
                        if crate::denoise::is_enabled() {
                            let tail = d.flush();
                            if !tail.is_empty() {
                                frame_resampler.push(&tail, &mut |frame: &[f32]| {
                                    handle_frame(frame, true, &mut keeper, &mut processed_samples)
                                });
                            }
                        }
                    }
                    frame_resampler.finish(&mut |frame: &[f32]| {
                        handle_frame(frame, true, &mut keeper, &mut processed_samples)
                    });
                    keeper.settle(&mut processed_samples, VAD_LATE_LIMIT);

                    let _ = reply_tx.send(std::mem::take(&mut processed_samples));

                    // Resume the audio callback so the consumer loop can continue
                    // receiving chunks (important for always-on microphone mode).
                    stop_flag.store(false, Ordering::Relaxed);
                }
                Cmd::Shutdown => {
                    stop_flag.store(true, Ordering::Relaxed);
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod lost_microphone_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct Rig {
        audio: mpsc::Sender<AudioChunk>,
        cmd: mpsc::Sender<Cmd>,
        lost: Arc<AtomicBool>,
        told: Arc<AtomicUsize>,
        worker: std::thread::JoinHandle<()>,
    }

    fn rig() -> Rig {
        let (audio, audio_rx) = mpsc::channel();
        let (cmd, cmd_rx) = mpsc::channel();
        let lost = Arc::new(AtomicBool::new(false));
        let told = Arc::new(AtomicUsize::new(0));
        let (l, t) = (lost.clone(), told.clone());
        let worker = std::thread::spawn(move || {
            let cb: LostCallback = Arc::new(move || {
                t.fetch_add(1, Ordering::SeqCst);
            });
            let stop = Arc::new(AtomicBool::new(false));
            run_consumer(16_000, None, audio_rx, cmd_rx, None, stop, Some(cb), l);
        });
        Rig { audio, cmd, lost, told, worker }
    }

    fn ask_stop(cmd: &mpsc::Sender<Cmd>) -> Vec<f32> {
        let (tx, rx) = mpsc::channel();
        cmd.send(Cmd::Stop(tx)).expect("the worker is still there");
        rx.recv_timeout(Duration::from_secs(10)).expect("Stop is answered")
    }

    fn second() -> AudioChunk {
        AudioChunk::Samples(vec![0.25; 16_000])
    }

    /// N2: unplugging the microphone used to discard the whole dictation.
    #[test]
    fn what_was_said_before_the_microphone_went_is_kept() {
        let r = rig();
        r.cmd.send(Cmd::Start).unwrap();
        r.audio.send(second()).unwrap(); // Start is read after this one
        for _ in 0..3 {
            r.audio.send(second()).unwrap();
        }
        drop(r.audio);
        let t = std::time::Instant::now();
        while r.told.load(Ordering::SeqCst) == 0 {
            assert!(t.elapsed() < Duration::from_secs(10), "nobody was told");
            std::thread::sleep(Duration::from_millis(5));
        }
        let got = ask_stop(&r.cmd);
        assert!(got.len() >= 48_000 - 480, "3 s kept, got {}", got.len());
        assert!(r.lost.load(Ordering::SeqCst));
        assert_eq!(r.told.load(Ordering::SeqCst), 1);
        r.cmd.send(Cmd::Shutdown).unwrap();
        r.worker.join().unwrap();
    }

    /// A lost stream that can't be opened again leaves the recorder closed. The next
    /// dictation looked as if it had started, and stopping it hung Kōrero.
    #[test]
    fn a_closed_recorder_refuses_to_start_and_never_hangs_on_stop() {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut r = AudioRecorder::new().unwrap();
            let fresh = (r.start().is_err(), r.stop().is_err());
            r.close().unwrap();
            tx.send((fresh, r.start().is_err(), r.stop().is_err())).unwrap();
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(((true, true), true, true)));
    }

    #[test]
    fn a_microphone_lost_while_idle_is_noted_but_nobody_is_told() {
        let r = rig();
        r.audio.send(second()).unwrap();
        drop(r.audio);
        // Stop can be answered before the loss is noted, so wait for that first.
        let t = std::time::Instant::now();
        while !r.lost.load(Ordering::SeqCst) {
            assert!(t.elapsed() < Duration::from_secs(10), "the loss was not noted");
            std::thread::sleep(Duration::from_millis(5));
        }
        // At most the resampler's last part-frame (30 ms), as before 1.59.
        assert!(ask_stop(&r.cmd).len() <= 480);
        assert!(r.lost.load(Ordering::SeqCst));
        assert_eq!(r.told.load(Ordering::SeqCst), 0);
        // The next recording can't work on this stream: told at once.
        r.cmd.send(Cmd::Start).unwrap();
        assert!(ask_stop(&r.cmd).is_empty());
        assert_eq!(r.told.load(Ordering::SeqCst), 1);
        drop(r.cmd);
        r.worker.join().unwrap();
    }

    /// A device that goes quiet without an error must not hang Stop for ever.
    #[test]
    fn stop_is_answered_when_the_device_stalls() {
        let r = rig();
        r.cmd.send(Cmd::Start).unwrap();
        r.audio.send(second()).unwrap();
        r.audio.send(second()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let got = ask_stop(&r.cmd);
        assert!(got.len() >= 16_000 - 480, "got {}", got.len());
        assert!(!r.lost.load(Ordering::SeqCst));
        drop(r.audio);
        drop(r.cmd);
        r.worker.join().unwrap();
    }
}

#[cfg(test)]
mod level_tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn levels_go_to_the_pill_only_while_recording_and_at_most_thirty_a_second() {
        let t0 = Instant::now();
        assert!(
            !level_due(false, None, t0),
            "not recording: nothing to show"
        );
        assert!(level_due(true, None, t0), "the first one goes at once");
        assert!(!level_due(true, Some(t0), t0 + Duration::from_millis(10)));
        assert!(!level_due(true, Some(t0), t0 + Duration::from_millis(32)));
        assert!(level_due(true, Some(t0), t0 + Duration::from_millis(34)));
        assert!(!level_due(false, Some(t0), t0 + Duration::from_secs(1)));
    }
}

/// Kōrero 1.61 (B-160-05): the microphone no longer waits for the voice detector.
#[cfg(test)]
mod late_detector_tests {
    use super::*;

    const FRAME: usize = 480; // 30 ms at 16 kHz
    const SPEECH: f32 = 0.25;

    /// Hears speech in any frame with a loud sample.
    struct Loud;
    impl VoiceActivityDetector for Loud {
        fn push_frame<'a>(&'a mut self, frame: &'a [f32]) -> anyhow::Result<VadFrame<'a>> {
            Ok(if frame.iter().any(|s| s.abs() > 0.1) {
                VadFrame::Speech(frame)
            } else {
                VadFrame::Noise
            })
        }
    }

    fn frames(n: usize, value: f32) -> Vec<Vec<f32>> {
        vec![vec![value; FRAME]; n]
    }

    /// A second of silence, then a second of speech.
    fn hush_then_speech() -> Vec<Vec<f32>> {
        let mut f = frames(33, 0.0);
        f.extend(frames(33, SPEECH));
        f
    }

    #[test]
    fn what_is_heard_before_the_detector_arrives_is_judged_by_it_then() {
        let slot = VadSlot::loading();
        let mut k = Keeper::new(Some(slot.clone()));
        let mut out = Vec::new();
        for f in hush_then_speech() {
            k.frame(&f, &mut out);
        }
        assert!(out.is_empty(), "held, not thrown away or let through");
        slot.fill(Some(Box::new(Loud)));
        k.frame(&[SPEECH; FRAME], &mut out);
        assert_eq!(
            out.len(),
            34 * FRAME,
            "the speech, held and new; not the silence"
        );
        assert!(out.iter().all(|s| *s == SPEECH));
        assert!(k.held.is_empty());
    }

    #[test]
    fn a_detector_that_arrives_after_stop_still_judges_the_dictation() {
        let slot = VadSlot::loading();
        let mut k = Keeper::new(Some(slot.clone()));
        let mut out = Vec::new();
        for f in hush_then_speech() {
            k.frame(&f, &mut out);
        }
        let late = slot.clone();
        let filler = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            late.fill(Some(Box::new(Loud)));
        });
        let t = std::time::Instant::now();
        k.settle(&mut out, Duration::from_secs(5));
        assert!(
            t.elapsed() < Duration::from_secs(2),
            "it went on once the detector came"
        );
        assert_eq!(out.len(), 33 * FRAME);
        filler.join().unwrap();
    }

    /// All the speech, and no more than the 450 ms lead-in of silence before it.
    fn assert_speech_kept(out: &[f32]) {
        let speech = out.iter().filter(|s| **s == SPEECH).count();
        assert_eq!(speech, 33 * FRAME, "every frame of speech");
        assert!(
            out.len() - speech <= 15 * FRAME,
            "silence: {}",
            out.len() - speech
        );
    }

    #[test]
    fn without_the_detector_speech_is_kept_and_silence_is_not() {
        // Still being made when Stop has waited long enough.
        let mut k = Keeper::new(Some(VadSlot::loading()));
        let mut out = Vec::new();
        for f in hush_then_speech() {
            k.frame(&f, &mut out);
        }
        k.settle(&mut out, Duration::from_millis(50));
        assert_speech_kept(&out);

        // Could not be made: judged as it is heard. Before 1.61 the dictation failed.
        let slot = VadSlot::loading();
        slot.fill(None);
        let mut k = Keeper::new(Some(slot));
        let mut out = Vec::new();
        for f in hush_then_speech() {
            k.frame(&f, &mut out);
        }
        assert_speech_kept(&out);
    }

    /// Legion, 24 Dec: three of six silent dictations soon after opening left an
    /// empty History entry, because all they heard went to the speech model.
    #[test]
    fn a_silent_dictation_without_the_detector_keeps_nothing() {
        let mut k = Keeper::new(Some(VadSlot::loading()));
        let mut out = Vec::new();
        // A quiet room: a little noise, and a click of one frame.
        for (i, f) in frames(100, 0.001).into_iter().enumerate() {
            let f = if i == 50 { vec![0.2; FRAME] } else { f };
            k.frame(&f, &mut out);
        }
        k.settle(&mut out, Duration::from_millis(10));
        assert!(out.is_empty(), "kept {} samples", out.len());
    }

    #[test]
    fn quiet_speech_is_still_speech() {
        let slot = VadSlot::loading();
        slot.fill(None);
        let mut k = Keeper::new(Some(slot));
        let mut out = Vec::new();
        for f in frames(10, 0.004) {
            k.frame(&f, &mut out);
        }
        assert_eq!(out.len(), 10 * FRAME);
    }

    #[test]
    fn a_new_dictation_starts_with_nothing_held() {
        let mut k = Keeper::new(Some(VadSlot::loading()));
        let mut out = Vec::new();
        k.frame(&[SPEECH; FRAME], &mut out);
        k.reset();
        k.settle(&mut out, Duration::from_millis(10));
        assert!(out.is_empty());
    }

    #[test]
    fn only_the_first_fill_counts_and_waiting_says_whether_it_came() {
        let slot = VadSlot::loading();
        assert!(!slot.wait(Duration::from_millis(10)));
        slot.fill(None);
        slot.fill(Some(Box::new(Loud)));
        assert!(slot.wait(Duration::ZERO));
        assert!(matches!(*slot.lock(), VadState::Unavailable));
    }

    /// The whole recorder: Stop returns the speech the late detector found.
    #[test]
    fn stop_hands_back_what_the_late_detector_judged() {
        let (audio, audio_rx) = mpsc::channel();
        let (cmd, cmd_rx) = mpsc::channel();
        let slot = VadSlot::loading();
        let for_worker = slot.clone();
        let worker = std::thread::spawn(move || {
            let stop = Arc::new(AtomicBool::new(false));
            let lost = Arc::new(AtomicBool::new(false));
            run_consumer(
                16_000,
                Some(for_worker),
                audio_rx,
                cmd_rx,
                None,
                stop,
                None,
                lost,
            );
        });
        cmd.send(Cmd::Start).unwrap();
        audio.send(AudioChunk::Samples(vec![0.0; FRAME])).unwrap(); // Start is read by now
        audio.send(AudioChunk::Samples(vec![0.0; 16_000])).unwrap();
        audio
            .send(AudioChunk::Samples(vec![SPEECH; 16_000]))
            .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let late = slot.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            late.fill(Some(Box::new(Loud)));
        });
        let (tx, rx) = mpsc::channel();
        cmd.send(Cmd::Stop(tx)).unwrap();
        // The resampler's last frame is padded with silence when it is sent.
        let got = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("Stop is answered");
        assert!(got.len().abs_diff(16_000) <= FRAME, "got {}", got.len());
        assert!(got.iter().filter(|s| **s == SPEECH).count() >= 16_000 - FRAME);
        cmd.send(Cmd::Shutdown).unwrap();
        worker.join().unwrap();
    }
}
