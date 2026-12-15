//! Kōrero 1.54 (D-017, Proposed): local speech engines for audio briefs.
//!
//! Two engines behind one choice:
//! - **Kokoro-82M** (Apache-2.0), run here on the CPU through Kōrero's own `ort`
//!   (`=2.0.0-rc.12`, the one ONNX Runtime the app already ships). Its files are
//!   downloaded in the app from a pinned upstream commit and checked by size and
//!   SHA-256, like the speaker models (`diarise::ensure_model`).
//! - **The external Qwen3-TTS engine** (`meeting.rs`), unchanged, for those who
//!   have built it. Found only by `meeting::resolve_tts_engine`'s fixed list.
//!
//! Nothing here makes a network call except the user-started model download.
//! Rendering is fully on this computer.

pub mod phonemes;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use ndarray::{Array1, Array2};
use ort::{
    session::{builder::GraphOptimizationLevel, Session},
    value::TensorRef,
};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Emitter};

use crate::diarise::{ensure_model, model_ok, ModelFile};

pub const SAMPLE_RATE: u32 = 24_000;
const STYLE_DIM: usize = 256;
/// Each voice file is 510 style rows of 256 floats (one per token count).
const VOICE_ROWS: usize = 510;
/// Text longer than this is refused (about 50 minutes of speech).
pub const MAX_CHARS: usize = 40_000;

/// Upstream: huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX, commit
/// 1939ad2a8e416c0acfeecc08a694d14ef25f2231 (Apache-2.0). Before a release the
/// same bytes are to be re-hosted where Kōrero controls them (plan R3).
macro_rules! hf {
    ($($p:tt),+) => {
        concat!(
            "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/",
            "1939ad2a8e416c0acfeecc08a694d14ef25f2231/",
            $($p),+
        )
    };
}

const TOKENIZER: ModelFile = ModelFile {
    name: "tokenizer.json",
    url: hf!("tokenizer.json"),
    sha256: "77a02c8e164413299b4b4c403b14f8e0e1c1b727db4d46a09d6327b861060a34",
    bytes: 3_497,
};

/// One Kokoro model file in the catalogue.
pub(crate) struct VoiceModelDef {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub file: ModelFile,
}

/// Order is the order shown. Measured on legion-26's processor (28 Nov 2026, warm,
/// 8 threads, 83 s of speech): half precision 19.6 s, full 22.5 s, int8 58.6 s.
/// The quantised files are smaller but slower on ONNX Runtime's CPU path.
pub(crate) const MODELS: &[VoiceModelDef] = &[
    VoiceModelDef {
        id: "kokoro-half",
        name: "Kokoro (standard)",
        description: "Recommended. Natural speech, quick on any computer's processor.",
        file: ModelFile {
            name: "model_fp16.onnx",
            url: hf!("onnx/model_fp16.onnx"),
            sha256: "ba4527a874b42b21e35f468c10d326fdff3c7fc8cac1f85e9eb6c0dfc35c334a",
            bytes: 163_234_740,
        },
    },
    VoiceModelDef {
        id: "kokoro-full",
        name: "Kokoro (full precision)",
        description: "The original weights. Twice the download of standard; compare them by ear.",
        file: ModelFile {
            name: "model.onnx",
            url: hf!("onnx/model.onnx"),
            sha256: "8fbea51ea711f2af382e88c833d9e288c6dc82ce5e98421ea61c058ce21a34cb",
            bytes: 325_532_232,
        },
    },
    VoiceModelDef {
        id: "kokoro-small",
        name: "Kokoro (smallest download)",
        description: "The smallest download, but about three times slower to read aloud.",
        file: ModelFile {
            name: "model_quantized.onnx",
            url: hf!("onnx/model_quantized.onnx"),
            sha256: "fbae9257e1e05ffc727e951ef9b9c98418e6d79f1c9b6b13bd59f5c9028a1478",
            bytes: 92_361_116,
        },
    },
];

/// One Kokoro voice (style file). `british` picks the British or American phonemiser.
pub(crate) struct VoiceDef {
    pub id: &'static str,
    pub label: &'static str,
    pub british: bool,
    pub file: ModelFile,
}

macro_rules! voice {
    ($id:tt, $label:literal, $british:expr, $sha:literal) => {
        VoiceDef {
            id: $id,
            label: $label,
            british: $british,
            file: ModelFile {
                name: concat!("voice-", $id, ".bin"),
                url: hf!("voices/", $id, ".bin"),
                sha256: $sha,
                bytes: 522_240,
            },
        }
    };
}

/// English voices offered (the British ones first; the default is the first).
pub(crate) const VOICES: &[VoiceDef] = &[
    voice!("bf_emma", "Emma (British, female)", true, "669fe0647f9dd04fcab92f1439a40eeb4c8b4ab1f82e4996fe3d918ce4a63b73"),
    voice!("bf_isabella", "Isabella (British, female)", true, "3754352c4aaa46d17f27654ab7518d65b62ad6163a0f55a5f4330c2da2c4e94f"),
    voice!("bf_alice", "Alice (British, female)", true, "08afa6ba24da61ea5e8efa139e5aadc938d83f0a6da5a900adaf763ac1da5573"),
    voice!("bf_lily", "Lily (British, female)", true, "5e0ee32ebe64a467124976b14e69590746f1c4ce41a12b587a50c862edfea335"),
    voice!("bm_george", "George (British, male)", true, "c4b235a4c1f2cd3b939fed08b899ce9385638b763f7b73a59616c4fc9bd6c9bc"),
    voice!("bm_lewis", "Lewis (British, male)", true, "b8f671cef828c30e66fdf0b0756a76bba58f6bb3398cbbf27058642acbcedb97"),
    voice!("bm_daniel", "Daniel (British, male)", true, "6b3194bbceffb746733cbc22c8f593dd44e401a71d53895a2dca891bc595a1e8"),
    voice!("bm_fable", "Fable (British, male)", true, "f889083196807b4adb15e9204252165f503b8d33d3982e681c52443c49d798f1"),
    voice!("af_heart", "Heart (American, female)", false, "d583ccff3cdca2f7fae535cb998ac07e9fcb90f09737b9a41fa2734ec44a8f0b"),
    voice!("af_bella", "Bella (American, female)", false, "f69d836209b78eb8c66e75e3cda491e26ea838a3674257e9d4e5703cbaf55c8b"),
    voice!("am_michael", "Michael (American, male)", false, "1d1f21dd8da39c30705cd4c75d039d265e9bc4a2a93ed09bc9e1b1225eb95ba1"),
    voice!("am_fenrir", "Fenrir (American, male)", false, "c27989f741f7ee34d273a39d8a595cc0837d35f5ced9a29b7cc162614616df43"),
];

pub(crate) fn model_def(id: &str) -> Option<&'static VoiceModelDef> {
    MODELS.iter().find(|m| m.id == id)
}

pub(crate) fn voice_def(id: &str) -> Option<&'static VoiceDef> {
    VOICES.iter().find(|v| v.id == id)
}

fn e<X: std::fmt::Display>(x: X) -> String {
    x.to_string()
}

/// `<models>\tts\kokoro-v1.0`, beside the speech models.
pub(crate) fn kokoro_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let models = crate::portable::models_dir(app).map_err(e)?;
    Ok(models.join("tts").join("kokoro-v1.0"))
}

/// A model is usable when its file, the tokenizer and every voice are present and
/// verified. (Hashing ~100-300 MB takes a moment; status calls cache it below.)
fn model_files(def: &VoiceModelDef) -> Vec<&ModelFile> {
    let mut v: Vec<&ModelFile> = vec![&TOKENIZER, &def.file];
    v.extend(VOICES.iter().map(|x| &x.file));
    v
}

/// Size-only presence check, used for the status shown on screen. The full hash
/// check runs on download and before every load.
fn present(dir: &Path, f: &ModelFile) -> bool {
    dir.join(f.name).metadata().map(|m| m.len() == f.bytes).unwrap_or(false)
}

fn model_present(dir: &Path, def: &VoiceModelDef) -> bool {
    model_files(def).iter().all(|f| present(dir, f))
}

// ---------------------------------------------------------------------------
// Which engine renders.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Engine {
    Kokoro,
    External,
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct VoiceModelStatus {
    pub id: String,
    pub name: String,
    pub description: String,
    pub size_mb: u32,
    pub downloaded: bool,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct VoiceOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct TtsStatus {
    /// The engine Render will use now: "kokoro", "external" or "none".
    pub engine: String,
    /// What the user asked for: "auto", "kokoro" or "external".
    pub preference: String,
    /// True when Render can run. When false, `reason` says why, in plain words.
    pub ready: bool,
    pub reason: Option<String>,
    pub models: Vec<VoiceModelStatus>,
    pub voices: Vec<VoiceOption>,
    pub voice: String,
    pub external_ready: bool,
    pub external_path: Option<String>,
    pub external_reason: Option<String>,
}

/// `ffmpeg` on PATH: the external engine needs it to write its MP3.
pub(crate) fn ffmpeg_on_path() -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    std::env::split_paths(&path).any(|d| d.join("ffmpeg.exe").is_file() || d.join("ffmpeg").is_file())
}

pub(crate) fn status(app: &AppHandle) -> TtsStatus {
    let s = crate::settings::get_settings(app);
    let dir = kokoro_dir(app).ok();
    let downloaded: Vec<&VoiceModelDef> = MODELS
        .iter()
        .filter(|m| dir.as_deref().map(|d| model_present(d, m)).unwrap_or(false))
        .collect();
    // The model in use: the chosen one if it is downloaded, else the first downloaded.
    let active_model = s
        .tts_voice_model
        .as_deref()
        .and_then(model_def)
        .filter(|m| downloaded.iter().any(|d| d.id == m.id))
        .or_else(|| downloaded.first().copied());
    let (ext_path, ext_reason) = match crate::meeting::tts_engine_dir_for(s.tts_engine_dir.as_deref()) {
        Ok(p) if ffmpeg_on_path() => (Some(p.to_string_lossy().to_string()), None),
        Ok(p) => (
            Some(p.to_string_lossy().to_string()),
            Some("The external engine needs ffmpeg on this computer's PATH to write its audio.".to_string()),
        ),
        Err(msg) => (None, Some(msg)),
    };
    let external_ready = ext_reason.is_none();
    let preference = match s.tts_engine.as_deref() {
        Some("kokoro") => "kokoro",
        Some("external") => "external",
        _ => "auto",
    };
    let engine = match preference {
        "kokoro" if active_model.is_some() => Engine::Kokoro,
        "external" if external_ready => Engine::External,
        "auto" if active_model.is_some() => Engine::Kokoro,
        "auto" if external_ready => Engine::External,
        _ => Engine::None,
    };
    let reason = match (engine, preference) {
        (Engine::None, "external") => Some(format!(
            "The external voice engine is chosen but not usable: {}",
            ext_reason.clone().unwrap_or_default()
        )),
        (Engine::None, _) => Some(
            "No voice is set up yet. Download a voice model on the Speech models page, under Text-to-speech."
                .to_string(),
        ),
        _ => None,
    };
    let voice = s
        .tts_voice
        .as_deref()
        .and_then(voice_def)
        .unwrap_or(&VOICES[0])
        .id
        .to_string();
    TtsStatus {
        engine: match engine {
            Engine::Kokoro => "kokoro",
            Engine::External => "external",
            Engine::None => "none",
        }
        .to_string(),
        preference: preference.to_string(),
        ready: engine != Engine::None,
        reason,
        models: MODELS
            .iter()
            .map(|m| VoiceModelStatus {
                id: m.id.to_string(),
                name: m.name.to_string(),
                description: m.description.to_string(),
                size_mb: (model_files(m).iter().map(|f| f.bytes).sum::<u64>() / 1_000_000) as u32,
                downloaded: downloaded.iter().any(|d| d.id == m.id),
                active: engine == Engine::Kokoro && active_model.map(|a| a.id) == Some(m.id),
            })
            .collect(),
        voices: VOICES.iter().map(|v| VoiceOption { id: v.id.to_string(), label: v.label.to_string() }).collect(),
        voice,
        external_ready,
        external_path: ext_path,
        external_reason: ext_reason,
    }
}

pub(crate) fn active_engine(app: &AppHandle) -> Engine {
    match status(app).engine.as_str() {
        "kokoro" => Engine::Kokoro,
        "external" => Engine::External,
        _ => Engine::None,
    }
}

// ---------------------------------------------------------------------------
// The Kokoro engine.

pub(crate) struct Kokoro {
    model_id: &'static str,
    session: Session,
    vocab: HashMap<char, i64>,
    input_names: [String; 3],
    styles: HashMap<&'static str, Vec<f32>>,
    dir: PathBuf,
}

/// One loaded engine, kept between renders so a preview or second brief starts at once.
static LOADED: Mutex<Option<Kokoro>> = Mutex::new(None);

/// Threads for speech: most of the machine (a brief is something the user is waiting
/// for), leaving two for dictation and the window; at most eight.
fn tts_threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get().saturating_sub(2).clamp(1, 8)).unwrap_or(4)
}

fn read_vocab(path: &Path) -> Result<HashMap<char, i64>, String> {
    let raw = std::fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let v: serde_json::Value = serde_json::from_str(&raw).map_err(e)?;
    let map = v
        .pointer("/model/vocab")
        .and_then(|m| m.as_object())
        .ok_or("tokenizer.json has no model.vocab")?;
    let mut out = HashMap::new();
    for (k, id) in map {
        let mut cs = k.chars();
        if let (Some(c), None, Some(id)) = (cs.next(), cs.next(), id.as_i64()) {
            out.insert(c, id);
        }
    }
    if out.len() < 100 {
        return Err(format!("tokenizer.json vocabulary looks wrong ({} symbols)", out.len()));
    }
    Ok(out)
}

/// Pick the session's input names by role, whatever the export calls them.
fn input_roles(session: &Session) -> Result<[String; 3], String> {
    let names: Vec<String> = session.inputs().iter().map(|i| i.name().to_string()).collect();
    let find = |keys: &[&str]| {
        names
            .iter()
            .find(|n| keys.iter().any(|k| n.to_lowercase().contains(k)))
            .cloned()
    };
    match (find(&["input_ids", "tokens"]), find(&["style", "ref_s"]), find(&["speed"])) {
        (Some(a), Some(b), Some(c)) => Ok([a, b, c]),
        _ => Err(format!("unexpected Kokoro model inputs: {names:?}")),
    }
}

impl Kokoro {
    fn load(dir: &Path, def: &'static VoiceModelDef) -> Result<Self, String> {
        for f in [&TOKENIZER, &def.file] {
            if !model_ok(&dir.join(f.name), f) {
                return Err(format!("{} is missing or damaged; download the voice model again.", f.name));
            }
        }
        let vocab = read_vocab(&dir.join(TOKENIZER.name))?;
        let session = Session::builder()
            .map_err(e)?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(e)?
            .with_intra_threads(tts_threads())
            .map_err(e)?
            .commit_from_file(dir.join(def.file.name))
            .map_err(|err| format!("Could not load the voice model: {err}"))?;
        let input_names = input_roles(&session)?;
        Ok(Self { model_id: def.id, session, vocab, input_names, styles: HashMap::new(), dir: dir.to_path_buf() })
    }

    fn style(&mut self, v: &'static VoiceDef) -> Result<&Vec<f32>, String> {
        if !self.styles.contains_key(v.id) {
            let path = self.dir.join(v.file.name);
            if !model_ok(&path, &v.file) {
                return Err(format!("The voice {} is missing or damaged; download the voice model again.", v.label));
            }
            let bytes = std::fs::read(&path).map_err(|err| format!("{}: {err}", path.display()))?;
            let (quads, _) = bytes.as_chunks::<4>();
            let floats: Vec<f32> = quads.iter().map(|b| f32::from_le_bytes(*b)).collect();
            if floats.len() != VOICE_ROWS * STYLE_DIM {
                return Err(format!("voice file {} has {} values", v.id, floats.len()));
            }
            self.styles.insert(v.id, floats);
        }
        Ok(&self.styles[v.id])
    }

    pub(crate) fn tokens(&self, phonemes: &str) -> Vec<i64> {
        phonemes.chars().filter_map(|c| self.vocab.get(&c).copied()).collect()
    }

    /// One chunk of phonemes to 24 kHz samples.
    fn speak_chunk(&mut self, phonemes: &str, voice: &'static VoiceDef, speed: f32) -> Result<Vec<f32>, String> {
        let mut ids = self.tokens(phonemes);
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        ids.truncate(phonemes::MAX_TOKENS);
        let n = ids.len();
        let row = n.min(VOICE_ROWS - 1);
        let style = self.style(voice)?[row * STYLE_DIM..(row + 1) * STYLE_DIM].to_vec();
        let mut padded = Vec::with_capacity(n + 2);
        padded.push(0i64);
        padded.extend(ids);
        padded.push(0i64);
        let ids_arr = Array2::from_shape_vec((1, n + 2), padded).map_err(e)?;
        let style_arr = Array2::from_shape_vec((1, STYLE_DIM), style).map_err(e)?;
        let speed_arr = Array1::from_vec(vec![speed]);
        let [a, b, c] = self.input_names.clone();
        let outs = self
            .session
            .run(ort::inputs![
                a => TensorRef::from_array_view(ids_arr.view()).map_err(e)?,
                b => TensorRef::from_array_view(style_arr.view()).map_err(e)?,
                c => TensorRef::from_array_view(speed_arr.view()).map_err(e)?,
            ])
            .map_err(|err| format!("The voice model failed: {err}"))?;
        let (_, data) = outs[0].try_extract_tensor::<f32>().map_err(e)?;
        Ok(data.iter().map(|x| if x.is_finite() { *x } else { 0.0 }).collect())
    }
}

/// Timings of one render, logged and returned for the comparison test.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RenderReport {
    pub path: String,
    pub model: String,
    pub voice: String,
    pub chars: u32,
    pub chunks: u32,
    pub load_ms: u32,
    /// Turning the text into sounds (the phonemiser), all sentences.
    pub phonemes_ms: u32,
    pub first_audio_ms: u32,
    pub total_ms: u32,
    pub audio_ms: u32,
}

/// Render `text` with Kokoro into a 16-bit WAV at `out`. Blocking; run off the UI thread.
pub(crate) fn render_kokoro_blocking(
    dir: &Path,
    model: &'static VoiceModelDef,
    voice: &'static VoiceDef,
    text: &str,
    speed: f32,
    out: &Path,
    mut progress: impl FnMut(u32, u32),
) -> Result<RenderReport, String> {
    let started = Instant::now();
    let text = text.trim();
    if text.is_empty() {
        return Err("Nothing to read aloud.".to_string());
    }
    if text.chars().count() > MAX_CHARS {
        return Err(format!("This text is longer than {MAX_CHARS} characters; split it into parts."));
    }
    let mut guard = LOADED.lock().map_err(|_| "voice engine lock poisoned".to_string())?;
    if guard.as_ref().map(|k| k.model_id != model.id || k.dir != dir).unwrap_or(true) {
        *guard = None; // free the previous model before loading another
        *guard = Some(Kokoro::load(dir, model)?);
    }
    let engine = guard.as_mut().expect("loaded above");
    let load_ms = started.elapsed().as_millis() as u32;

    let ph_started = Instant::now();
    let sentences = phonemes::sentences(text);
    let mut ps = Vec::with_capacity(sentences.len());
    for s in &sentences {
        let p = phonemes::phonemize(s, voice.british)?;
        if !p.is_empty() {
            ps.push(p);
        }
    }
    let phonemes_ms = ph_started.elapsed().as_millis() as u32;
    let count = |s: &str| engine.tokens(s).len();
    let chunks = phonemes::pack(&ps, phonemes::CHUNK_TOKENS, &count);
    if chunks.is_empty() {
        return Err("Kōrero could not find any words it can say in this text.".to_string());
    }
    let gap = vec![0f32; (SAMPLE_RATE as usize) * 12 / 100]; // 120 ms between chunks
    let speed = speed.clamp(0.5, 2.0);

    let spec = hound::WavSpec { channels: 1, sample_rate: SAMPLE_RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let partial = out.with_extension("wav.partial");
    let mut writer = hound::WavWriter::create(&partial, spec).map_err(|err| format!("{}: {err}", partial.display()))?;
    let (mut first_audio_ms, mut samples) = (0u32, 0u64);
    let total = chunks.len() as u32;
    let result = (|| -> Result<(), String> {
        for (i, chunk) in chunks.iter().enumerate() {
            let audio = engine.speak_chunk(chunk, voice, speed)?;
            if i == 0 {
                first_audio_ms = started.elapsed().as_millis() as u32;
            }
            let tail: &[f32] = if i + 1 < chunks.len() { &gap } else { &[] };
            for s in audio.iter().chain(tail.iter()) {
                writer.write_sample((s.clamp(-1.0, 1.0) * 32_767.0) as i16).map_err(e)?;
                samples += 1;
            }
            progress(i as u32 + 1, total);
        }
        Ok(())
    })();
    let finished = writer.finalize().map_err(e);
    if let Err(err) = result.and(finished) {
        let _ = std::fs::remove_file(&partial);
        return Err(err);
    }
    std::fs::rename(&partial, out).map_err(|err| format!("{}: {err}", out.display()))?;
    let report = RenderReport {
        path: out.to_string_lossy().to_string(),
        model: model.id.to_string(),
        voice: voice.id.to_string(),
        chars: text.chars().count() as u32,
        chunks: total,
        load_ms,
        phonemes_ms,
        first_audio_ms,
        total_ms: started.elapsed().as_millis() as u32,
        audio_ms: (samples * 1000 / SAMPLE_RATE as u64) as u32,
    };
    log::info!(
        "tts: kokoro {} {} rendered {} chars in {} chunks: load {} ms, phonemes {} ms, first audio {} ms, total {} ms, audio {} ms",
        report.model, report.voice, report.chars, report.chunks, report.load_ms, report.phonemes_ms, report.first_audio_ms, report.total_ms, report.audio_ms
    );
    Ok(report)
}

// ---------------------------------------------------------------------------
// Commands.

#[derive(Clone, Serialize, Type)]
struct DownloadProgress {
    model_id: String,
    done: u64,
    total: u64,
}

static DOWNLOADING: Mutex<Option<String>> = Mutex::new(None);

/// What the Models page and the Render buttons need to know.
#[tauri::command]
#[specta::specta]
pub fn tts_status(app: AppHandle) -> TtsStatus {
    status(&app)
}

/// Choose the engine ("auto", "kokoro", "external"), the Kokoro model and its voice.
/// Each argument left out keeps its current value.
#[tauri::command]
#[specta::specta]
pub fn tts_set_choice(
    caller: tauri::Window,
    app: AppHandle,
    engine: Option<String>,
    model_id: Option<String>,
    voice: Option<String>,
) -> Result<TtsStatus, String> {
    crate::commands::require_main_window(&caller)?;
    let mut s = crate::settings::get_settings(&app);
    if let Some(en) = engine {
        s.tts_engine = match en.as_str() {
            "auto" => None,
            "kokoro" | "external" => Some(en),
            _ => return Err(format!("Unknown voice engine: {en}")),
        };
    }
    if let Some(m) = model_id {
        if model_def(&m).is_none() {
            return Err(format!("Unknown voice model: {m}"));
        }
        s.tts_voice_model = Some(m);
    }
    if let Some(v) = voice {
        if voice_def(&v).is_none() {
            return Err(format!("Unknown voice: {v}"));
        }
        s.tts_voice = Some(v);
    }
    crate::settings::write_settings(&app, s);
    Ok(status(&app))
}

/// Download a Kokoro model with its tokenizer and voices, each checked by size and
/// SHA-256 against the pinned upstream commit. Emits `tts-download-progress`.
#[tauri::command]
#[specta::specta]
pub async fn tts_download_model(
    caller: tauri::Window,
    app: AppHandle,
    model_id: String,
) -> Result<TtsStatus, String> {
    crate::commands::require_main_window(&caller)?;
    let def = model_def(&model_id).ok_or_else(|| format!("Unknown voice model: {model_id}"))?;
    {
        let mut busy = DOWNLOADING.lock().map_err(|_| "download lock poisoned".to_string())?;
        if let Some(other) = busy.as_ref() {
            return Err(format!("A voice model is already downloading ({other})."));
        }
        *busy = Some(model_id.clone());
    }
    let result = async {
        let dir = kokoro_dir(&app)?;
        let files = model_files(def);
        let total: u64 = files.iter().map(|f| f.bytes).sum();
        let mut before = 0u64;
        for f in files {
            let a = app.clone();
            let id = model_id.clone();
            let base = before;
            ensure_model(&dir, f, move |d, _| {
                let _ = a.emit("tts-download-progress", DownloadProgress { model_id: id.clone(), done: base + d, total });
            })
            .await?;
            before += f.bytes;
        }
        let _ = app.emit("tts-download-progress", DownloadProgress { model_id: model_id.clone(), done: total, total });
        log::info!("tts: downloaded and verified {model_id} ({} MB)", total / 1_000_000);
        Ok::<(), String>(())
    }
    .await;
    if let Ok(mut busy) = DOWNLOADING.lock() {
        *busy = None;
    }
    result?;
    // The first model downloaded becomes the one in use.
    let mut s = crate::settings::get_settings(&app);
    let dir = kokoro_dir(&app)?;
    let chosen_ok = s
        .tts_voice_model
        .as_deref()
        .and_then(model_def)
        .map(|m| model_present(&dir, m))
        .unwrap_or(false);
    if !chosen_ok {
        s.tts_voice_model = Some(model_id);
        crate::settings::write_settings(&app, s);
    }
    Ok(status(&app))
}

fn download_in_progress() -> bool {
    DOWNLOADING.lock().map(|b| b.is_some()).unwrap_or(true)
}

/// Delete a Kokoro model file. The shared tokenizer and voices go when no model is left.
#[tauri::command]
#[specta::specta]
pub fn tts_delete_model(
    caller: tauri::Window,
    app: AppHandle,
    model_id: String,
) -> Result<TtsStatus, String> {
    crate::commands::require_main_window(&caller)?;
    let def = model_def(&model_id).ok_or_else(|| format!("Unknown voice model: {model_id}"))?;
    // Code review of PR #34: any download, not only this model's. The tokenizer and voices are
    // shared, and a model still downloading is only a .partial, so deleting the last finished
    // model would remove files the running download had already fetched.
    if download_in_progress() {
        return Err("Wait for the voice model download to finish first.".to_string());
    }
    if let Ok(mut l) = LOADED.lock() {
        if l.as_ref().map(|k| k.model_id == def.id).unwrap_or(false) {
            *l = None;
        }
    }
    let dir = kokoro_dir(&app)?;
    let _ = std::fs::remove_file(dir.join(def.file.name));
    if !MODELS.iter().any(|m| m.id != def.id && present(&dir, &m.file)) {
        for f in std::iter::once(&TOKENIZER).chain(VOICES.iter().map(|v| &v.file)) {
            let _ = std::fs::remove_file(dir.join(f.name));
        }
    }
    log::info!("tts: deleted {model_id}");
    Ok(status(&app))
}

/// Render `text` (or a sample sentence) with the chosen Kokoro model and voice, for
/// the Preview button. Returns the WAV path in the meetings folder.
#[tauri::command]
#[specta::specta]
pub async fn tts_preview(
    caller: tauri::Window,
    app: AppHandle,
    voice: Option<String>,
    text: Option<String>,
) -> Result<RenderReport, String> {
    crate::commands::require_main_window(&caller)?;
    let text = text.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| {
        "Kia ora. Here is your audio brief. Harbour Rescue Trust confirmed the budget of four point two million dollars, and the next meeting is on Thursday the fourth of December.".to_string()
    });
    render_native(&app, &text, voice.as_deref(), None, "audio-brief-preview").await
}

/// The native render for an audio brief or a preview.
pub(crate) async fn render_native(
    app: &AppHandle,
    text: &str,
    voice: Option<&str>,
    tempo: Option<f64>,
    prefix: &str,
) -> Result<RenderReport, String> {
    let st = status(app);
    let model_id = st
        .models
        .iter()
        .find(|m| m.active)
        .map(|m| m.id.clone())
        .ok_or_else(|| st.reason.clone().unwrap_or_else(|| "No voice model is downloaded.".to_string()))?;
    let model = model_def(&model_id).ok_or("unknown model")?;
    let voice = voice.and_then(voice_def).or_else(|| voice_def(&st.voice)).unwrap_or(&VOICES[0]);
    let dir = kokoro_dir(app)?;
    let out_dir = crate::meeting::meetings_dir(app)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let out = out_dir.join(format!("{prefix}-{stamp}.wav"));
    let speed = tempo.filter(|t| *t > 0.0).unwrap_or(1.0) as f32;
    let text = text.to_string();
    let a = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        render_kokoro_blocking(&dir, model, voice, &text, speed, &out, |done, total| {
            let _ = a.emit("tts-render-progress", (done, total));
        })
    })
    .await
    .map_err(|err| format!("The voice task failed: {err}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_is_pinned_and_unique() {
        let mut names = std::collections::HashSet::new();
        for m in MODELS {
            for f in model_files(m) {
                assert!(f.url.contains("/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231/"), "{}", f.url);
                assert_eq!(f.sha256.len(), 64, "{}", f.name);
                assert!(f.bytes > 0);
            }
            assert!(names.insert(m.file.name));
        }
        for v in VOICES {
            assert!(v.file.url.ends_with(&format!("voices/{}.bin", v.id)), "{}", v.file.url);
            assert!(names.insert(v.file.name), "duplicate {}", v.file.name);
        }
        assert!(VOICES[0].british, "the default voice is British");
    }

    #[test]
    fn no_network_code_in_the_renderer() {
        // D-017 guard: the only network step is the download, through diarise::ensure_model.
        for (name, src) in [("mod.rs", include_str!("mod.rs")), ("phonemes.rs", include_str!("phonemes.rs"))] {
            for bad in ["reqwest", "TcpStream", "http::"] {
                let hits = src.lines().filter(|l| l.contains(bad) && !l.contains("D-017 guard") && !l.contains("for bad in")).count();
                assert_eq!(hits, 0, "{name} mentions {bad}");
            }
        }
    }

    /// Manual: renders the comparison scripts with every downloaded model and the
    /// listed voices. `KORERO_TTS_DIR_KOKORO=<dir> KORERO_TTS_OUT=<dir>`
    /// `cargo test --release --lib tts::tests::bakeoff -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bakeoff() {
        let dir = PathBuf::from(std::env::var("KORERO_TTS_DIR_KOKORO").expect("KORERO_TTS_DIR_KOKORO"));
        let out = PathBuf::from(std::env::var("KORERO_TTS_OUT").expect("KORERO_TTS_OUT"));
        let voices: Vec<String> = std::env::var("KORERO_TTS_VOICES")
            .unwrap_or_else(|_| "bf_emma,bm_george".into())
            .split(',')
            .map(String::from)
            .collect();
        let mut lines = Vec::new();
        for script in std::fs::read_dir(&out).unwrap().flatten() {
            let p = script.path();
            if p.extension().and_then(|x| x.to_str()) != Some("txt") {
                continue;
            }
            let text = std::fs::read_to_string(&p).unwrap();
            let stem = p.file_stem().unwrap().to_string_lossy().to_string();
            let only = std::env::var("KORERO_TTS_MODELS").unwrap_or_default();
            for m in MODELS.iter().filter(|m| model_present(&dir, m) && (only.is_empty() || only.split(',').any(|o| o == m.id))) {
                for v in voices.iter().filter_map(|v| voice_def(v)) {
                    let runs = std::env::var("KORERO_TTS_RUNS").ok().and_then(|r| r.parse().ok()).unwrap_or(2);
                    for run in 0..runs {
                        let wav = out.join(format!("{stem}__{}__{}__run{run}.wav", m.id, v.id));
                        let r = render_kokoro_blocking(&dir, m, v, &text, 1.0, &wav, |_, _| {}).unwrap();
                        let line = format!(
                            "{stem}\t{}\t{}\t{run}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                            m.id, v.id, r.chars, r.chunks, r.load_ms, r.phonemes_ms, r.first_audio_ms, r.total_ms, r.audio_ms
                        );
                        println!("{line}");
                        lines.push(line);
                    }
                }
            }
        }
        let header = "script\tmodel\tvoice\trun\tchars\tchunks\tload_ms\tphonemes_ms\tfirst_audio_ms\ttotal_ms\taudio_ms";
        std::fs::write(out.join("timings.tsv"), format!("{header}\n{}\n", lines.join("\n"))).unwrap();
    }
}
