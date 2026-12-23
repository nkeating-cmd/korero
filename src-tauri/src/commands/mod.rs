pub mod audio;
pub mod history;
pub mod models;
pub mod history_extra;
pub mod learning; // Kōrero 1.52 (B14): learning from History edits
pub mod machine; // Kōrero 1.43: hardware profile for the local-model card
pub mod ollama;
pub mod notes;
pub mod transcription;

use crate::settings::{get_settings, write_settings, AppSettings, LogLevel};
use crate::utils::cancel_current_operation;
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

#[tauri::command]
#[specta::specta]
pub fn cancel_operation(app: AppHandle) {
    cancel_current_operation(&app);
}

#[tauri::command]
#[specta::specta]
pub fn is_portable() -> bool {
    crate::portable::is_portable()
}

#[tauri::command]
#[specta::specta]
pub fn get_app_dir_path(app: AppHandle) -> Result<String, String> {
    let app_data_dir = crate::portable::app_data_dir(&app)
        .map_err(|e| format!("Failed to get app data directory: {}", e))?;

    Ok(app_data_dir.to_string_lossy().to_string())
}

#[tauri::command]
#[specta::specta]
pub fn get_app_settings(app: AppHandle) -> Result<AppSettings, String> {
    Ok(get_settings(&app))
}

#[tauri::command]
#[specta::specta]
pub fn get_default_settings() -> Result<AppSettings, String> {
    Ok(crate::settings::get_default_settings())
}

#[tauri::command]
#[specta::specta]
pub fn get_log_dir_path(app: AppHandle) -> Result<String, String> {
    let log_dir = crate::portable::app_log_dir(&app)
        .map_err(|e| format!("Failed to get log directory: {}", e))?;

    Ok(log_dir.to_string_lossy().to_string())
}

#[specta::specta]
#[tauri::command]
pub fn set_log_level(caller: tauri::Window, app: AppHandle, level: LogLevel) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    let tauri_log_level: tauri_plugin_log::LogLevel = level.into();
    let log_level: log::Level = tauri_log_level.into();
    // Update the file log level atomic so the filter picks up the new level
    crate::FILE_LOG_LEVEL.store(
        log_level.to_level_filter() as u8,
        std::sync::atomic::Ordering::Relaxed,
    );

    let mut settings = get_settings(&app);
    settings.log_level = level;
    write_settings(&app, settings);

    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn open_recordings_folder(caller: tauri::Window, app: AppHandle) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    let app_data_dir = crate::portable::app_data_dir(&app)
        .map_err(|e| format!("Failed to get app data directory: {}", e))?;

    let recordings_dir = app_data_dir.join("recordings");

    let path = recordings_dir.to_string_lossy().as_ref().to_string();
    app.opener()
        .open_path(path, None::<String>)
        .map_err(|e| format!("Failed to open recordings folder: {}", e))?;

    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn open_log_dir(caller: tauri::Window, app: AppHandle) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    let log_dir = crate::portable::app_log_dir(&app)
        .map_err(|e| format!("Failed to get log directory: {}", e))?;

    let path = log_dir.to_string_lossy().as_ref().to_string();
    app.opener()
        .open_path(path, None::<String>)
        .map_err(|e| format!("Failed to open log directory: {}", e))?;

    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn open_app_data_dir(caller: tauri::Window, app: AppHandle) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    let app_data_dir = crate::portable::app_data_dir(&app)
        .map_err(|e| format!("Failed to get app data directory: {}", e))?;

    let path = app_data_dir.to_string_lossy().as_ref().to_string();
    app.opener()
        .open_path(path, None::<String>)
        .map_err(|e| format!("Failed to open app data directory: {}", e))?;

    Ok(())
}

/// Check if Apple Intelligence is available on this device.
/// Called by the frontend when the user selects Apple Intelligence provider.
#[specta::specta]
#[tauri::command]
pub fn check_apple_intelligence_available() -> bool {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        crate::apple_intelligence::check_apple_intelligence_availability()
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        false
    }
}

/// Try to initialize Enigo (keyboard/mouse simulation).
/// On macOS, this will return an error if accessibility permissions are not granted.
#[specta::specta]
#[tauri::command]
pub fn initialize_enigo(caller: tauri::Window, app: AppHandle) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    use crate::input::EnigoState;

    // Check if already initialized
    if app.try_state::<EnigoState>().is_some() {
        log::debug!("Enigo already initialized");
        return Ok(());
    }

    // Try to initialize
    match EnigoState::new() {
        Ok(enigo_state) => {
            app.manage(enigo_state);
            log::info!("Enigo initialized successfully after permission grant");
            Ok(())
        }
        Err(e) => {
            if cfg!(target_os = "macos") {
                log::warn!(
                    "Failed to initialize Enigo: {} (accessibility permissions may not be granted)",
                    e
                );
            } else {
                log::warn!("Failed to initialize Enigo: {}", e);
            }
            Err(format!("Failed to initialize input system: {}", e))
        }
    }
}

/// Marker state to track if shortcuts have been initialized.
pub struct ShortcutsInitialized;

/// Initialize keyboard shortcuts.
/// On macOS, this should be called after accessibility permissions are granted.
/// This is idempotent - calling it multiple times is safe.
#[specta::specta]
#[tauri::command]
pub fn initialize_shortcuts(caller: tauri::Window, app: AppHandle) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    // Check if already initialized
    if app.try_state::<ShortcutsInitialized>().is_some() {
        log::debug!("Shortcuts already initialized");
        return Ok(());
    }

    // Initialize shortcuts
    crate::shortcut::init_shortcuts(&app);

    // Mark as initialized
    app.manage(ShortcutsInitialized);

    log::info!("Shortcuts initialized successfully");
    Ok(())
}

/// Kōrero 1.43 (SEC-143-09): commands that change what runs on this computer
/// (install Ollama, download, test or switch a model) or read its hardware
/// belong to the main window. Without an app ACL manifest Tauri lets every
/// window call every app command, including the pill overlay and the pop-out
/// recorder, so check the caller here.
pub(crate) fn require_main_window(window: &tauri::Window) -> Result<(), String> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("This action is only available in the main Kōrero window.".to_string())
    }
}

/// Kōrero 1.58: commands any window may call. Each one only reads, or is one
/// the dictation overlay needs (Stop, Cancel, its settings, open Kōrero).
/// Every other command in `collect_commands!` must call
/// `require_main_window`; `main_window_guard_tests` enforces it.
#[cfg(test)]
pub(crate) const ANY_WINDOW_COMMANDS: &[&str] = &[
    // The overlay (src/overlay/RecordingOverlay.tsx, src/i18n/index.ts).
    "cancel_operation",
    "finish_active_recording",
    "undo_cancel_dictation",
    "get_app_settings",
    "show_main_window_command",
    // Reads that change nothing.
    "trigger_update_check",
    "get_available_typing_tools",
    "get_keyboard_implementation",
    "get_available_accelerators",
    "get_active_window_title",
    "meeting_dirs_info",
    "meeting_storage_usage",
    "is_portable",
    "get_app_dir_path",
    "get_default_settings",
    "get_log_dir_path",
    "check_apple_intelligence_available",
    "get_available_models",
    "get_model_info",
    "get_current_model",
    "get_transcription_model_status",
    "is_model_loading",
    "has_any_models_available",
    "has_any_models_or_downloads",
    "get_microphone_mode",
    "get_windows_microphone_permission_status",
    "get_available_microphones",
    "get_selected_microphone",
    "get_available_output_devices",
    "get_selected_output_device",
    "check_custom_sounds",
    "get_clamshell_microphone",
    "is_recording",
    "get_model_load_status",
    "meeting_list_recordings",
    "meeting_provider_is_local",
    "tts_engine_status",
    "tts_status",
    "meetings_store_load",
    "meeting_capture_devices",
    "meeting_recording_status",
    "ollama_status",
    "check_ollama_connection",
    "get_history_entries",
    "get_audio_file_path",
    "is_laptop",
];

#[cfg(test)]
mod main_window_guard_tests {
    use super::ANY_WINDOW_COMMANDS;
    use std::collections::BTreeMap;
    use std::path::Path;

    fn sources(dir: &Path, out: &mut BTreeMap<String, String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                sources(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap().replace("\r\n", "\n");
                out.insert(p.display().to_string(), text);
            }
        }
    }

    /// Names in `collect_commands![...]` in lib.rs, comments dropped.
    fn registered(lib: &str) -> Vec<String> {
        let start = lib.find("collect_commands![").unwrap() + "collect_commands![".len();
        let end = start + lib[start..].find("])").unwrap();
        lib[start..end]
            .lines()
            .map(|l| l.split("//").next().unwrap_or(""))
            .flat_map(|l| l.split(','))
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
            .map(|c| c.rsplit("::").next().unwrap().to_string())
            .collect()
    }

    /// The body of the `#[tauri::command]` fn called `name`.
    fn command_body<'a>(files: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
        let pats = [format!("fn {name}("), format!("fn {name}<")];
        for text in files.values() {
            for pat in &pats {
                let mut from = 0;
                while let Some(i) = text[from..].find(pat.as_str()) {
                    let at = from + i;
                    let before = &text[at.saturating_sub(200)..at];
                    if before.contains("#[tauri::command") {
                        let open = at + text[at..].find(" {\n").unwrap();
                        let close = open + text[open..].find("\n}").unwrap();
                        return Some(&text[open..close]);
                    }
                    from = at + pat.len();
                }
            }
        }
        None
    }

    #[test]
    fn every_state_changing_command_checks_the_calling_window() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = BTreeMap::new();
        sources(&src, &mut files);
        let lib = std::fs::read_to_string(src.join("lib.rs"))
            .unwrap()
            .replace("\r\n", "\n");
        let names = registered(&lib);
        assert!(names.len() > 150, "parsed only {} commands", names.len());
        let mut unguarded = Vec::new();
        for name in &names {
            let body = command_body(&files, name)
                .unwrap_or_else(|| panic!("no #[tauri::command] fn {name}"));
            let guarded = body.contains("require_main_window(&");
            let allowed = ANY_WINDOW_COMMANDS.contains(&name.as_str());
            if !guarded && !allowed {
                unguarded.push(name.clone());
            }
        }
        assert!(
            unguarded.is_empty(),
            "commands with no main-window check and not allow-listed: {unguarded:?}"
        );
        for a in ANY_WINDOW_COMMANDS {
            assert!(
                names.iter().any(|n| n == a),
                "allow-list names a command that isn't registered: {a}"
            );
        }
    }

    #[test]
    fn the_overlay_commands_stay_callable() {
        for c in [
            "cancel_operation",
            "finish_active_recording",
            "undo_cancel_dictation",
            "get_app_settings",
            "show_main_window_command",
        ] {
            assert!(ANY_WINDOW_COMMANDS.contains(&c), "{c}");
        }
    }
}
