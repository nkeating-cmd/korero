//! Kōrero 1.59: the meeting library on disk.
//!
//! `meetings.json` holds every meeting's transcript and notes, and it is the only
//! copy once the audio has been removed. This file owns how it is written, the
//! copies kept beside it, and what counts as "readable".
//!
//! Beside it, all named `meetings.json…` so storage counts them as the library:
//!   - `meetings.json.bak`               the save before the last one
//!   - `meetings.json.2026-12-22.bak`    the library as that day's first save found it
//!   - `meetings.json.unreadable-<time>` a damaged library the person set aside

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const STORE: &str = "meetings.json";
const PREVIOUS: &str = "meetings.json.bak";
const DAILY_COPIES: usize = 14;
/// How every "the file is there but can't be used" error starts. The frontend
/// offers "Start with an empty library" for exactly this text.
pub const DAMAGED: &str = "The meetings file is damaged";

/// Serialise every write to the library and its copies.
///
/// v1.29.0 (R-03): the temp filename used to be a fixed `meetings.json.tmp`
/// with no lock, so two overlapping saves both create-and-truncate the SAME
/// file and interleave their bytes. A unique temp name fixes the interleave;
/// this mutex makes the read-modify-write of the copies coherent.
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    WRITE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// How many meetings the bytes hold, or `None` if they are not a library.
fn count(bytes: &[u8]) -> Option<usize> {
    serde_json::from_slice::<Vec<serde::de::IgnoredAny>>(bytes).ok().map(|v| v.len())
}

/// The meetings in the bytes. JavaScript can write half of an emoji (`\\ud83d` on its
/// own), which `count` accepts and serde can't put in a string: such halves become U+FFFD,
/// or one of them would stop every deletion and every audio sweep.
fn meetings_in(bytes: &[u8]) -> Option<Vec<serde_json::Value>> {
    if let Ok(v) = serde_json::from_slice(bytes) {
        return Some(v);
    }
    let mut out = bytes.to_vec();
    let unit = |b: &[u8], i: usize| -> Option<u16> {
        let h = b.get(i..i + 6)?.strip_prefix(b"\\u")?;
        u16::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()
    };
    let mut i = 0;
    while i < out.len() {
        if out[i] != b'\\' {
            i += 1;
            continue;
        }
        match unit(&out, i) {
            Some(0xD800..=0xDBFF) if matches!(unit(&out, i + 6), Some(0xDC00..=0xDFFF)) => i += 12,
            Some(0xD800..=0xDFFF) => {
                out[i + 2..i + 6].copy_from_slice(b"fffd");
                i += 6;
            }
            // Any other escape: step over both characters, so `\\\\u` is not read as one.
            _ => i += 2,
        }
    }
    serde_json::from_slice(&out).ok()
}

/// Read the library. No file is a new install (`""`). A file that is there but
/// blank or not a list is an ERROR: it used to be read as "no meetings", and the
/// next save then replaced it for good.
pub fn load(dir: &Path) -> Result<String, String> {
    match std::fs::read(dir.join(STORE)) {
        Ok(bytes) if count(&bytes).is_some() => {
            String::from_utf8(bytes).map_err(|_| format!("{DAMAGED}: it is not text."))
        }
        Ok(bytes) if bytes.iter().all(|b| b.is_ascii_whitespace() || *b == 0) => {
            Err(format!("{DAMAGED}: it is blank."))
        }
        Ok(_) => Err(format!("{DAMAGED}: its contents can't be read as meetings.")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("Failed to read meetings store: {e}")),
    }
}

/// Write one file so that a crash or power cut leaves the old one or the new one.
///
/// v1.29.0 (R-03): `rename` makes the directory entry's replacement atomic, but says
/// nothing about whether the temp file's DATA reached the disk, so sync it first.
fn write_durably(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // Unique per call: pid plus nanos.
    let unique = format!(
        "{}.{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let dir = path.parent().unwrap_or(Path::new("."));
    let tmp = dir.join(format!("{STORE}.tmp.{unique}"));
    let written = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return written;
    }
    // Durably record the rename itself. Opening a directory for sync is not
    // supported on Windows; the rename is still atomic there.
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

fn is_daily_copy(name: &str) -> bool {
    name.strip_prefix("meetings.json.")
        .and_then(|r| r.strip_suffix(".bak"))
        .is_some_and(|d| {
            d.len() == 10
                && d.bytes().enumerate().all(|(i, b)| match i {
                    4 | 7 => b == b'-',
                    _ => b.is_ascii_digit(),
                })
        })
}

/// The dated copies, oldest first.
fn daily_copies(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(is_daily_copy))
        .collect();
    v.sort();
    v
}

/// Save the library, keeping the version it replaces. `today` is `YYYY-MM-DD`.
///
/// The copies are best-effort (a failure is logged, never a reason not to save) and
/// are only ever made from a library that can be read, so a damaged or emptied file
/// can't push the good copies out.
pub fn save(dir: &Path, json: &str, today: &str) -> std::io::Result<()> {
    let _guard = lock();
    let path = dir.join(STORE);
    if let Ok(current) = std::fs::read(&path) {
        let held = count(&current);
        if held.is_some() {
            if let Err(e) = std::fs::write(dir.join(PREVIOUS), &current) {
                log::warn!("Meetings: could not keep the previous save: {e}");
            }
        }
        let daily = dir.join(format!("{STORE}.{today}.bak"));
        if held.is_some_and(|n| n > 0) && !daily.exists() {
            match write_durably(&daily, &current) {
                Ok(()) => {
                    let copies = daily_copies(dir);
                    for old in &copies[..copies.len().saturating_sub(DAILY_COPIES)] {
                        let _ = std::fs::remove_file(old);
                    }
                }
                Err(e) => log::warn!("Meetings: could not make today's copy: {e}"),
            }
        }
    }
    write_durably(&path, json.as_bytes())
}

/// Remove one meeting from the library AND every copy of it: Delete says it is
/// permanent. Only ever called for a meeting a person deleted; nothing is inferred
/// from what a save leaves out, or a bug that lost meetings would empty the copies.
pub fn forget(dir: &Path, id: &str) -> Result<(), String> {
    let _guard = lock();
    let mut files = daily_copies(dir);
    files.push(dir.join(PREVIOUS));
    files.push(dir.join(STORE));
    // A temp file left by a crash holds a whole library too. None is in use: we hold the lock.
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with("meetings.json.tmp.") {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let mut failed = None;
    for f in files {
        let bytes = match std::fs::read(&f) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                failed = Some(e.to_string());
                continue;
            }
        };
        let Some(mut list) = meetings_in(&bytes) else {
            failed = Some(format!("{} can't be read", f.display()));
            continue;
        };
        let before = list.len();
        list.retain(|m| m.get("id").and_then(|v| v.as_str()) != Some(id));
        if list.len() == before {
            continue;
        }
        let json = serde_json::to_vec(&list).map_err(|e| e.to_string())?;
        if let Err(e) = write_durably(&f, &json) {
            failed = Some(e.to_string());
        }
    }
    failed.map_or(Ok(()), Err)
}

/// Set a damaged library aside, so the person can carry on with an empty one. The
/// file is renamed, never deleted, and a library that can be read is refused.
pub fn set_aside(dir: &Path, stamp: &str) -> Result<(), String> {
    let _guard = lock();
    match load(dir) {
        Err(e) if e.starts_with(DAMAGED) => {}
        Err(e) => return Err(e),
        Ok(_) => return Err("Your meetings can be read again. Choose Try again.".into()),
    }
    std::fs::rename(dir.join(STORE), dir.join(format!("{STORE}.unreadable-{stamp}")))
        .map_err(|e| format!("Could not set the damaged file aside: {e}"))
}

// ---------------------------------------------------------------------------
// Which recordings the 30-day sweep may remove

/// File names (lower case) of the recordings used by a meeting that has a
/// transcript. `None` when the library can't be read: then nothing is known, so no
/// meeting audio may be removed. Names, not paths: recordings move folder.
pub fn transcribed_recordings(dir: &Path) -> Option<HashSet<String>> {
    let text = load(dir).ok()?;
    if text.is_empty() {
        return Some(HashSet::new());
    }
    let list = meetings_in(text.as_bytes())?;
    let said = |v: Option<&serde_json::Value>| {
        v.and_then(|v| v.as_str()).is_some_and(|s| !s.trim().is_empty())
    };
    Some(
        list.iter()
            .filter(|m| {
                said(m.get("you"))
                    || said(m.get("others"))
                    || m.get("transcript")
                        .and_then(|t| t.as_array())
                        .is_some_and(|t| t.iter().any(|s| said(s.get("text"))))
            })
            .flat_map(|m| [m.get("micPath"), m.get("systemPath")])
            .filter_map(|p| p.and_then(|p| p.as_str()))
            .filter_map(|p| p.rsplit(['/', '\\']).next())
            .map(str::to_lowercase)
            .collect(),
    )
}

/// Sweep one recordings folder. Returns how many files went.
///
/// v1.24.0 (paths, risk R1): the folder can be one the person chose, so only files
/// KŌRERO created are ever touched:
///   - `meeting-*.wav`: past `cutoff`, and only once a saved transcript uses it (1.59)
///   - `test-*.wav` (device tests): at any age in Kōrero's own folder, past `cutoff`
///     in a chosen one (peer review M3)
///   - `audio-brief-*` renders: past `cutoff`
pub fn sweep(
    dir: &Path,
    own_folder: bool,
    cutoff: SystemTime,
    transcribed: Option<&HashSet<String>>,
) -> u32 {
    let mut removed = 0;
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let too_old = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .is_some_and(|t| t < cutoff);
        let remove = if name.starts_with("meeting-") && ext == "wav" {
            too_old && transcribed.is_some_and(|t| t.contains(&name.to_lowercase()))
        } else if name.starts_with("test-") && ext == "wav" {
            too_old || own_folder
        } else if name.starts_with("audio-brief-") && matches!(ext, "mp3" | "txt" | "wav") {
            too_old
        } else {
            false
        };
        if remove && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

// ---------------------------------------------------------------------------
// Recordings a person deleted while something else had them open

const TO_DELETE: &str = "recordings-to-delete.json";

/// Remember a recording that could not be deleted. With its meeting gone nothing
/// refers to it, so the sweep above would keep it for good.
pub fn delete_later(dir: &Path, recording: &Path) -> std::io::Result<()> {
    let _guard = lock();
    let mut list = waiting(dir);
    let p = recording.to_string_lossy().to_string();
    if !list.contains(&p) {
        list.push(p);
    }
    write_durably(&dir.join(TO_DELETE), &serde_json::to_vec(&list)?)
}

fn waiting(dir: &Path) -> Vec<String> {
    std::fs::read(dir.join(TO_DELETE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Try the remembered deletions again. `allowed` repeats the check the Delete
/// button makes. Returns how many files went.
pub fn delete_waiting(dir: &Path, allowed: impl Fn(&Path) -> bool) -> u32 {
    let _guard = lock();
    let list = waiting(dir);
    if list.is_empty() {
        return 0;
    }
    let mut removed = 0;
    let still: Vec<&String> = list
        .iter()
        .filter(|p| {
            let path = Path::new(p);
            if !path.exists() {
                // Gone, unless its whole folder is away (a drive unplugged): then keep it.
                return path.parent().is_some_and(|p| !p.exists());
            }
            if !allowed(path) {
                return true; // the recording folder was changed; it may be changed back
            }
            let gone = std::fs::remove_file(path).is_ok();
            removed += u32::from(gone);
            !gone
        })
        .collect();
    let file = dir.join(TO_DELETE);
    let _ = if still.is_empty() {
        std::fs::remove_file(&file)
    } else {
        serde_json::to_vec(&still).map_err(Into::into).and_then(|b| write_durably(&file, &b))
    };
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn read(d: &Path, n: &str) -> String {
        fs::read_to_string(d.join(n)).unwrap()
    }
    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_missing_library_is_new_and_a_blank_or_damaged_one_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(load(d.path()), Ok(String::new()));
        for bad in ["", "  \n", "\0\0\0", "{\"id\":1}", "[{\"id\":\"1\""] {
            fs::write(d.path().join(STORE), bad).unwrap();
            let e = load(d.path()).unwrap_err();
            assert!(e.starts_with(DAMAGED), "{bad:?} gave {e}");
        }
        fs::write(d.path().join(STORE), "[]").unwrap();
        assert_eq!(load(d.path()), Ok("[]".into()));
    }

    #[test]
    fn the_first_save_of_a_day_keeps_the_library_as_it_was() {
        let d = tempfile::tempdir().unwrap();
        save(d.path(), "[1]", "2026-12-21").unwrap();
        assert_eq!(names(d.path()), ["meetings.json"], "nothing to copy yet");
        save(d.path(), "[1,2]", "2026-12-22").unwrap();
        save(d.path(), "[1,2,3]", "2026-12-22").unwrap();
        assert_eq!(read(d.path(), "meetings.json.2026-12-22.bak"), "[1]");
        assert_eq!(read(d.path(), PREVIOUS), "[1,2]");
        assert_eq!(read(d.path(), STORE), "[1,2,3]");
    }

    #[test]
    fn only_the_newest_fourteen_daily_copies_stay() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("meetings.json.notes.bak"), "mine").unwrap();
        save(d.path(), "[1]", "2026-11-30").unwrap();
        for day in 1..=20 {
            save(d.path(), "[1]", &format!("2026-12-{day:02}")).unwrap();
        }
        let copies = daily_copies(d.path());
        assert_eq!(copies.len(), 14);
        assert!(copies[0].ends_with("meetings.json.2026-12-07.bak"));
        assert!(d.path().join("meetings.json.notes.bak").exists(), "not one of ours");
    }

    #[test]
    fn no_copy_is_made_from_a_blank_damaged_or_empty_library() {
        for bad in ["", "[{\"id\"", "[]"] {
            let d = tempfile::tempdir().unwrap();
            save(d.path(), "[1]", "2026-12-20").unwrap();
            save(d.path(), "[1,2]", "2026-12-20").unwrap();
            fs::write(d.path().join(STORE), bad).unwrap();
            save(d.path(), "[9]", "2026-12-21").unwrap();
            assert!(!d.path().join("meetings.json.2026-12-21.bak").exists(), "{bad:?}");
            if bad != "[]" {
                assert_eq!(read(d.path(), PREVIOUS), "[1]", "{bad:?} replaced a good copy");
            }
        }
    }

    #[test]
    fn deleting_a_meeting_removes_it_from_every_copy() {
        let d = tempfile::tempdir().unwrap();
        let one = r#"[{"id":"a","title":"Hui"},{"id":"b","title":"Kōrero"}]"#;
        save(d.path(), one, "2026-12-20").unwrap();
        save(d.path(), one, "2026-12-21").unwrap();
        save(d.path(), one, "2026-12-22").unwrap();
        fs::write(d.path().join("meetings.json.tmp.1.2"), one).unwrap();
        forget(d.path(), "a").unwrap();
        assert_eq!(
            names(d.path()),
            [
                "meetings.json",
                "meetings.json.2026-12-21.bak",
                "meetings.json.2026-12-22.bak",
                "meetings.json.bak"
            ]
        );
        for n in names(d.path()) {
            let t = read(d.path(), &n);
            assert!(!t.contains("Hui"), "{n} still holds the deleted meeting");
            assert!(t.contains("Kōrero"), "{n} lost another meeting");
        }
    }

    #[test]
    fn half_an_emoji_does_not_stop_a_deletion_or_the_sweep() {
        let d = tempfile::tempdir().unwrap();
        let s = r#"[{"id":"a","title":"x"},{"id":"b","title":"cut \ud83d","note":"\\ud83d ok \ud83d\ude00","you":"kia ora","micPath":"meeting-1-you.wav"}]"#;
        save(d.path(), s, "2026-12-22").unwrap();
        assert!(transcribed_recordings(d.path()).unwrap().contains("meeting-1-you.wav"));
        forget(d.path(), "a").unwrap();
        let v: serde_json::Value = serde_json::from_str(&read(d.path(), STORE)).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["title"], "cut \u{fffd}");
        assert_eq!(v[0]["note"], "\\ud83d ok 😀", "whole emoji and escaped slashes are left alone");
    }

    #[test]
    fn only_a_damaged_library_can_be_set_aside_and_it_is_kept() {
        let d = tempfile::tempdir().unwrap();
        save(d.path(), "[1]", "2026-12-20").unwrap();
        assert!(set_aside(d.path(), "x").is_err());
        assert_eq!(read(d.path(), STORE), "[1]");
        fs::write(d.path().join(STORE), "[1,").unwrap();
        set_aside(d.path(), "20261222-101500").unwrap();
        assert_eq!(read(d.path(), "meetings.json.unreadable-20261222-101500"), "[1,");
        assert_eq!(load(d.path()), Ok(String::new()));
    }

    fn touch(d: &Path, names: &[&str]) {
        for n in names {
            fs::write(d.join(n), "x").unwrap();
        }
    }
    /// A cutoff in the future: every file counts as old.
    fn all_old() -> SystemTime {
        SystemTime::now() + std::time::Duration::from_secs(3600)
    }

    #[test]
    fn the_sweep_keeps_audio_that_has_no_transcript() {
        let d = tempfile::tempdir().unwrap();
        let store = r#"[
          {"id":"1","you":"kia ora","others":"","micPath":"D:\\Old\\Meeting-1-you.wav","systemPath":"/x/meeting-1-others.wav"},
          {"id":"2","you":" ","others":"","transcript":[{"text":""}],"micPath":"meeting-2-you.wav"},
          {"id":"3","you":"","others":"","transcript":[{"text":"hi"}],"micPath":"meeting-3-you.wav"}]"#;
        fs::write(d.path().join(STORE), store).unwrap();
        touch(
            d.path(),
            &[
                "meeting-1-you.wav",
                "meeting-1-others.wav",
                "meeting-2-you.wav",
                "meeting-3-you.wav",
                "meeting-4-orphan.wav",
                "holiday.wav",
                "audio-brief-1.mp3",
            ],
        );
        let t = transcribed_recordings(d.path());
        assert_eq!(sweep(d.path(), true, SystemTime::UNIX_EPOCH, t.as_ref()), 0, "nothing is old");
        assert_eq!(sweep(d.path(), true, all_old(), t.as_ref()), 4);
        assert_eq!(
            names(d.path()),
            ["holiday.wav", "meeting-2-you.wav", "meeting-4-orphan.wav", "meetings.json"]
        );
    }

    #[test]
    fn an_unreadable_library_means_no_meeting_audio_goes() {
        let d = tempfile::tempdir().unwrap();
        touch(d.path(), &["meeting-1-you.wav", "test-1.wav"]);
        fs::write(d.path().join(STORE), "").unwrap();
        let t = transcribed_recordings(d.path());
        assert!(t.is_none());
        sweep(d.path(), true, all_old(), t.as_ref());
        assert_eq!(names(d.path()), ["meeting-1-you.wav", "meetings.json"]);
    }

    #[test]
    fn a_device_test_in_a_chosen_folder_only_ages_out() {
        let d = tempfile::tempdir().unwrap();
        touch(d.path(), &["test-mine.wav"]);
        assert_eq!(sweep(d.path(), false, SystemTime::UNIX_EPOCH, None), 0);
        assert_eq!(sweep(d.path(), true, SystemTime::UNIX_EPOCH, None), 1);
    }

    #[test]
    fn a_recording_that_could_not_be_deleted_is_deleted_later() {
        let d = tempfile::tempdir().unwrap();
        touch(d.path(), &["meeting-1-you.wav", "meeting-2-you.wav"]);
        let (one, two) = (d.path().join("meeting-1-you.wav"), d.path().join("meeting-2-you.wav"));
        delete_later(d.path(), &one).unwrap();
        delete_later(d.path(), &one).unwrap();
        delete_later(d.path(), &two).unwrap();
        assert_eq!(waiting(d.path()).len(), 2);
        let away = d.path().join("unplugged").join("meeting-3-you.wav");
        delete_later(d.path(), &away).unwrap();
        assert_eq!(delete_waiting(d.path(), |p| p != two), 1);
        assert_eq!(names(d.path()), ["meeting-2-you.wav", TO_DELETE], "only what is allowed goes");
        assert_eq!(delete_waiting(d.path(), |_| true), 1);
        // The drive comes back.
        fs::create_dir(d.path().join("unplugged")).unwrap();
        fs::write(&away, "x").unwrap();
        assert_eq!(delete_waiting(d.path(), |_| true), 1);
        assert_eq!(names(d.path()), ["unplugged"], "and the list is finished with");
    }
}
