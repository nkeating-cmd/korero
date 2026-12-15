//! Kōrero 1.57: Cohere Transcribe 2 (2B and Nano) on ONNX Runtime.
//!
//! transcribe-rs 0.3.11 knows the first Cohere Transcribe (03-2026), whose decoder
//! has a fixed 8 x 8 x 128 self-attention cache. Transcribe 2's decoder uses grouped
//! query attention (8 query heads, 4 key/value heads) and Nano has fewer layers, so
//! this engine reads the dimensions from the model's own `meta.json` instead.
//!
//! The graphs are Kōrero's own export of the official weights
//! (`CohereLabs/cohere-transcribe-2.0` and `-nano`, Apache 2.0), made with
//! `scripts/cohere2/export_onnx.py`:
//!
//! - `encoder.onnx`: `audio` f32 `[1, samples]` at 16 kHz → `cross_k`, `cross_v`
//!   `[layers, 1, heads, frames, head_dim]`. The feature extractor is inside the graph.
//! - `decoder.onnx`: `input_ids` i64 `[1, n]`, `past_k`, `past_v`
//!   `[layers, 1, kv_heads, past, head_dim]`, `cross_k`, `cross_v` → `logits` `[1, vocab]`
//!   for the last position, `present_k`, `present_v`.
//!
//! Audio longer than one chunk (35 s) is split at the quietest 100 ms in the last
//! 5 s before each boundary, as Cohere's own processor does, and the texts joined.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use ndarray::{Array2, ArrayD, IxDyn};
use ort::session::{builder::GraphOptimizationLevel, Session, SessionInputValue};
use ort::value::DynValue;
use serde::Deserialize;
use transcribe_rs::decode::{load_vocab, parse_byte_token, GreedyDecoder};
use transcribe_rs::{
    ModelCapabilities, SpeechModel, TranscribeError, TranscribeOptions, TranscriptionResult,
};

const SAMPLE_RATE: usize = 16_000;
/// Cohere's processor searches 1600-sample (100 ms) windows for the quietest cut.
const ENERGY_WINDOW: usize = 1_600;
const DEFAULT_MAX_NEW_TOKENS: usize = 512;

const CAPABILITIES: ModelCapabilities = ModelCapabilities {
    name: "Cohere Transcribe 2",
    engine_id: "cohere2",
    sample_rate: SAMPLE_RATE as u32,
    languages: &[
        "ar", "de", "el", "en", "es", "fr", "it", "ja", "ko", "nl", "pl", "pt", "vi", "zh",
    ],
    supports_timestamps: false,
    supports_translation: false,
    supports_streaming: false,
};

/// `meta.json`, written by the export script next to the graphs.
#[derive(Debug, Clone, Deserialize)]
pub struct Cohere2Meta {
    pub layers: usize,
    pub kv_heads: usize,
    pub head_dim: usize,
    pub eos_id: i64,
    pub max_positions: usize,
    pub prompt_template: Vec<String>,
    pub languages: Vec<String>,
    #[serde(default = "default_chunk_s")]
    pub max_chunk_s: f32,
    #[serde(default = "default_search_s")]
    pub boundary_search_s: f32,
}

fn default_chunk_s() -> f32 {
    35.0
}
fn default_search_s() -> f32 {
    5.0
}

/// Cohere's "clean" transcript mode drops fillers and false starts ("um", "I I think"),
/// which is what a dictation wants; "verbatim" keeps them.
const TRANSCRIPT_MODE: &str = "clean";

pub struct Cohere2Model {
    encoder: Session,
    decoder: Session,
    meta: Cohere2Meta,
    vocab: Vec<String>,
    token_to_id: HashMap<String, i64>,
}

/// Transcribe 2 always runs on the CPU. On DirectML its decoder, whose cache
/// grows by one token per step, ran 4 to 8 times slower than on the CPU
/// (Legion, RTX 4080, December 2026), so the app's accelerator setting,
/// which suits Parakeet, is not applied here.
fn cpu_session(path: &Path) -> Result<Session, ort::Error> {
    Session::builder()?
        .with_optimization_level(GraphOptimizationLevel::Level3)?
        .commit_from_file(path)
}

impl Cohere2Model {
    pub fn load(model_dir: &Path) -> Result<Self, TranscribeError> {
        let need = |name: &str| {
            let p = model_dir.join(name);
            if p.exists() {
                Ok(p)
            } else {
                Err(TranscribeError::ModelNotFound(p))
            }
        };
        let encoder_path = need("encoder.onnx")?;
        let decoder_path = need("decoder.onnx")?;
        let vocab_path = need("tokens.txt")?;
        let meta_path = need("meta.json")?;

        let meta: Cohere2Meta = serde_json::from_str(&std::fs::read_to_string(&meta_path)?)
            .map_err(|e| TranscribeError::Config(format!("meta.json: {e}")))?;

        log::info!(
            "Loading Cohere Transcribe 2 encoder from {:?}...",
            encoder_path
        );
        let encoder = cpu_session(&encoder_path)?;
        log::info!(
            "Loading Cohere Transcribe 2 decoder from {:?}...",
            decoder_path
        );
        let decoder = cpu_session(&decoder_path)?;

        // tokens.txt stores the raw pieces ("▁word"); load_vocab turns ▁ into a space,
        // so the lookup table is keyed on what load_vocab returns.
        let (vocab, _) = load_vocab(&vocab_path)?;
        let token_to_id = vocab
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.is_empty())
            .map(|(i, t)| (t.clone(), i as i64))
            .collect();

        Ok(Self {
            encoder,
            decoder,
            meta,
            vocab,
            token_to_id,
        })
    }

    /// The decoder prompt. An unknown or missing language asks the model to detect it.
    fn prompt_ids(&self, language: Option<&str>) -> Result<Vec<i64>, TranscribeError> {
        let lang = match language {
            Some("zh-Hans") | Some("zh-Hant") => Some("zh"),
            Some(l) => Some(l.split(['-', '_']).next().unwrap_or(l)),
            None => None,
        };
        let lang = lang
            .filter(|l| self.meta.languages.iter().any(|k| k == l))
            .unwrap_or("unklang");
        self.meta
            .prompt_template
            .iter()
            .map(|t| {
                let token = t
                    .replace("{transcript_mode}", TRANSCRIPT_MODE)
                    .replace("{language}", lang)
                    .replace('\u{2581}', " ");
                self.token_to_id.get(&token).copied().ok_or_else(|| {
                    TranscribeError::Config(format!("prompt token {t:?} not in tokens.txt"))
                })
            })
            .collect()
    }

    fn transcribe_chunk(
        &mut self,
        samples: &[f32],
        prompt: &[i64],
    ) -> Result<String, TranscribeError> {
        // The front end needs at least one STFT frame and a variance over >1 frame.
        if samples.len() < 2 * 160 + 1 {
            return Ok(String::new());
        }
        let audio = Array2::from_shape_vec((1, samples.len()), samples.to_vec())?.into_dyn();
        let (cross_k, cross_v) = {
            let mut out = self.encoder.run(vec![(
                Cow::Borrowed("audio"),
                SessionInputValue::from(ort::value::Value::from_array(audio)?.into_dyn()),
            )])?;
            (take(&mut out, "cross_k")?, take(&mut out, "cross_v")?)
        };

        let m = &self.meta;
        let empty = || -> Result<DynValue, TranscribeError> {
            Ok(ort::value::Value::from_array(ArrayD::<f32>::zeros(IxDyn(&[
                m.layers, 1, m.kv_heads, 0, m.head_dim,
            ])))?
            .into_dyn())
        };
        let mut past_k = empty()?;
        let mut past_v = empty()?;
        let budget = DEFAULT_MAX_NEW_TOKENS.min(m.max_positions.saturating_sub(prompt.len()));
        let mut greedy = GreedyDecoder::new(m.eos_id);
        let mut feed = prompt.to_vec();
        let mut generated = Vec::new();

        for _ in 0..budget {
            let ids = Array2::from_shape_vec((1, feed.len()), feed.clone())?.into_dyn();
            let inputs: Vec<(Cow<str>, SessionInputValue)> = vec![
                (
                    Cow::Borrowed("input_ids"),
                    SessionInputValue::from(ort::value::Value::from_array(ids)?),
                ),
                (Cow::Borrowed("past_k"), SessionInputValue::from(past_k)),
                (Cow::Borrowed("past_v"), SessionInputValue::from(past_v)),
                (Cow::Borrowed("cross_k"), SessionInputValue::from(&cross_k)),
                (Cow::Borrowed("cross_v"), SessionInputValue::from(&cross_v)),
            ];
            let mut out = self.decoder.run(inputs)?;
            let logits: Vec<f32> = {
                let l = out
                    .get("logits")
                    .ok_or_else(|| TranscribeError::Inference("Missing logits output".into()))?
                    .try_extract_array::<f32>()?;
                l.iter().copied().collect()
            };
            past_k = take(&mut out, "present_k")?;
            past_v = take(&mut out, "present_v")?;
            match greedy.next_token(&logits) {
                Some(t) => {
                    generated.push(t);
                    feed = vec![t];
                }
                None => break,
            }
        }
        Ok(self.detokenize(&generated))
    }

    fn detokenize(&self, ids: &[i64]) -> String {
        let mut bytes = Vec::new();
        for &id in ids {
            let Some(piece) = self.vocab.get(id as usize) else {
                continue;
            };
            if piece.starts_with("<|") || piece == "<unk>" || piece == "<pad>" {
                continue;
            }
            match parse_byte_token(piece) {
                Some(b) => bytes.push(b),
                None => bytes.extend_from_slice(piece.as_bytes()),
            }
        }
        String::from_utf8_lossy(&bytes).trim().to_string()
    }

    pub fn transcribe_samples(
        &mut self,
        samples: &[f32],
        language: Option<&str>,
    ) -> Result<String, TranscribeError> {
        let prompt = self.prompt_ids(language)?;
        let chunk = (self.meta.max_chunk_s * SAMPLE_RATE as f32) as usize;
        let search = (self.meta.boundary_search_s * SAMPLE_RATE as f32) as usize;
        let mut texts = Vec::new();
        for (start, end) in split_points(samples, chunk, search) {
            let text = self.transcribe_chunk(&samples[start..end], &prompt)?;
            if !text.is_empty() {
                texts.push(text);
            }
        }
        // Chinese and Japanese are written without spaces between chunks.
        let sep = match language {
            Some(l) if l.starts_with("zh") || l.starts_with("ja") => "",
            _ => " ",
        };
        Ok(texts.join(sep))
    }
}

fn take(out: &mut ort::session::SessionOutputs, name: &str) -> Result<DynValue, TranscribeError> {
    out.remove(name)
        .ok_or_else(|| TranscribeError::Inference(format!("Missing expected output: {name}")))
}

/// Cohere's `_split_audio_chunks_energy`: chunks of at most `chunk` samples, each cut at
/// the quietest 100 ms window within the last `search` samples before the boundary.
pub fn split_points(samples: &[f32], chunk: usize, search: usize) -> Vec<(usize, usize)> {
    let total = samples.len();
    let chunk = chunk.max(1);
    if total <= chunk {
        return vec![(0, total)];
    }
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < total {
        if idx + chunk >= total {
            out.push((idx, total));
            break;
        }
        let search_start = idx.max(idx + chunk - search.min(chunk));
        let search_end = (idx + chunk).min(total);
        let split = if search_end <= search_start {
            idx + chunk
        } else {
            quietest(samples, search_start, search_end)
        };
        // Never stall: a cut must move forward.
        let split = if split <= idx { idx + chunk } else { split };
        out.push((idx, split));
        idx = split;
    }
    out.retain(|(s, e)| e > s);
    out
}

fn quietest(samples: &[f32], start: usize, end: usize) -> usize {
    let seg = &samples[start..end];
    if seg.len() <= ENERGY_WINDOW {
        return end;
    }
    let mut best = f32::INFINITY;
    let mut at = start;
    let mut i = 0;
    while i < seg.len() - ENERGY_WINDOW {
        let w = &seg[i..i + ENERGY_WINDOW];
        let e = (w.iter().map(|x| x * x).sum::<f32>() / ENERGY_WINDOW as f32).sqrt();
        if e < best {
            best = e;
            at = start + i;
        }
        i += ENERGY_WINDOW;
    }
    at
}

impl SpeechModel for Cohere2Model {
    fn capabilities(&self) -> ModelCapabilities {
        CAPABILITIES
    }

    fn transcribe_raw(
        &mut self,
        samples: &[f32],
        options: &TranscribeOptions,
    ) -> Result<TranscriptionResult, TranscribeError> {
        if options.translate {
            log::warn!("Cohere Transcribe 2 does not translate; transcribing as spoken");
        }
        let text = self.transcribe_samples(samples, options.language.as_deref())?;
        Ok(TranscriptionResult {
            text,
            segments: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_audio_is_one_chunk() {
        let s = vec![0.1f32; 16_000 * 10];
        assert_eq!(
            split_points(&s, 35 * 16_000, 5 * 16_000),
            vec![(0, s.len())]
        );
    }

    #[test]
    fn long_audio_cuts_in_the_quiet_part_and_covers_everything() {
        // 80 s of tone with a silent 100 ms window at 32 s and 66 s.
        let mut s = vec![0.5f32; 16_000 * 80];
        for q in [32 * 16_000, 66 * 16_000] {
            s[q..q + 1_600].iter_mut().for_each(|x| *x = 0.0);
        }
        let parts = split_points(&s, 35 * 16_000, 5 * 16_000);
        assert_eq!(parts.first().unwrap().0, 0);
        assert_eq!(parts.last().unwrap().1, s.len());
        for w in parts.windows(2) {
            assert_eq!(w[0].1, w[1].0, "chunks must be contiguous");
        }
        assert_eq!(parts[0].1, 32 * 16_000);
        assert!(parts.iter().all(|(a, b)| b - a <= 35 * 16_000));
    }

    #[test]
    fn exact_multiple_never_loops() {
        let s = vec![0.0f32; 35 * 16_000 * 3];
        let parts = split_points(&s, 35 * 16_000, 5 * 16_000);
        assert_eq!(parts.last().unwrap().1, s.len());
        assert!(parts.len() <= 4);
    }
}
