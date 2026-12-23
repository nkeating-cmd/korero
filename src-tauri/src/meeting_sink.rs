//! Kōrero 1.58 (D1/D2): each side of a meeting is a long-lived Sink fed by a
//! replaceable Source.
//!
//! Up to 1.57 each side was one thread that owned the device, the resampler,
//! the segmenter and the WAV together, so the device could not change without
//! ending the recording. Worse, the WAV only grew when the device delivered
//! audio. WASAPI loopback delivers nothing while Windows plays nothing, so the
//! Others recording came out shorter than the meeting, and everything after a
//! quiet stretch landed earlier than it was said, out of step with You.
//!
//! Now:
//! * A `Source` (a cpal callback or the WASAPI poll loop) only moves mono f32
//!   chunks, tagged with its generation and sample rate, into the Sink's
//!   bounded channel. Its buffers come from its own pool, so the audio
//!   callback does not allocate once warmed up.
//! * The `Sink` owns the WAV, resampler, segmenter, level meter and sample
//!   count for the whole meeting. Whenever the WAV falls behind the recording
//!   clock (wall time minus pauses) it writes silence up to the clock, and
//!   that silence goes through the segmenter too, so a segment's `start_ms`
//!   is its offset in the WAV and both sides stay aligned.
//! * Changing device opens the new Source first, then makes its generation
//!   the active one, then stops the old Source. Chunks from any other
//!   generation are dropped, so two devices never overlap in the file, and a
//!   device that fails to open leaves the old one recording.

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Emitter};

use crate::audio_toolkit::audio::FrameResampler;
use crate::meeting_capture::{
    build_meeting_vad, create_wav, LevelEvent, SegmentSender, Segmenter, FLUSH_ERROR_WEIGHT,
    FLUSH_EVERY_SAMPLES, LEVEL_EVERY, MAX_WRITE_ERRORS,
};

pub(crate) const TARGET_RATE: u32 = 16_000;
const FRAME_SAMPLES: usize = 480;
const FRAME_DUR: Duration = Duration::from_millis(30);
/// Bounded chunk channel: ~256 device callbacks, about 2.5 s at WASAPI's
/// usual 10 ms. A stalled writer drops chunks (counted, logged) instead of
/// growing RAM without limit.
const CHANNEL_CAPACITY: usize = 256;
/// Write silence once the WAV is this far behind the recording clock. Well
/// above the jitter of a device that is delivering (tens of ms), so a working
/// microphone is never padded.
pub(crate) const PAD_BEHIND_SAMPLES: u64 = TARGET_RATE as u64 / 4; // 250 ms
/// At most this much silence per pass, so the loop stays responsive.
const PAD_STEP_SAMPLES: u64 = TARGET_RATE as u64 * 5;
/// A device that sent nothing for longer than this was silent, not late.
const GAP_SAMPLES: u64 = TARGET_RATE as u64 / 10; // 100 ms
const SINK_POLL: Duration = Duration::from_millis(100);

// ---------------------------------------------------------------------------
// Clock
// ---------------------------------------------------------------------------

/// Monotonic time, injectable so the alignment rules can be tested without
/// hardware or sleeping.
pub(crate) trait Clock: Send + Sync {
    fn now(&self) -> Duration;
}

pub(crate) struct SystemClock(Instant);

impl SystemClock {
    pub(crate) fn new() -> Self {
        Self(Instant::now())
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

#[derive(Default)]
struct PauseState {
    total: Duration,
    since: Option<Duration>,
}

/// The meeting's recording clock: wall time since start, minus time paused.
/// The UI's elapsed time and both Sinks' padding read this one clock.
pub(crate) struct RecordingClock {
    clock: Arc<dyn Clock>,
    start: Duration,
    paused: AtomicBool,
    state: Mutex<PauseState>,
}

impl RecordingClock {
    pub(crate) fn new(clock: Arc<dyn Clock>) -> Self {
        let start = clock.now();
        Self {
            clock,
            start,
            paused: AtomicBool::new(false),
            state: Mutex::new(PauseState::default()),
        }
    }

    pub(crate) fn system() -> Self {
        Self::new(Arc::new(SystemClock::new()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, PauseState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn elapsed(&self) -> Duration {
        let now = self.clock.now();
        let s = self.lock();
        let ongoing = s.since.map(|t| now.saturating_sub(t)).unwrap_or_default();
        now.saturating_sub(self.start)
            .saturating_sub(s.total + ongoing)
    }

    pub(crate) fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub(crate) fn pause(&self) {
        let mut s = self.lock();
        if s.since.is_none() {
            s.since = Some(self.clock.now());
        }
        self.paused.store(true, Ordering::Relaxed);
    }

    pub(crate) fn resume(&self) {
        let mut s = self.lock();
        if let Some(t) = s.since.take() {
            s.total += self.clock.now().saturating_sub(t);
        }
        self.paused.store(false, Ordering::Relaxed);
    }

    /// The recording clock in 16 kHz samples.
    pub(crate) fn target_samples(&self) -> u64 {
        (self.elapsed().as_micros() * TARGET_RATE as u128 / 1_000_000) as u64
    }
}

// ---------------------------------------------------------------------------
// Source side
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    You,
    Others,
}

impl Side {
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Side::You => "you",
            Side::Others => "others",
        }
    }
    pub(crate) fn parse(s: &str) -> Option<Self> {
        match s {
            "you" => Some(Side::You),
            "others" => Some(Side::Others),
            _ => None,
        }
    }
    pub(crate) fn index(self) -> usize {
        match self {
            Side::You => 0,
            Side::Others => 1,
        }
    }
}

/// One block of mono audio from a Source, at the device's own rate.
pub(crate) struct Chunk {
    gen: u64,
    rate: u32,
    /// The recording clock (16 kHz samples) when the Source sent it: where
    /// the chunk ends in the recording, however late the Sink gets to it.
    at: u64,
    samples: Vec<f32>,
    /// The Source's buffer pool: the Sink hands the Vec back for reuse.
    home: mpsc::Sender<Vec<f32>>,
}

pub(crate) enum SinkMsg {
    Chunk(Chunk),
    /// Answer with the counts once everything sent before it is written.
    /// (Tests use it to wait for the writer.)
    #[cfg(test)]
    Barrier(mpsc::Sender<SinkCounts>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SinkCounts {
    /// 16 kHz samples in the WAV, silence padding included.
    pub(crate) written: u64,
    /// Of those, samples a device actually delivered.
    pub(crate) real: u64,
}

/// What the device watcher reacts to (D2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeviceEvent {
    /// A Source's device went away (unplugged, invalidated).
    Lost {
        side: Side,
        gen: u64,
        error: String,
    },
    /// Windows' default output (eRender, eConsole) changed to this endpoint.
    DefaultOutput(Option<String>),
    Stop,
}

/// Lets a Source say its device is gone. Reports once.
#[derive(Clone)]
pub(crate) struct LostReporter {
    side: Side,
    gen: u64,
    tx: mpsc::Sender<DeviceEvent>,
    sent: Arc<AtomicBool>,
}

impl LostReporter {
    pub(crate) fn lost(&self, error: String) {
        if !self.sent.swap(true, Ordering::Relaxed) {
            log::warn!("Meeting {} device lost: {error}", self.side.tag());
            let _ = self.tx.send(DeviceEvent::Lost {
                side: self.side,
                gen: self.gen,
                error,
            });
        }
    }
}

/// A Source's end of the Sink's channel, with its own buffer pool.
pub(crate) struct SourceLink {
    gen: u64,
    clock: Arc<RecordingClock>,
    tx: mpsc::SyncSender<SinkMsg>,
    pool_tx: mpsc::Sender<Vec<f32>>,
    pool_rx: mpsc::Receiver<Vec<f32>>,
    reporter: LostReporter,
    overruns: u64,
}

impl SourceLink {
    /// An empty buffer, recycled when one is available.
    pub(crate) fn buffer(&mut self) -> Vec<f32> {
        let mut b = self.pool_rx.try_recv().unwrap_or_default();
        b.clear();
        b
    }

    /// Hand a chunk to the Sink without blocking (safe on an audio thread).
    pub(crate) fn send(&mut self, rate: u32, samples: Vec<f32>) {
        let chunk = Chunk {
            gen: self.gen,
            rate,
            at: self.clock.target_samples(),
            samples,
            home: self.pool_tx.clone(),
        };
        match self.tx.try_send(SinkMsg::Chunk(chunk)) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => {
                self.overruns += 1;
                if self.overruns == 1 || self.overruns.is_multiple_of(512) {
                    log::warn!(
                        "Meeting capture: writer back-pressure, {} chunk(s) dropped so far",
                        self.overruns
                    );
                }
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {}
        }
    }

    pub(crate) fn reporter(&self) -> LostReporter {
        self.reporter.clone()
    }
}

/// Mix interleaved frames down to mono f32, appending to `out`.
pub(crate) fn downmix_into<T: Copy>(
    data: &[T],
    channels: usize,
    conv: impl Fn(T) -> f32,
    out: &mut Vec<f32>,
) {
    if channels <= 1 {
        out.extend(data.iter().map(|&s| conv(s)));
    } else {
        out.extend(
            data.chunks_exact(channels)
                .map(|f| f.iter().map(|&s| conv(s)).sum::<f32>() / channels as f32),
        );
    }
}

/// A device delivering audio into a Sink. Stopping releases the device.
pub(crate) trait Source: Send {
    fn name(&self) -> String;
    /// The Windows endpoint ID, when known.
    fn id(&self) -> Option<String>;
    fn stop(self: Box<Self>);
}

/// Which device a side should record from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Want {
    /// You: the dictation microphone (else Windows' default input).
    /// Others: follow Windows' default output.
    Default,
    Device {
        id: String,
        name: String,
    },
}

/// Opens Sources. The real one talks to cpal and WASAPI
/// (`meeting_devices::DeviceOpener`); tests use a fake.
pub(crate) trait Opener: Send + Sync {
    fn open(&self, side: Side, want: &Want, link: SourceLink) -> Result<Box<dyn Source>, String>;
    /// The Windows default endpoint for this side right now.
    fn default_id(&self, side: Side) -> Option<String>;
}

// ---------------------------------------------------------------------------
// Sink
// ---------------------------------------------------------------------------

struct Out {
    writer: hound::WavWriter<BufWriter<File>>,
    segmenter: Option<Segmenter>,
    counts: SinkCounts,
    write_errors: u64,
    last_flush: u64,
    window_peak: f32,
}

impl Out {
    fn frame(&mut self, frame: &[f32], real: bool) {
        if let Some(seg) = self.segmenter.as_mut() {
            if real {
                seg.push(frame);
            } else {
                seg.push_padding(frame);
            }
        }
        for &s in frame {
            let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            if self.writer.write_sample(v).is_err() {
                self.write_errors += 1;
            } else {
                self.counts.written += 1;
                if real {
                    self.counts.real += 1;
                }
            }
        }
    }

    fn pad(&mut self, mut n: u64) {
        let zeros = [0.0f32; FRAME_SAMPLES];
        while n > 0 {
            let k = n.min(FRAME_SAMPLES as u64) as usize;
            self.frame(&zeros[..k], false);
            n -= k as u64;
        }
    }

    fn maybe_flush(&mut self) {
        if self.counts.written.saturating_sub(self.last_flush) >= FLUSH_EVERY_SAMPLES {
            if let Err(e) = self.writer.flush() {
                log::warn!("Meeting WAV flush failed: {e}");
                self.write_errors += FLUSH_ERROR_WEIGHT;
            }
            self.last_flush = self.counts.written;
        }
    }
}

/// Everything a Sink does, without the thread: tests drive it through the
/// same messages.
struct SinkCore {
    clock: Arc<RecordingClock>,
    active_gen: Arc<AtomicU64>,
    cur_gen: u64,
    resampler: Option<(u32, FrameResampler)>,
    /// Recording clock (16 kHz samples) when the last chunk was sent.
    last_chunk_at: Option<u64>,
    out: Out,
}

impl SinkCore {
    /// A new generation became active: close out the old device's audio.
    fn sync_gen(&mut self) {
        let active = self.active_gen.load(Ordering::SeqCst);
        if active != self.cur_gen {
            self.flush_resampler();
            if let Some(seg) = self.out.segmenter.as_mut() {
                seg.flush();
            }
            self.cur_gen = active;
            self.last_chunk_at = None;
        }
    }

    fn flush_resampler(&mut self) {
        if let Some((_, mut rs)) = self.resampler.take() {
            let out = &mut self.out;
            rs.flush_exact(|f| out.frame(f, true));
        }
    }

    fn on_chunk(&mut self, c: Chunk) {
        self.sync_gen();
        let Chunk {
            gen,
            rate,
            at: now,
            mut samples,
            home,
        } = c;
        // Paused audio is dropped (v1.19.0): never written, never segmented.
        if gen == self.cur_gen && rate > 0 && !samples.is_empty() && !self.clock.is_paused() {
            for &s in &samples {
                let a = s.abs();
                if a > self.out.window_peak {
                    self.out.window_peak = a;
                }
            }
            // A device that was silent (loopback sends nothing while Windows
            // plays nothing) or has just started: put this chunk where the
            // clock says it belongs, after the old device's tail.
            if self
                .last_chunk_at
                .is_none_or(|t| now.saturating_sub(t) > GAP_SAMPLES)
            {
                self.flush_resampler();
                let len = samples.len() as u64 * TARGET_RATE as u64 / rate as u64;
                let at = now.saturating_sub(len);
                if at > self.out.counts.written {
                    self.out.pad(at - self.out.counts.written);
                }
            }
            self.last_chunk_at = Some(now);
            if self.resampler.as_ref().map(|(r, _)| *r) != Some(rate) {
                self.flush_resampler();
                self.resampler = Some((
                    rate,
                    FrameResampler::new(rate as usize, TARGET_RATE as usize, FRAME_DUR).aligned(),
                ));
            }
            let out = &mut self.out;
            if let Some((_, rs)) = self.resampler.as_mut() {
                rs.push(&samples, |f| out.frame(f, true));
            }
        }
        samples.clear();
        let _ = home.send(samples);
    }

    /// Write silence up to the recording clock when the device has fallen
    /// more than `behind` samples short of it (a silent loopback, a device
    /// change, a device that is gone).
    fn catch_up(&mut self, behind: u64) {
        self.sync_gen();
        let target = self.clock.target_samples();
        let written = self.out.counts.written;
        if target > written + behind {
            // The device has gone quiet: its last audio (still inside the
            // resampler) belongs here, before the silence, not after it.
            self.flush_resampler();
            let written = self.out.counts.written;
            self.out
                .pad(target.saturating_sub(written).min(PAD_STEP_SAMPLES));
        }
        self.out.maybe_flush();
    }

    fn handle(&mut self, msg: SinkMsg) {
        match msg {
            SinkMsg::Chunk(c) => self.on_chunk(c),
            #[cfg(test)]
            SinkMsg::Barrier(reply) => {
                self.catch_up(PAD_BEHIND_SAMPLES);
                let _ = reply.send(self.out.counts);
            }
        }
    }

    /// End of the meeting: the last audio, silence up to the clock, the last
    /// segment, and a finalised WAV.
    fn finish(mut self) -> Result<SinkCounts, String> {
        self.sync_gen();
        self.flush_resampler();
        loop {
            let target = self.clock.target_samples();
            if target <= self.out.counts.written || self.out.write_errors > MAX_WRITE_ERRORS {
                break;
            }
            let before = self.out.counts.written;
            self.out.pad(target - before);
            if self.out.counts.written == before {
                break;
            }
        }
        if let Some(seg) = self.out.segmenter.as_mut() {
            seg.finish();
        }
        let counts = self.out.counts;
        drop(self.out.segmenter.take());
        self.out
            .writer
            .finalize()
            .map_err(|e| format!("Failed to finalise meeting WAV: {e}"))?;
        Ok(counts)
    }
}

/// The long-lived writer for one side of a meeting.
pub(crate) struct Sink {
    tx: mpsc::SyncSender<SinkMsg>,
    active_gen: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<SinkCounts, String>>>,
    clock: Arc<RecordingClock>,
    pub(crate) path: PathBuf,
}

impl Sink {
    /// Create the WAV at `path` (16 kHz mono, created new) and start the
    /// writer thread. `segments`: ship live speech segments. `live_stats`:
    /// count towards the meeting's health checks (the real meeting only).
    pub(crate) fn start(
        side: Side,
        path: PathBuf,
        clock: Arc<RecordingClock>,
        segments: Option<SegmentSender>,
        app: Option<AppHandle>,
        live_stats: bool,
    ) -> Result<Self, String> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: TARGET_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let writer = create_wav(&path, spec)
            .map_err(|e| format!("Failed to create {}: {e}", path.display()))?;
        let (tx, rx) = mpsc::sync_channel::<SinkMsg>(CHANNEL_CAPACITY);
        let active_gen = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let core_gen = active_gen.clone();
        let stop_w = stop.clone();
        let wpath = path.clone();
        let sink_clock = clock.clone();
        let worker = std::thread::Builder::new()
            .name(format!("meeting-sink-{}", side.tag()))
            .spawn(move || {
                // The VAD is built on this thread (v1.19.0).
                let segmenter = segments.map(|tx| {
                    let seg =
                        Segmenter::new(side.tag(), tx, build_meeting_vad(app.as_ref(), side.tag()));
                    if live_stats {
                        seg.with_live_stats()
                    } else {
                        seg
                    }
                });
                let core = SinkCore {
                    clock,
                    active_gen: core_gen,
                    cur_gen: 0,
                    resampler: None,
                    last_chunk_at: None,
                    out: Out {
                        writer,
                        segmenter,
                        counts: SinkCounts::default(),
                        write_errors: 0,
                        last_flush: 0,
                        window_peak: 0.0,
                    },
                };
                run_sink(core, rx, stop_w, app, side, wpath)
            })
            .map_err(|e| format!("Could not start the meeting writer: {e}"))?;
        Ok(Self {
            tx,
            active_gen,
            stop,
            worker: Some(worker),
            clock: sink_clock,
            path,
        })
    }

    pub(crate) fn link(
        &self,
        side: Side,
        gen: u64,
        events: mpsc::Sender<DeviceEvent>,
    ) -> SourceLink {
        let (pool_tx, pool_rx) = mpsc::channel();
        SourceLink {
            gen,
            clock: self.clock.clone(),
            tx: self.tx.clone(),
            pool_tx,
            pool_rx,
            reporter: LostReporter {
                side,
                gen,
                tx: events,
                sent: Arc::new(AtomicBool::new(false)),
            },
            overruns: 0,
        }
    }

    pub(crate) fn activate(&self, gen: u64) {
        self.active_gen.store(gen, Ordering::SeqCst);
    }

    /// Counts after everything sent so far is written (and padding applied).
    #[cfg(test)]
    pub(crate) fn barrier(&self) -> Option<SinkCounts> {
        let (t, r) = mpsc::channel();
        self.tx.send(SinkMsg::Barrier(t)).ok()?;
        r.recv_timeout(Duration::from_secs(5)).ok()
    }

    pub(crate) fn stop(mut self) -> Result<SinkCounts, String> {
        self.stop.store(true, Ordering::Relaxed);
        let h = self
            .worker
            .take()
            .ok_or_else(|| "Capture already stopped.".to_string())?;
        h.join()
            .map_err(|_| "Meeting writer panicked.".to_string())?
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run_sink(
    mut core: SinkCore,
    rx: mpsc::Receiver<SinkMsg>,
    stop: Arc<AtomicBool>,
    app: Option<AppHandle>,
    side: Side,
    path: PathBuf,
) -> Result<SinkCounts, String> {
    let mut last_emit = Instant::now();
    let mut abort: Option<String> = None;
    loop {
        match rx.recv_timeout(SINK_POLL) {
            Ok(m) => core.handle(m),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        core.catch_up(PAD_BEHIND_SAMPLES);

        // Live meter: the level of real audio, and how much real audio the
        // device has delivered (padding is not "captured").
        if let Some(app) = &app {
            if last_emit.elapsed() >= LEVEL_EVERY {
                let _ = app.emit(
                    "meeting-level",
                    LevelEvent {
                        source: side.tag(),
                        level: core.out.window_peak,
                        written: core.out.counts.real,
                    },
                );
                core.out.window_peak = 0.0;
                last_emit = Instant::now();
            }
        }

        if core.out.write_errors > MAX_WRITE_ERRORS {
            abort = Some(format!(
                "Recording to {} is failing (disk full or unwritable). \
                 Audio captured before the failure has been kept.",
                path.display()
            ));
            break;
        }

        if stop.load(Ordering::Relaxed) {
            while let Ok(m) = rx.try_recv() {
                core.handle(m);
            }
            break;
        }
    }

    if let Some(msg) = abort {
        let counts = core.out.counts;
        drop(core.out.segmenter.take());
        let _ = core.out.writer.finalize();
        log::error!("Meeting capture aborted: {msg}");
        if let Some(app) = &app {
            let _ = app.emit("meeting-capture-error", msg.clone());
        }
        let _ = counts;
        return Err(msg);
    }
    core.finish()
}

// ---------------------------------------------------------------------------
// One side: a Sink and its current Source
// ---------------------------------------------------------------------------

pub(crate) struct SideCapture {
    side: Side,
    sink: Sink,
    source: Option<Box<dyn Source>>,
    gen: u64,
    want: Want,
    events: mpsc::Sender<DeviceEvent>,
}

impl SideCapture {
    /// Open `want` on a fresh Sink. On failure the Sink is stopped and its
    /// empty WAV removed.
    pub(crate) fn start(
        side: Side,
        sink: Sink,
        opener: &dyn Opener,
        want: Want,
        events: mpsc::Sender<DeviceEvent>,
    ) -> Result<Self, String> {
        let mut sc = Self {
            side,
            sink,
            source: None,
            gen: 0,
            want: want.clone(),
            events,
        };
        match sc.switch(opener, want) {
            Ok(()) => Ok(sc),
            Err(e) => {
                let path = sc.sink.path.clone();
                let _ = sc.stop();
                let _ = std::fs::remove_file(&path);
                Err(e)
            }
        }
    }

    /// Record from `want` instead. The new device is opened first: if that
    /// fails, the old one keeps recording and the error is returned.
    pub(crate) fn switch(&mut self, opener: &dyn Opener, want: Want) -> Result<(), String> {
        let gen = self.gen + 1;
        let link = self.sink.link(self.side, gen, self.events.clone());
        if self.source.is_none() {
            // Nothing to overlap with: take the first chunk too.
            self.sink.activate(gen);
        }
        let fresh = opener.open(self.side, &want, link)?;
        self.gen = gen;
        self.sink.activate(gen);
        if let Some(old) = self.source.replace(fresh) {
            old.stop();
        }
        self.want = want;
        Ok(())
    }

    pub(crate) fn name(&self) -> String {
        self.source.as_ref().map(|s| s.name()).unwrap_or_default()
    }
    pub(crate) fn device_id(&self) -> Option<String> {
        self.source.as_ref().and_then(|s| s.id())
    }
    pub(crate) fn want(&self) -> &Want {
        &self.want
    }
    pub(crate) fn gen(&self) -> u64 {
        self.gen
    }
    pub(crate) fn path(&self) -> &PathBuf {
        &self.sink.path
    }
    #[cfg(test)]
    pub(crate) fn counts(&self) -> Option<SinkCounts> {
        self.sink.barrier()
    }

    pub(crate) fn stop(mut self) -> Result<SinkCounts, String> {
        if let Some(s) = self.source.take() {
            s.stop();
        }
        let Self { sink, .. } = self;
        sink.stop()
    }
}

// ---------------------------------------------------------------------------
// Both sides, device changes, and the watcher's rules (D2)
// ---------------------------------------------------------------------------

/// A device change during a meeting, for the live view and the meeting's
/// "What happened" notes (worded in the UI, so it can be translated).
#[derive(Serialize, Deserialize, Clone, Debug, Type, PartialEq)]
pub struct DeviceChange {
    /// "you" or "others".
    pub side: String,
    pub device: String,
    /// Recording time of the change, pauses excluded.
    pub at_secs: u32,
    /// "user" (chosen), "default" (Windows' default output changed),
    /// "lost" (the device went away), "missing" (the chosen device was not
    /// connected at Start).
    pub reason: String,
}

/// How many times each side has changed device; the health checks start
/// afresh for a side when its count moves.
#[derive(Default)]
pub(crate) struct SwapCounts([AtomicU64; 2]);

impl SwapCounts {
    pub(crate) fn bump(&self, side: Side) {
        self.0[side.index()].fetch_add(1, Ordering::Relaxed);
    }
    pub(crate) fn get(&self) -> [u64; 2] {
        [
            self.0[0].load(Ordering::Relaxed),
            self.0[1].load(Ordering::Relaxed),
        ]
    }
}

pub(crate) struct Sides {
    pub(crate) you: SideCapture,
    pub(crate) others: Option<SideCapture>,
    pub(crate) changes: Vec<DeviceChange>,
    pub(crate) swaps: Arc<SwapCounts>,
    clock: Arc<RecordingClock>,
}

impl Sides {
    pub(crate) fn new(
        you: SideCapture,
        others: Option<SideCapture>,
        clock: Arc<RecordingClock>,
        swaps: Arc<SwapCounts>,
    ) -> Self {
        Self {
            you,
            others,
            changes: Vec::new(),
            swaps,
            clock,
        }
    }

    pub(crate) fn get(&self, side: Side) -> Option<&SideCapture> {
        match side {
            Side::You => Some(&self.you),
            Side::Others => self.others.as_ref(),
        }
    }

    pub(crate) fn get_mut(&mut self, side: Side) -> Option<&mut SideCapture> {
        match side {
            Side::You => Some(&mut self.you),
            Side::Others => self.others.as_mut(),
        }
    }

    /// Note a change that happened outside `switch` (e.g. at Start).
    pub(crate) fn note(&mut self, side: Side, device: String, reason: &str) -> DeviceChange {
        let change = DeviceChange {
            side: side.tag().to_string(),
            device,
            at_secs: self.clock.elapsed().as_secs().min(u32::MAX as u64) as u32,
            reason: reason.to_string(),
        };
        self.changes.push(change.clone());
        change
    }

    pub(crate) fn switch(
        &mut self,
        opener: &dyn Opener,
        side: Side,
        want: Want,
        reason: &str,
    ) -> Result<DeviceChange, String> {
        let sc = self
            .get_mut(side)
            .ok_or_else(|| "System audio isn't being recorded in this meeting.".to_string())?;
        sc.switch(opener, want)?;
        let name = sc.name();
        self.swaps.bump(side);
        Ok(self.note(side, name, reason))
    }

    /// Stop both sides and finish their WAVs, so each header counts every
    /// sample written. Quit anyway (1.61, B-160-06) uses this; before, the
    /// header only caught up at the 5-second flush, hiding the last seconds.
    pub(crate) fn stop(
        self,
    ) -> (
        Result<SinkCounts, String>,
        Option<Result<SinkCounts, String>>,
    ) {
        let you = self.you.stop();
        let others = self.others.map(|o| o.stop());
        (you, others)
    }
}

/// Wait this long after the last device event before acting, so a burst
/// (a Bluetooth headset switching mic and output, Windows announcing the
/// same default more than once) is one change.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(500);
/// A failed fallback is tried again after this long.
const RETRY: Duration = Duration::from_secs(5);

/// The watcher's state between events.
#[derive(Default)]
pub(crate) struct Watch {
    due_at: Option<Duration>,
    default_changed: bool,
    lost: [Option<u64>; 2],
}

impl Watch {
    pub(crate) fn note(&mut self, ev: &DeviceEvent, now: Duration) {
        match ev {
            DeviceEvent::Lost { side, gen, .. } => self.lost[side.index()] = Some(*gen),
            DeviceEvent::DefaultOutput(_) => self.default_changed = true,
            DeviceEvent::Stop => return,
        }
        self.due_at = Some(now + DEBOUNCE);
    }

    pub(crate) fn wait(&self, now: Duration) -> Duration {
        match self.due_at {
            Some(t) => t.saturating_sub(now),
            None => Duration::from_secs(1),
        }
    }

    pub(crate) fn due(&self, now: Duration) -> bool {
        self.due_at.is_some_and(|t| now >= t)
    }

    /// Act on what was noted: a side whose current device was lost goes
    /// back to its default; Others, when it follows the default, moves to a
    /// new default output (an unchanged default is ignored).
    pub(crate) fn reconcile(
        &mut self,
        sides: &mut Sides,
        opener: &dyn Opener,
        now: Duration,
    ) -> Vec<Result<DeviceChange, (Side, String)>> {
        let default_changed = std::mem::take(&mut self.default_changed);
        let lost = std::mem::take(&mut self.lost);
        self.due_at = None;
        let mut out = Vec::new();
        for side in [Side::You, Side::Others] {
            let Some(sc) = sides.get(side) else { continue };
            let is_lost = lost[side.index()] == Some(sc.gen());
            let follow = side == Side::Others
                && default_changed
                && *sc.want() == Want::Default
                && opener
                    .default_id(side)
                    .is_some_and(|d| Some(d) != sc.device_id());
            if !is_lost && !follow {
                continue;
            }
            let reason = if is_lost { "lost" } else { "default" };
            match sides.switch(opener, side, Want::Default, reason) {
                Ok(c) => out.push(Ok(c)),
                Err(e) => {
                    if is_lost {
                        // Still dead: try again later rather than record
                        // silence for the rest of the meeting.
                        self.lost[side.index()] = lost[side.index()];
                        self.due_at = Some(now + RETRY);
                    }
                    out.push(Err((side, e)));
                }
            }
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::meeting_capture::LiveSegment;

    pub(crate) struct ManualClock(Mutex<Duration>);

    impl ManualClock {
        pub(crate) fn new() -> Arc<Self> {
            Arc::new(Self(Mutex::new(Duration::ZERO)))
        }
        pub(crate) fn advance(&self, d: Duration) {
            *self.0.lock().unwrap() += d;
        }
    }

    impl Clock for ManualClock {
        fn now(&self) -> Duration {
            *self.0.lock().unwrap()
        }
    }

    /// A pretend device. The test calls `feed`, as a device callback would.
    pub(crate) struct FakeDevice {
        id: String,
        name: String,
        rate: u32,
        channels: usize,
        level: f32,
        link: Mutex<Option<SourceLink>>,
    }

    impl FakeDevice {
        fn new(id: &str, rate: u32, channels: usize, level: f32) -> Arc<Self> {
            Arc::new(Self {
                id: id.into(),
                name: format!("{id} device"),
                rate,
                channels,
                level,
                link: Mutex::new(None),
            })
        }
        /// Deliver `ms` of audio (interleaved, downmixed like the real ones).
        fn feed(&self, ms: u64) {
            if let Some(link) = self.link.lock().unwrap().as_mut() {
                let frames = (self.rate as u64 * ms / 1000) as usize;
                let interleaved = vec![self.level; frames * self.channels];
                let mut buf = link.buffer();
                downmix_into(&interleaved, self.channels, |s| s, &mut buf);
                link.send(self.rate, buf);
            }
        }
        fn open(&self) -> bool {
            self.link.lock().unwrap().is_some()
        }
        fn unplug(&self) {
            if let Some(link) = self.link.lock().unwrap().take() {
                link.reporter()
                    .lost("Windows returned an error: 0x88890004".into());
            }
        }
    }

    struct FakeSource(Arc<FakeDevice>);

    impl Source for FakeSource {
        fn name(&self) -> String {
            self.0.name.clone()
        }
        fn id(&self) -> Option<String> {
            Some(self.0.id.clone())
        }
        fn stop(self: Box<Self>) {
            self.0.link.lock().unwrap().take();
        }
    }

    #[derive(Default)]
    pub(crate) struct FakeOpener {
        devices: Mutex<Vec<Arc<FakeDevice>>>,
        defaults: Mutex<[String; 2]>,
        failing: Mutex<Vec<String>>,
    }

    impl FakeOpener {
        fn add(&self, d: &Arc<FakeDevice>) {
            self.devices.lock().unwrap().push(d.clone());
        }
        fn set_default(&self, side: Side, id: &str) {
            self.defaults.lock().unwrap()[side.index()] = id.into();
        }
        fn fail(&self, id: &str) {
            self.failing.lock().unwrap().push(id.into());
        }
    }

    impl Opener for FakeOpener {
        fn open(
            &self,
            side: Side,
            want: &Want,
            link: SourceLink,
        ) -> Result<Box<dyn Source>, String> {
            let id = match want {
                Want::Default => self.defaults.lock().unwrap()[side.index()].clone(),
                Want::Device { id, .. } => id.clone(),
            };
            if self.failing.lock().unwrap().contains(&id) {
                return Err(format!("{id} is in use by another app"));
            }
            let dev = self
                .devices
                .lock()
                .unwrap()
                .iter()
                .find(|d| d.id == id)
                .cloned()
                .ok_or_else(|| format!("{id} is not connected"))?;
            *dev.link.lock().unwrap() = Some(link);
            Ok(Box::new(FakeSource(dev)))
        }
        fn default_id(&self, side: Side) -> Option<String> {
            Some(self.defaults.lock().unwrap()[side.index()].clone())
        }
    }

    fn want(d: &Arc<FakeDevice>) -> Want {
        Want::Device {
            id: d.id.clone(),
            name: d.name.clone(),
        }
    }

    fn temp_wav(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("korero-sink-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("{tag}.wav"));
        let _ = std::fs::remove_file(&p);
        p
    }

    fn read_wav(p: &PathBuf) -> Vec<f32> {
        let mut r = hound::WavReader::open(p).unwrap();
        assert_eq!(r.spec().sample_rate, 16_000);
        assert_eq!(r.spec().channels, 1);
        r.samples::<i16>()
            .map(|s| s.unwrap() as f32 / i16::MAX as f32)
            .collect()
    }

    struct Rig {
        clock: Arc<ManualClock>,
        rec: Arc<RecordingClock>,
        opener: FakeOpener,
        events_tx: mpsc::Sender<DeviceEvent>,
        events_rx: mpsc::Receiver<DeviceEvent>,
    }

    impl Rig {
        fn new() -> Self {
            let clock = ManualClock::new();
            let rec = Arc::new(RecordingClock::new(clock.clone()));
            let (events_tx, events_rx) = mpsc::channel();
            Self {
                clock,
                rec,
                opener: FakeOpener::default(),
                events_tx,
                events_rx,
            }
        }
        fn side(
            &self,
            side: Side,
            tag: &str,
            want: Want,
            seg: Option<SegmentSender>,
        ) -> SideCapture {
            let sink =
                Sink::start(side, temp_wav(tag), self.rec.clone(), seg, None, false).unwrap();
            SideCapture::start(side, sink, &self.opener, want, self.events_tx.clone()).unwrap()
        }
        /// Let `ms` of wall time pass in 10 ms device callbacks.
        fn run(&self, ms: u64, devices: &[&Arc<FakeDevice>], sides: &[&SideCapture]) {
            for step in 0..ms / 10 {
                self.clock.advance(Duration::from_millis(10));
                for d in devices {
                    d.feed(10);
                }
                if step % 10 == 9 {
                    for s in sides {
                        s.counts().unwrap();
                    }
                }
            }
            for s in sides {
                s.counts().unwrap();
            }
        }
    }

    const MS: usize = 16; // samples per ms at 16 kHz
    const TOL: usize = 50 * MS; // 50 ms

    #[test]
    fn silent_loopback_keeps_the_others_track_aligned_with_wall_time() {
        // WASAPI loopback sends NO packets while Windows plays nothing. Before
        // 1.58 the Others WAV simply stopped growing, so it ended shorter than
        // the meeting and its later lines were stamped too early.
        let rig = Rig::new();
        let mic = FakeDevice::new("mic", 48_000, 1, 0.1);
        let call = FakeDevice::new("call", 48_000, 2, 0.4);
        rig.opener.add(&mic);
        rig.opener.add(&call);
        let (seg_tx, seg_rx) = mpsc::sync_channel::<LiveSegment>(64);
        let you = rig.side(Side::You, "drift-you", want(&mic), None);
        let others = rig.side(Side::Others, "drift-others", want(&call), Some(seg_tx));

        rig.run(2_000, &[&mic, &call], &[&you, &others]); // both sides talk
                                                          // The call goes quiet: no packets. The file keeps up with the clock
                                                          // during the silence too, so a crash here still leaves an aligned
                                                          // recording.
        rig.run(3_000, &[&mic], &[&you, &others]);
        let mid = others.counts().unwrap().written as usize;
        assert!(
            mid.abs_diff(5_000 * MS) <= 300 * MS,
            "Others had {mid} samples at 5 s"
        );
        rig.run(1_000, &[&mic, &call], &[&you, &others]); // the call speaks again

        let (yp, op) = (you.path().clone(), others.path().clone());
        let yc = you.stop().unwrap();
        let oc = others.stop().unwrap();
        let (y, o) = (read_wav(&yp), read_wav(&op));
        let wall = 6_000 * MS;
        assert!(
            y.len().abs_diff(wall) <= TOL,
            "You is {} samples, wall {wall}",
            y.len()
        );
        assert!(
            o.len().abs_diff(wall) <= TOL,
            "Others is {} samples, wall {wall}",
            o.len()
        );
        assert!(
            o.len().abs_diff(y.len()) <= TOL,
            "sides differ: {} vs {}",
            y.len(),
            o.len()
        );
        // The call's last second sits at 5-6 s in the file, not at 2-3 s.
        assert!(o[3_500 * MS].abs() < 0.01, "silence at 3.5 s");
        assert!(
            (o[5_500 * MS] - 0.4).abs() < 0.05,
            "call audio at 5.5 s: {}",
            o[5_500 * MS]
        );
        assert!(
            oc.real < oc.written,
            "padding is not counted as captured audio"
        );
        assert!(yc.real > 0);
        // Segments are stamped with their offset in the WAV.
        let last = seg_rx
            .try_iter()
            .last()
            .expect("a segment from the last second");
        let loud_at = last.samples.iter().position(|v| v.abs() > 0.2).unwrap() as u64 / MS as u64;
        let speech_ms = last.start_ms + loud_at;
        assert!(
            speech_ms.abs_diff(5_000) <= 60,
            "the call's speech is stamped at {speech_ms} ms"
        );
    }

    #[test]
    fn quit_anyway_finishes_the_file_so_its_last_seconds_are_kept() {
        // B-160-06: a WAV's header caught up only at each 5-second flush, so a
        // meeting left open at Quit anyway read as up to 5 s shorter than it was.
        let rig = Rig::new();
        let mic = FakeDevice::new("mic", 48_000, 1, 0.1);
        rig.opener.add(&mic);
        let you = rig.side(Side::You, "quit-you", want(&mic), None);
        rig.run(7_000, &[&mic], &[&you]);
        let path = you.path().clone();
        let before = hound::WavReader::open(&path).unwrap().len() as usize;
        assert!(
            before <= 5_500 * MS,
            "the open file's header already counted {before} samples"
        );

        let sides = Sides::new(you, None, rig.rec.clone(), Arc::new(SwapCounts::default()));
        let (you, others) = sides.stop();
        you.unwrap();
        assert!(others.is_none());
        let after = read_wav(&path).len();
        assert!(
            after.abs_diff(7_000 * MS) <= TOL,
            "the finished file holds {after} samples"
        );
    }

    #[test]
    fn a_call_resuming_after_silence_lands_at_its_clock_time() {
        // The Sink driven directly, without its thread, so nothing pads
        // during the silence and only the resume rule can place the audio.
        let clock = ManualClock::new();
        let rec = Arc::new(RecordingClock::new(clock.clone()));
        let path = temp_wav("resume-core");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: TARGET_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut core = SinkCore {
            clock: rec.clone(),
            active_gen: Arc::new(AtomicU64::new(1)),
            cur_gen: 1,
            resampler: None,
            last_chunk_at: None,
            out: Out {
                writer: create_wav(&path, spec).unwrap(),
                segmenter: None,
                counts: SinkCounts::default(),
                write_errors: 0,
                last_flush: 0,
                window_peak: 0.0,
            },
        };
        let (home, _pool) = mpsc::channel();
        let mut feed = |ms: u64, level: f32| {
            for _ in 0..ms / 10 {
                clock.advance(Duration::from_millis(10));
                core.on_chunk(Chunk {
                    gen: 1,
                    rate: 48_000,
                    at: rec.target_samples(),
                    samples: vec![level; 480],
                    home: home.clone(),
                });
            }
        };
        feed(1_000, 0.4); // the call talks for 1 s
        clock.advance(Duration::from_secs(2)); // then 2 s with no packets at all
        feed(500, -0.4); // and talks again
        drop(feed);
        core.finish().unwrap();
        let s = read_wav(&path);
        let last_before = s.iter().rposition(|&v| v > 0.25).unwrap();
        let first_after = s.iter().position(|&v| v < -0.25).unwrap();
        assert!(
            last_before.abs_diff(1_000 * MS) <= 5 * MS,
            "the first second ends at {last_before}"
        );
        assert!(
            first_after.abs_diff(3_000 * MS) <= 5 * MS,
            "the call resumes at {first_after}, not at 3 s"
        );
        assert!(
            s.len().abs_diff(3_500 * MS) <= 5 * MS,
            "{} samples",
            s.len()
        );
    }

    #[test]
    fn switching_48k_stereo_to_44k1_mono_mid_stream_gives_one_continuous_file() {
        let rig = Rig::new();
        let a = FakeDevice::new("a", 48_000, 2, -0.5);
        let b = FakeDevice::new("b", 44_100, 1, 0.5);
        rig.opener.add(&a);
        rig.opener.add(&b);
        let mut you = rig.side(Side::You, "switch-you", want(&a), None);
        rig.run(3_000, &[&a, &b], &[&you]);
        you.switch(&rig.opener, want(&b)).unwrap();
        assert!(!a.open(), "the old device was released");
        rig.run(3_000, &[&a, &b], &[&you]);
        let p = you.path().clone();
        you.stop().unwrap();
        let s = read_wav(&p);
        let wall = 6_000 * MS;
        assert!(
            s.len().abs_diff(wall) <= TOL,
            "{} samples, wall {wall}",
            s.len()
        );
        let first_b = s
            .iter()
            .position(|&v| v > 0.25)
            .expect("device b was recorded");
        assert!(first_b.abs_diff(3_000 * MS) <= TOL, "b starts at {first_b}");
        assert!(
            s[first_b..].iter().all(|&v| v > -0.25),
            "device a audio after device b: overlapping (duplicate) frames"
        );
        let a_part = s[..first_b].iter().filter(|&&v| v < -0.25).count();
        assert!(a_part >= 2_900 * MS, "only {a_part} samples of device a");
    }

    #[test]
    fn a_failed_switch_keeps_the_old_device_recording() {
        let rig = Rig::new();
        let a = FakeDevice::new("a", 48_000, 1, 0.3);
        let busy = FakeDevice::new("busy", 48_000, 1, 0.3);
        rig.opener.add(&a);
        rig.opener.add(&busy);
        rig.opener.fail("busy");
        let mut you = rig.side(Side::You, "fail-you", want(&a), None);
        rig.run(1_000, &[&a], &[&you]);
        let before = you.counts().unwrap().real;
        assert!(you.switch(&rig.opener, want(&busy)).is_err());
        assert_eq!(you.name(), "a device");
        rig.run(1_000, &[&a], &[&you]);
        let after = you.counts().unwrap().real;
        assert!(
            after >= before + 900 * MS as u64,
            "real samples {before} -> {after}"
        );
        you.stop().unwrap();
    }

    #[test]
    fn switching_while_paused_then_resuming_keeps_the_file_on_the_recording_clock() {
        let rig = Rig::new();
        let a = FakeDevice::new("a", 48_000, 1, -0.5);
        let b = FakeDevice::new("b", 44_100, 2, 0.5);
        rig.opener.add(&a);
        rig.opener.add(&b);
        let mut you = rig.side(Side::You, "pause-you", want(&a), None);
        rig.run(2_000, &[&a], &[&you]);
        rig.rec.pause();
        rig.run(3_000, &[&a], &[&you]); // dropped
        you.switch(&rig.opener, want(&b)).unwrap();
        rig.run(1_000, &[&b], &[&you]); // still paused: dropped
        rig.rec.resume();
        rig.run(2_000, &[&b], &[&you]);
        let p = you.path().clone();
        you.stop().unwrap();
        let s = read_wav(&p);
        let rec_time = 4_000 * MS; // 2 s + 2 s; the 4 s paused are not in the file
        assert!(
            s.len().abs_diff(rec_time) <= TOL,
            "{} samples, expected {rec_time}",
            s.len()
        );
        let first_b = s
            .iter()
            .position(|&v| v > 0.25)
            .expect("device b was recorded");
        assert!(first_b.abs_diff(2_000 * MS) <= TOL, "b starts at {first_b}");
        assert!(s[first_b..].iter().all(|&v| v > -0.25));
    }

    #[test]
    fn an_unplugged_device_falls_back_to_the_default() {
        let rig = Rig::new();
        let brio = FakeDevice::new("brio", 48_000, 1, 0.2);
        let laptop = FakeDevice::new("laptop", 48_000, 1, 0.2);
        rig.opener.add(&brio);
        rig.opener.add(&laptop);
        rig.opener.set_default(Side::You, "laptop");
        let you = rig.side(Side::You, "unplug-you", want(&brio), None);
        let mut sides = Sides::new(you, None, rig.rec.clone(), Arc::new(SwapCounts::default()));
        rig.run(1_000, &[&brio], &[&sides.you]);

        brio.unplug();
        let mut watch = Watch::default();
        let ev = rig.events_rx.try_recv().expect("the loss was reported");
        watch.note(&ev, rig.clock.now());
        assert!(!watch.due(rig.clock.now()));
        rig.run(600, &[&laptop], &[&sides.you]);
        assert!(watch.due(rig.clock.now()));
        let done = watch.reconcile(&mut sides, &rig.opener, rig.clock.now());
        assert_eq!(done.len(), 1);
        let change = done[0].clone().unwrap();
        assert_eq!(
            (change.reason.as_str(), change.device.as_str()),
            ("lost", "laptop device")
        );
        assert_eq!(sides.swaps.get(), [1, 0]);

        let before = sides.you.counts().unwrap().real;
        rig.run(1_000, &[&laptop], &[&sides.you]);
        let after = sides.you.counts().unwrap().real;
        assert!(
            after >= before + 900 * MS as u64,
            "the default device records: {before} -> {after}"
        );
        let p = sides.you.path().clone();
        let _ = sides.stop();
        let s = read_wav(&p);
        assert!(s.len().abs_diff(2_600 * MS) <= TOL, "{} samples", s.len());
    }

    #[test]
    fn a_bluetooth_headset_flip_is_one_change_and_a_repeated_default_is_ignored() {
        let rig = Rig::new();
        let speakers = FakeDevice::new("speakers", 48_000, 2, 0.2);
        let headset = FakeDevice::new("headset", 48_000, 2, 0.2);
        rig.opener.add(&speakers);
        rig.opener.add(&headset);
        rig.opener.set_default(Side::You, "speakers");
        rig.opener.set_default(Side::Others, "speakers");
        let you_dev = FakeDevice::new("mic", 48_000, 1, 0.2);
        rig.opener.add(&you_dev);
        let you = rig.side(Side::You, "bt-you", want(&you_dev), None);
        let others = rig.side(Side::Others, "bt-others", Want::Default, None);
        let mut sides = Sides::new(
            you,
            Some(others),
            rig.rec.clone(),
            Arc::new(SwapCounts::default()),
        );
        let mut watch = Watch::default();

        // The headset connects: Windows moves the default output to it and
        // the old endpoint is invalidated, in a burst.
        rig.opener.set_default(Side::Others, "headset");
        speakers.unplug();
        let lost = rig.events_rx.try_recv().unwrap();
        for (i, ev) in [
            lost,
            DeviceEvent::DefaultOutput(Some("headset".into())),
            DeviceEvent::DefaultOutput(Some("headset".into())),
        ]
        .iter()
        .enumerate()
        {
            rig.clock.advance(Duration::from_millis(100 * i as u64));
            watch.note(ev, rig.clock.now());
        }
        rig.clock.advance(DEBOUNCE);
        let done = watch.reconcile(&mut sides, &rig.opener, rig.clock.now());
        assert_eq!(done.len(), 1, "one change, not one per event");
        assert_eq!(sides.others.as_ref().unwrap().name(), "headset device");

        // Windows repeats the same default: nothing happens.
        watch.note(
            &DeviceEvent::DefaultOutput(Some("headset".into())),
            rig.clock.now(),
        );
        rig.clock.advance(DEBOUNCE);
        assert!(watch
            .reconcile(&mut sides, &rig.opener, rig.clock.now())
            .is_empty());
        assert_eq!(sides.changes.len(), 1);
        let _ = sides.stop();
    }
}
