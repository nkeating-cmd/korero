//! Kōrero fork (v1.13.6): native WASAPI loopback capture for the "Others"
//! stream.
//!
//! The cpal loopback path (input stream built on an output device) proved
//! unreliable on real hardware — streams built and started but produced no
//! data. This module talks to WASAPI directly via the `wasapi` crate:
//! shared-mode capture on the DEFAULT render device with AUTOCONVERTPCM, so
//! the audio engine hands us 16 kHz mono f32 regardless of the device's mix
//! format. Event-driven with a 200 ms timeout poll — the known quirk where
//! loopback events don't fire without an active render stream degrades to
//! polling instead of stalling, and a silent system still observes the stop
//! flag promptly.
//!
//! 1.58: this is only a Source now; the WAV, resampler, segmenter and meters
//! live in the side's Sink (`meeting_sink.rs`), shared with the cpal Source.

#![cfg(windows)]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::Duration;

use wasapi::{initialize_mta, DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

use crate::meeting_sink::{Source, SourceLink};

const TARGET_RATE: usize = 16_000;

/// Kōrero (v1.26.0): turn a raw WASAPI HRESULT into something a human can act
/// on, and say what it means for the recording in progress.
///
/// WHY: Nic hit `System loopback read failed: Windows returned an error:
/// 0x88890004` mid-session (screenshot, 2026-08-04). That code is
/// AUDCLNT_E_DEVICE_INVALIDATED and it is COMMON on a laptop — plugging in
/// headphones, a Bluetooth headset dropping, a dock connecting, or a driver
/// reset all invalidate the default render device. The old message named the
/// hex code and nothing else, so it read as an unexplained crash. Worse, the
/// consequence went unstated: the "Others" stream is dead from that moment,
/// the mic keeps recording, and the user only discovers the other half of the
/// call is missing once the meeting is over.
///
/// The raw code is retained at the end of every message — it is what makes a
/// log searchable, and dropping it would trade one diagnostic problem for
/// another.
pub(crate) fn describe_wasapi_error(raw: &str) -> String {
    // Match on the hex code appearing anywhere in the crate's error text
    // rather than parsing it — the `wasapi` crate's Display format is not a
    // stable contract, but the code within it is.
    let hay = raw.to_ascii_uppercase();
    let known: &[(&str, &str)] = &[
        (
            "88890004",
            "Your audio output device changed or was disconnected \
             (headphones, Bluetooth, a dock, or a driver reset)",
        ),
        (
            "88890001",
            "Windows rejected the loopback audio format",
        ),
        (
            "8889000A",
            "Another application took exclusive control of the audio device",
        ),
        (
            "88890003",
            "The audio service is not running",
        ),
        (
            "88890014",
            "Windows Audio reported the endpoint was removed",
        ),
    ];
    let cause = known
        .iter()
        .find(|(code, _)| hay.contains(code))
        .map(|(_, text)| *text);

    match cause {
        Some(text) => format!(
            "{text}, so system audio (Others) stopped being captured. \
             Your microphone kept recording, so this meeting has the You side \
             only from that point. Stop and restart the recording to capture \
             both sides again. [{raw}]"
        ),
        None => format!(
            "System audio (Others) capture stopped. Your microphone kept \
             recording, so this meeting has the You side only from that point. \
             [{raw}]"
        ),
    }
}

#[cfg(test)]
mod wasapi_error_tests {
    use super::describe_wasapi_error;

    #[test]
    fn names_the_device_invalidated_cause() {
        // The exact string Nic saw, 2026-08-04.
        let msg = describe_wasapi_error("Windows returned an error: 0x88890004");
        assert!(msg.contains("output device changed"), "cause not named: {msg}");
        assert!(msg.contains("microphone kept recording"), "consequence not stated: {msg}");
        assert!(msg.contains("0x88890004"), "raw code dropped: {msg}");
    }

    #[test]
    fn lowercase_hex_still_matches() {
        assert!(describe_wasapi_error("err 0x88890004").contains("output device changed"));
        assert!(describe_wasapi_error("ERR 0X88890004").contains("output device changed"));
    }

    #[test]
    fn unknown_codes_still_state_the_consequence() {
        let msg = describe_wasapi_error("Windows returned an error: 0xDEADBEEF");
        assert!(msg.contains("microphone kept recording"), "{msg}");
        assert!(msg.contains("0xDEADBEEF"), "raw code dropped: {msg}");
        assert!(!msg.contains("output device changed"), "false attribution: {msg}");
    }
}

/// Kōrero 1.44: live proof that loopback capture still works after moving
/// `wasapi` 0.23 -> 0.25 (RUSTSEC-2026-0332). Needs a Windows machine with a
/// default output device and something playing on it (the runner plays a
/// quiet tone). 1.58: drives the new Sink + WasapiSource. Run with:
/// cargo test --lib meeting_capture_wasapi::live_tests -- --ignored --nocapture --test-threads=1
#[cfg(test)]
mod live_tests {
    use crate::meeting_sink::{RecordingClock, Side, Sink};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    #[test]
    #[ignore = "live: needs a Windows output device with audio playing"]
    fn live_loopback_captures_what_is_playing() {
        let path =
            std::env::temp_dir().join(format!("korero-144-loopback-{}.wav", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let clock = Arc::new(RecordingClock::system());
        let sink = Sink::start(Side::Others, path.clone(), clock, None, None, false).expect("sink");
        let (ev_tx, _ev_rx) = mpsc::channel();
        sink.activate(1);
        let src = super::WasapiSource::open(None, sink.link(Side::Others, 1, ev_tx))
            .map_err(|e| e.0)
            .expect("loopback starts");
        std::thread::sleep(Duration::from_secs(4));
        Box::new(src).stop_now();
        let counts = sink.stop().expect("loopback stops");
        let mut r = hound::WavReader::open(&path).expect("wav readable");
        let spec = r.spec();
        let samples: Vec<i16> = r.samples::<i16>().map(|s| s.unwrap()).collect();
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        println!(
            "LIVE loopback: {} Hz, {} ch, {:?}, {} read ({:.2} s), peak {peak}",
            spec.sample_rate,
            spec.channels,
            counts,
            samples.len(),
            samples.len() as f64 / spec.sample_rate as f64
        );
        let _ = std::fs::remove_file(&path);
        assert_eq!(spec.sample_rate, 16_000);
        assert_eq!(spec.channels, 1);
        assert!(samples.len() >= 16_000 * 3, "under 3 s of audio captured");
        assert!(counts.real > 0, "no packets: is anything playing?");
        assert!(
            peak > 200,
            "captured only silence (peak {peak}): is anything playing?"
        );
    }
}

/// Kōrero 1.58 (D1/D2): WASAPI loopback of one output device as a meeting
/// `Source`. `id` None = Windows' default output (console role), as before
/// 1.58. The poll loop only reads packets, downmixes into pooled buffers and
/// hands them to the side's Sink; it reports the device lost when a read
/// fails (AUDCLNT_E_DEVICE_INVALIDATED and friends), so the meeting falls
/// back to the default device instead of recording silence.
pub(crate) struct WasapiSource {
    name: String,
    id: String,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

/// Why opening failed, with the link handed back when it can be reused (so
/// the caller can try the cpal fallback with it).
pub(crate) struct OpenFailed(pub(crate) String, pub(crate) Option<SourceLink>);

type InitResult = Result<(String, String), (String, SourceLink)>;

impl WasapiSource {
    // Opened once per device change; the link travels back in the error so
    // the caller can reuse it, hence the large Err.
    #[allow(clippy::result_large_err)]
    pub(crate) fn open(id: Option<String>, link: SourceLink) -> Result<Self, OpenFailed> {
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let (init_tx, init_rx) = mpsc::channel::<InitResult>();
        let worker = std::thread::Builder::new()
            .name("meeting-wasapi-source".into())
            .spawn(move || loopback_worker(id, link, st, init_tx))
            .map_err(|e| OpenFailed(format!("Could not start the loopback thread: {e}"), None))?;
        match init_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok((name, id))) => Ok(Self {
                name,
                id,
                stop,
                worker: Some(worker),
            }),
            Ok(Err((e, link))) => {
                let _ = worker.join();
                Err(OpenFailed(e, Some(link)))
            }
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                Err(OpenFailed(
                    "WASAPI loopback did not initialise in time.".to_string(),
                    None,
                ))
            }
        }
    }

    #[cfg(test)]
    fn stop_now(self: Box<Self>) {
        crate::meeting_sink::Source::stop(self)
    }
}

impl Source for WasapiSource {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn id(&self) -> Option<String> {
        Some(self.id.clone())
    }
    /// Returns within ~200 ms: the loop waits with a timeout.
    fn stop(mut self: Box<Self>) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

impl Drop for WasapiSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn loopback_worker(
    id: Option<String>,
    mut link: SourceLink,
    stop: Arc<AtomicBool>,
    init_tx: mpsc::Sender<InitResult>,
) {
    macro_rules! fail_init {
        ($msg:expr) => {{
            let msg: String = $msg;
            let _ = init_tx.send(Err((msg, link)));
            return;
        }};
    }

    // Fresh worker thread: MTA init is safe here (never on a UI thread).
    if let Err(e) = initialize_mta().ok() {
        fail_init!(format!("COM init failed: {e}"));
    }
    let enumerator = match DeviceEnumerator::new() {
        Ok(e) => e,
        Err(e) => fail_init!(format!("Device enumerator: {e}")),
    };
    let device = match id.as_deref() {
        Some(id) => match enumerator.get_device(id) {
            Ok(d) => d,
            Err(e) => fail_init!(format!("That output device is not available: {e}")),
        },
        None => match enumerator.get_default_device(&Direction::Render) {
            Ok(d) => d,
            Err(e) => fail_init!(format!("No default output device: {e}")),
        },
    };
    let name = device
        .get_friendlyname()
        .unwrap_or_else(|_| "System audio".to_string());
    let dev_id = device.get_id().unwrap_or_default();
    let mut audio_client = match device.get_iaudioclient() {
        Ok(c) => c,
        Err(e) => fail_init!(format!("Audio client: {e}")),
    };
    let buffer_duration_hns = audio_client
        .get_device_period()
        .map(|(default, _min)| default)
        .unwrap_or(200_000); // 20 ms

    // Ask the engine for 16 kHz mono f32 directly: AUTOCONVERTPCM does the
    // downmix and resample. Fall back to float at the device's own
    // rate/channels (the Sink resamples) if that is refused.
    let mut rate = TARGET_RATE;
    let mut channels: usize = 1;
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns,
    };
    let desired = WaveFormat::new(32, 32, &SampleType::Float, rate, channels, None);
    if let Err(first_err) = audio_client.initialize_client(&desired, &Direction::Capture, &mode) {
        // A failed Initialize leaves the client unusable: take a fresh one.
        audio_client = match device.get_iaudioclient() {
            Ok(c) => c,
            Err(e) => fail_init!(format!("Audio client (retry): {e}")),
        };
        let mix = match audio_client.get_mixformat() {
            Ok(m) => m,
            Err(e) => fail_init!(format!(
                "Loopback init failed ({first_err}); mix format also failed: {e}"
            )),
        };
        rate = mix.get_samplespersec() as usize;
        channels = (mix.get_nchannels() as usize).max(1);
        let fallback = WaveFormat::new(32, 32, &SampleType::Float, rate, channels, None);
        if let Err(e) = audio_client.initialize_client(&fallback, &Direction::Capture, &mode) {
            fail_init!(format!(
                "WASAPI loopback init failed: {first_err}; fallback also failed: {e}"
            ));
        }
    }
    let h_event = match audio_client.set_get_eventhandle() {
        Ok(h) => h,
        Err(e) => fail_init!(format!("Event handle: {e}")),
    };
    let capture_client = match audio_client.get_audiocaptureclient() {
        Ok(c) => c,
        Err(e) => fail_init!(format!("Capture client: {e}")),
    };
    if let Err(e) = audio_client.start_stream() {
        fail_init!(format!("Failed to start loopback stream: {e}"));
    }
    let _ = init_tx.send(Ok((name, dev_id)));

    let bytes_per_frame = channels * 4; // interleaved f32
    let mut deque: VecDeque<u8> = VecDeque::with_capacity(64 * 1024);
    let reporter = link.reporter();
    loop {
        // Event-driven with a timeout poll: timeouts are normal during
        // silence (loopback sends no packets then) and cover the quirk where
        // loopback events don't fire.
        let _ = h_event.wait_for_event(200);
        if let Err(e) = capture_client.read_from_device_to_deque(&mut deque) {
            reporter.lost(e.to_string());
            break;
        }
        let frames = deque.len() / bytes_per_frame;
        if frames > 0 {
            let mut buf = link.buffer();
            for _ in 0..frames {
                let mut acc = 0.0f32;
                for _ in 0..channels {
                    let b = [
                        deque.pop_front().unwrap_or(0),
                        deque.pop_front().unwrap_or(0),
                        deque.pop_front().unwrap_or(0),
                        deque.pop_front().unwrap_or(0),
                    ];
                    acc += f32::from_le_bytes(b);
                }
                buf.push(acc / channels as f32);
            }
            link.send(rate as u32, buf);
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }
    }
    let _ = audio_client.stop_stream();
}
