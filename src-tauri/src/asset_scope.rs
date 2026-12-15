//! Kōrero 1.58: what in-app playback may read through the asset protocol.
//!
//! tauri.conf.json used to let the webview read every file under the Music,
//! Documents and Downloads folders, only so imported meetings could play in
//! place. The static scope now names just the app's own audio folders, and
//! this module adds at start-up, and as they change:
//!
//! - the audio folders of the app data folder and of the portable data folder,
//! - the recording folder chosen in Settings (custom `meeting_recording_dir`),
//! - each audio file imported as a meeting, remembered in
//!   `imported-media.json` so it still plays after a restart.

use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

/// Remembered imports, inside the app data folder.
const IMPORTS_FILE: &str = "imported-media.json";
/// Oldest imports drop off past this many, so the list can't grow forever.
const MAX_IMPORTS: usize = 500;
/// The app's own audio folders, relative to a data folder.
const AUDIO_SUBDIRS: [&str; 2] = ["meetings", "recordings"];
/// What an import can be: the formats `meeting_transcribe_file` accepts.
const AUDIO_EXTENSIONS: [&str; 10] = [
    "wav", "m4a", "aac", "mp4", "mp3", "flac", "ogg", "caf", "aiff", "aif",
];

/// The folders playback may read, recursively: the audio folders of each data
/// folder, then the custom recording folder. Duplicates are dropped.
pub(crate) fn scope_dirs(data_dirs: &[PathBuf], custom_recording: Option<&Path>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for d in data_dirs {
        for sub in AUDIO_SUBDIRS {
            let p = d.join(sub);
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    if let Some(c) = custom_recording {
        let p = c.to_path_buf();
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// True for a file name with one of the audio extensions an import can have.
pub(crate) fn is_importable_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .is_some_and(|e| AUDIO_EXTENSIONS.contains(&e.as_str()))
}

/// The remembered list with `path` added last (moved there if already known),
/// trimmed to the newest `MAX_IMPORTS`.
pub(crate) fn add_import(mut list: Vec<String>, path: &str) -> Vec<String> {
    list.retain(|p| p != path);
    list.push(path.to_string());
    if list.len() > MAX_IMPORTS {
        let extra = list.len() - MAX_IMPORTS;
        list.drain(..extra);
    }
    list
}

fn imports_path(app: &AppHandle) -> Option<PathBuf> {
    crate::portable::app_data_dir(app)
        .ok()
        .map(|d| d.join(IMPORTS_FILE))
}

fn load_imports(app: &AppHandle) -> Vec<String> {
    imports_path(app)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok())
        .unwrap_or_default()
}

fn allow_dir(app: &AppHandle, dir: &Path) {
    if let Err(e) = app.asset_protocol_scope().allow_directory(dir, true) {
        log::warn!("Asset scope: could not allow a folder: {e}");
    }
}

fn allow_file(app: &AppHandle, file: &Path) {
    if let Err(e) = app.asset_protocol_scope().allow_file(file) {
        log::warn!("Asset scope: could not allow a file: {e}");
    }
}

/// The data folders: the app data folder, and the portable one when it's used.
fn data_dirs(app: &AppHandle) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(d) = app.path().app_data_dir() {
        dirs.push(d);
    }
    if let Some(d) = crate::portable::data_dir() {
        dirs.push(d.clone());
    }
    dirs
}

/// Called once from setup.
pub fn allow_at_startup(app: &AppHandle) {
    let settings = crate::settings::get_settings(app);
    let custom = settings
        .meeting_recording_dir
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    for dir in scope_dirs(&data_dirs(app), custom.as_deref()) {
        allow_dir(app, &dir);
    }
    for p in load_imports(app) {
        let path = PathBuf::from(&p);
        if path.is_file() && is_importable_audio(&path) {
            allow_file(app, &path);
        }
    }
}

/// Called when the recording folder setting changes.
pub fn allow_recording_dir(app: &AppHandle, dir: &Path) {
    allow_dir(app, dir);
}

/// Called when an audio file is imported as a meeting: it plays from where it
/// is, so remember it and allow just that file.
pub fn remember_import(app: &AppHandle, path: &str) {
    let p = Path::new(path);
    if !p.is_file() || !is_importable_audio(p) {
        return;
    }
    allow_file(app, p);
    let list = add_import(load_imports(app), path);
    if let (Some(file), Ok(json)) = (imports_path(app), serde_json::to_string(&list)) {
        if let Err(e) = std::fs::write(file, json) {
            log::warn!("Asset scope: could not save the imported files list: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_names_the_audio_folders_and_the_custom_folder() {
        let app = PathBuf::from("C:/Users/x/AppData/Roaming/com.kyt.korero");
        let portable = PathBuf::from("E:/Korero/Data");
        let custom = PathBuf::from("D:/Meetings");
        let dirs = scope_dirs(&[app.clone(), portable.clone()], Some(&custom));
        assert_eq!(
            dirs,
            vec![
                app.join("meetings"),
                app.join("recordings"),
                portable.join("meetings"),
                portable.join("recordings"),
                custom,
            ]
        );
        // Never the whole data folder: settings and logs live there.
        assert!(!dirs.contains(&app));
    }

    #[test]
    fn scope_drops_duplicates() {
        let app = PathBuf::from("C:/data");
        let dirs = scope_dirs(&[app.clone(), app.clone()], Some(&app.join("meetings")));
        assert_eq!(dirs, vec![app.join("meetings"), app.join("recordings")]);
    }

    #[test]
    fn only_audio_files_are_remembered() {
        assert!(is_importable_audio(Path::new("C:/a/call.M4A")));
        assert!(is_importable_audio(Path::new("C:/a/call.wav")));
        assert!(!is_importable_audio(Path::new("C:/a/settings_store.json")));
        assert!(!is_importable_audio(Path::new("C:/a/noext")));
    }

    #[test]
    fn imports_list_moves_repeats_last_and_is_capped() {
        let l = add_import(vec!["a.wav".into(), "b.wav".into()], "a.wav");
        assert_eq!(l, vec!["b.wav".to_string(), "a.wav".to_string()]);
        let mut big: Vec<String> = (0..MAX_IMPORTS).map(|i| format!("{i}.wav")).collect();
        big = add_import(big, "new.wav");
        assert_eq!(big.len(), MAX_IMPORTS);
        assert_eq!(big.first().map(String::as_str), Some("1.wav"));
        assert_eq!(big.last().map(String::as_str), Some("new.wav"));
    }

    /// The wiring: start-up, the recording folder setting and the import
    /// command all reach this module.
    #[test]
    fn startup_settings_and_import_call_the_scope() {
        assert!(include_str!("lib.rs").contains("asset_scope::allow_at_startup("));
        assert!(include_str!("settings.rs").contains("asset_scope::allow_recording_dir("));
        let meeting = include_str!("meeting.rs");
        let start = meeting
            .find("pub async fn meeting_transcribe_file")
            .unwrap();
        let body = &meeting[start..start + meeting[start..].find("\n}").unwrap()];
        assert!(body.contains("asset_scope::remember_import("), "{body}");
    }
}
