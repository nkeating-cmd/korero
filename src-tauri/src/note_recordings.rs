//! Kōrero 1.60: the audio of a note dictation, until its words are in the note.
//!
//! Before 1.60 a note dictation was never on disk, so if transcribing failed the
//! speech was gone. It is now saved first, and deleted when the Notes page says the
//! words have been saved. What is left over is offered again on that page.
//!
//! Its own folder, not `recordings`: those belong to History entries.

use anyhow::{bail, Context, Result};
use serde::Serialize;
use specta::Type;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

/// Failed dictations nobody has dealt with. Beyond this the oldest goes.
const KEEP: usize = 10;

#[derive(Clone, Debug, PartialEq, Serialize, Type)]
pub struct NoteRecording {
    pub name: String,
    /// When it was made, in milliseconds since 1970.
    pub at: i64,
    pub seconds: u32,
}

pub fn dir(app: &AppHandle) -> Result<PathBuf> {
    Ok(crate::portable::app_data_dir(app)?.join("note-recordings"))
}

/// The time in a name this module made; `None` for any other name, so a name from the
/// page can never reach outside the folder.
fn made_at(name: &str) -> Option<i64> {
    let digits = name.strip_prefix("note-")?.strip_suffix(".wav")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn names_newest_first(dir: &Path) -> Vec<(i64, String)> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|n| Some((made_at(&n)?, n)))
        .collect();
    names.sort_unstable_by(|a, b| b.cmp(a));
    names
}

/// Save a dictation and check it can be read back. Returns its name.
pub fn save(dir: &Path, samples: &[f32], now_ms: i64) -> Result<String> {
    std::fs::create_dir_all(dir)?;
    let mut at = now_ms;
    while dir.join(format!("note-{at}.wav")).exists() {
        at += 1;
    }
    let name = format!("note-{at}.wav");
    let path = dir.join(&name);
    let saved = crate::audio_toolkit::save_wav_file(&path, samples)
        .and_then(|()| crate::audio_toolkit::verify_wav_file(&path, samples.len()));
    if let Err(e) = saved {
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    for (_, old) in names_newest_first(dir).into_iter().skip(KEEP) {
        log::warn!("Deleting an old note dictation that was never written out");
        let _ = std::fs::remove_file(dir.join(old));
    }
    Ok(name)
}

pub fn list(dir: &Path) -> Vec<NoteRecording> {
    names_newest_first(dir)
        .into_iter()
        .map(|(at, name)| {
            // 16-bit mono at 16 kHz, after a 44-byte header.
            let bytes = std::fs::metadata(dir.join(&name)).map_or(0, |m| m.len());
            NoteRecording {
                name,
                at,
                seconds: (bytes.saturating_sub(44) / 32_000) as u32,
            }
        })
        .collect()
}

pub fn read(dir: &Path, name: &str) -> Result<Vec<f32>> {
    if made_at(name).is_none() {
        bail!("Not a note dictation");
    }
    crate::audio_toolkit::read_wav_samples(dir.join(name)).context("Couldn't read the recording")
}

/// Deleting one that has already gone is fine.
pub fn delete(dir: &Path, name: &str) -> Result<()> {
    if made_at(name).is_none() {
        bail!("Not a note dictation");
    }
    match std::fs::remove_file(dir.join(name)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).context("Couldn't delete the recording")
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dictation_is_there_until_it_is_deleted() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("note-recordings");
        assert!(list(&dir).is_empty(), "no folder yet");
        let name = save(&dir, &vec![0.5; 32_000], 1_000).unwrap();
        assert_eq!(
            list(&dir),
            [NoteRecording {
                name: name.clone(),
                at: 1_000,
                seconds: 2
            }]
        );
        let back = read(&dir, &name).unwrap();
        assert_eq!(back.len(), 32_000);
        assert!((back[0] - 0.5).abs() < 0.001);
        delete(&dir, &name).unwrap();
        delete(&dir, &name).unwrap();
        assert!(list(&dir).is_empty());
    }

    #[test]
    fn two_in_the_same_millisecond_are_both_kept() {
        let d = tempfile::tempdir().unwrap();
        let a = save(d.path(), &[0.1; 10], 5).unwrap();
        let b = save(d.path(), &[0.2; 10], 5).unwrap();
        assert_ne!(a, b);
        assert_eq!(list(d.path()).len(), 2);
    }

    #[test]
    fn only_the_newest_ten_are_kept_and_other_files_are_left_alone() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("mine.wav"), "x").unwrap();
        // 9 and 10 sort the wrong way round as text.
        for at in 1..=12 {
            save(d.path(), &[0.1; 10], at).unwrap();
        }
        let at: Vec<_> = list(d.path()).iter().map(|r| r.at).collect();
        assert_eq!(at, (3..=12).rev().collect::<Vec<i64>>());
        assert!(d.path().join("mine.wav").exists());
    }

    #[test]
    fn a_name_can_not_reach_outside_the_folder() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("secret.wav"), "x").unwrap();
        let dir = d.path().join("n");
        for name in [
            "../secret.wav",
            "note-../secret.wav",
            "note-.wav",
            "note-1.wav/..",
            "C:\\x.wav",
        ] {
            assert!(read(&dir, name).is_err(), "{name}");
            assert!(delete(&dir, name).is_err(), "{name}");
        }
        assert!(d.path().join("secret.wav").exists());
    }
}
