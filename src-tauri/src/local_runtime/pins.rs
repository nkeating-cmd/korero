//! Kōrero 1.57 (security scan, 11 Dec 2026): model digests for Kōrero's own
//! runtime.
//!
//! Ollama has no sign-in, so any program on this computer, including one
//! run by another account, can ask Kōrero's runtime to download, replace or
//! delete a model. A model replaced under the same name (other weights, or
//! a template that rewrites the answer) would choose the text clean-up
//! pastes. Kōrero records each model's digest when Kōrero downloads it, and
//! before each clean-up checks the model still has that digest. A model
//! downloaded before 1.57 is recorded the first time clean-up uses it.
//!
//! The record lives in Kōrero's own folder, which other accounts can't
//! write. What this can't stop: another account deleting a model (clean-up
//! then says the model is missing) or keeping the runtime busy.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

const CHANGED: &str = "The model in Kōrero's local AI was changed outside Kōrero, so clean-up didn't use it. Download it again under Local AI in Settings to trust it again.";
const TAGS_CAP: usize = 1 << 20;

static LOCK: Mutex<()> = Mutex::new(());

fn path() -> Option<PathBuf> {
    super::root().map(|r| r.join("model-pins.json"))
}

fn load(path: &PathBuf) -> BTreeMap<String, String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Ollama lists a model without a tag as `<name>:latest`.
fn full_name(model: &str) -> String {
    let m = model.trim();
    if m.contains(':') {
        m.to_string()
    } else {
        format!("{m}:latest")
    }
}

/// Name to digest for every model the runtime at `native_base` lists.
fn parse_tags(body: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return out;
    };
    for m in v
        .get("models")
        .and_then(|m| m.as_array())
        .into_iter()
        .flatten()
    {
        let name = m
            .get("name")
            .or_else(|| m.get("model"))
            .and_then(|n| n.as_str());
        let digest = m.get("digest").and_then(|d| d.as_str());
        if let (Some(n), Some(d)) = (name, digest) {
            out.insert(full_name(n), d.to_string());
        }
    }
    out
}

async fn digests(native_base: &str) -> Result<BTreeMap<String, String>, String> {
    let client = crate::llm_client::direct_to_loopback(reqwest::Client::builder(), native_base)
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))?;
    let resp = client
        .get(format!("{native_base}/api/tags"))
        .send()
        .await
        .map_err(|e| format!("Couldn't reach Kōrero's local AI: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "Kōrero's local AI returned HTTP {} for its model list.",
            resp.status()
        ));
    }
    let body = crate::ollama_chat::read_bounded(resp, TAGS_CAP).await?;
    Ok(parse_tags(&body))
}

/// Decide against the record: `Ok(true)` when `now` should be recorded.
fn judge(pinned: Option<&String>, now: &str) -> Result<bool, &'static str> {
    match pinned {
        Some(d) if d == now => Ok(false),
        Some(_) => Err(CHANGED),
        None => Ok(true),
    }
}

/// Before a clean-up on Kōrero's runtime: the model must still have the
/// digest Kōrero recorded. A model the runtime doesn't list passes here;
/// Ollama itself then says it is missing.
pub async fn check(native_base: &str, model: &str) -> Result<(), String> {
    let now = digests(native_base).await?;
    let name = full_name(model);
    let Some(digest) = now.get(&name) else {
        return Ok(());
    };
    let Some(path) = path() else {
        return Ok(());
    };
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut pins = load(&path);
    match judge(pins.get(&name), digest) {
        Ok(false) => Ok(()),
        Ok(true) => {
            pins.insert(name.clone(), digest.clone());
            super::write_json(&path, &pins)?;
            log::info!("local AI runtime: recorded the digest of {name} on first use");
            Ok(())
        }
        Err(e) => {
            log::warn!(
                "local AI runtime: {name} no longer has the digest Kōrero recorded; not used"
            );
            Err(e.to_string())
        }
    }
}

/// After Kōrero downloads `model` into its own runtime: record its digest,
/// replacing any earlier record.
pub async fn record(native_base: &str, model: &str) {
    let name = full_name(model);
    let digest = match digests(native_base).await {
        Ok(d) => d.get(&name).cloned(),
        Err(e) => {
            log::warn!("local AI runtime: couldn't record {name}'s digest: {e}");
            return;
        }
    };
    let (Some(digest), Some(path)) = (digest, path()) else {
        return;
    };
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut pins = load(&path);
    pins.insert(name.clone(), digest);
    match super::write_json(&path, &pins) {
        Ok(()) => log::info!("local AI runtime: recorded the digest of {name}"),
        Err(e) => log::warn!("local AI runtime: couldn't record {name}'s digest: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_read_by_full_name() {
        let body = r#"{"models":[{"name":"qwen3:4b","digest":"aaa"},{"model":"gemma3","digest":"bbb"},{"name":"x"}]}"#;
        let t = parse_tags(body);
        assert_eq!(t.get("qwen3:4b").map(String::as_str), Some("aaa"));
        assert_eq!(t.get("gemma3:latest").map(String::as_str), Some("bbb"));
        assert_eq!(t.len(), 2);
        assert!(parse_tags("not json").is_empty());
        assert_eq!(full_name(" llama3 "), "llama3:latest");
    }

    #[test]
    fn a_changed_digest_is_refused_and_a_new_model_is_recorded() {
        let rec = "aaa".to_string();
        assert_eq!(judge(Some(&rec), "aaa"), Ok(false));
        assert_eq!(judge(None, "aaa"), Ok(true));
        assert_eq!(judge(Some(&rec), "bbb"), Err(CHANGED));
    }
}
