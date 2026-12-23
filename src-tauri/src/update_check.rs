//! Kōrero (v1.16.0): startup update notification.
//!
//! NOTIFY-ONLY by design: checks the fork's GitHub releases once at startup
//! and emits an event the UI turns into a toast linking the release page.
//! Works for both the installed and the portable edition, needs no signing
//! keys, and can never install anything by itself.
//!
//! v1.18.0: the deferral above is RESOLVED — tauri-plugin-updater is back,
//! pointed exclusively at nkeating-cmd/korero (latest.json endpoint in
//! tauri.conf.json), artifacts minisign-signed. The notify flow below stays
//! as the discovery surface; `install_update` does the one-click install.
//! The fork-safety property is preserved: both the notify check AND the
//! updater endpoint only ever see the fork repo, never upstream Handy.
//!
//! Kōrero 1.55: AUTO-INSTALL WHEN IDLE. The toast alone left machines behind:
//! it shows for 15 s once per start, so a missed toast meant no update until
//! the next restart (yoga-26 sat on a 20 Nov build until 3 Dec). Now
//! `spawn_auto_update` checks at start and every 6 hours, downloads and
//! verifies a signed update straight away, and installs it only once Kōrero
//! is idle (no dictation, meeting, notes, local-AI download) AND nobody has
//! touched the keyboard or mouse for 10 minutes. After the restart the app
//! says which version it moved to. The "Check for updates" setting turns this
//! off; the portable edition never installs by itself.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

/// Kōrero (v1.18.0): one-click update install, called from the update toast.
/// Uses the updater plugin (endpoint + pubkey from tauri.conf.json): checks,
/// downloads, verifies the minisign signature, installs, then restarts the
/// app. Any failure returns Err so the UI can fall back to opening the
/// release page for a manual download.
///
/// Kōrero 1.58: the Install button used to restart the app whatever it was
/// doing, so a click during a meeting cut the meeting off. It now asks the same
/// question as the automatic install (`app_busy`) before downloading and again
/// once the download is done, since a meeting can start while it downloads.
#[tauri::command]
#[specta::specta]
pub async fn install_update(caller: tauri::Window, app: AppHandle) -> Result<(), String> {
    crate::commands::require_main_window(&caller)?;
    use tauri_plugin_updater::UpdaterExt;

    install_allowed(app_busy(&app))?;
    let updater = app.updater().map_err(|e| format!("updater init: {e}"))?;
    let update = updater
        .check()
        .await
        .map_err(|e| format!("update check: {e}"))?
        .ok_or_else(|| "No update available.".to_string())?;

    // `download` verifies the signature, as in the automatic path.
    let bytes = update
        .download(|_chunk, _total| {}, || {})
        .await
        .map_err(|e| format!("download: {e}"))?;

    install_allowed(app_busy(&app))?;
    update.install(bytes).map_err(|e| format!("install: {e}"))?;

    // NSIS install succeeded; relaunch into the new version.
    app.restart();
}

/// The error the Install button gets while Kōrero is busy. The frontend
/// matches this exact text and shows its own translated message.
pub const INSTALL_BUSY: &str = "Kōrero is still working";

/// Kōrero 1.58: the one busy rule for installing, shared by the Install button
/// and the automatic install.
fn install_allowed(busy: bool) -> Result<(), String> {
    if busy {
        Err(INSTALL_BUSY.to_string())
    } else {
        Ok(())
    }
}

const RELEASES_API: &str = "https://api.github.com/repos/nkeating-cmd/korero/releases/latest";
const RELEASES_PAGE: &str = "https://github.com/nkeating-cmd/korero/releases/latest";

#[derive(Serialize, Clone)]
struct UpdateAvailable {
    version: String,
    url: String,
}

/// Spawned from setup. Silent on every failure path — an update nudge must
/// never affect startup (offline, rate-limited, no releases yet, etc.).
pub fn spawn_update_check(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        // Let the webview finish mounting its listeners before emitting, and
        // keep the network request off the startup critical path.
        let _ = tauri::async_runtime::spawn_blocking(|| {
            std::thread::sleep(std::time::Duration::from_secs(8))
        })
        .await;

        let Ok(client) = reqwest::Client::builder()
            .user_agent(concat!("korero/", env!("CARGO_PKG_VERSION")))
            .build()
        else {
            return;
        };
        let Ok(resp) = client.get(RELEASES_API).send().await else {
            return;
        };
        if !resp.status().is_success() {
            return;
        }
        let Ok(json) = resp.json::<serde_json::Value>().await else {
            return;
        };
        let Some(tag) = json.get("tag_name").and_then(|v| v.as_str()) else {
            return;
        };
        let latest = tag.trim_start_matches('v').trim_start_matches('V');
        if is_newer(latest, env!("CARGO_PKG_VERSION")) {
            let url = json
                .get("html_url")
                .and_then(|v| v.as_str())
                .unwrap_or(RELEASES_PAGE)
                .to_string();
            log::info!(
                "Update available: v{latest} (running v{})",
                env!("CARGO_PKG_VERSION")
            );
            let _ = app.emit(
                "korero://update-available",
                UpdateAvailable {
                    version: latest.to_string(),
                    url,
                },
            );
        }
    });
}

/// Numeric dotted-version comparison; non-digit suffixes are ignored.
/// True only when `latest` is strictly newer than `current`.
fn is_newer(latest: &str, current: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.split('.')
            .map(|p| {
                p.chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect()
    };
    let l = parse(latest);
    let c = parse(current);
    for i in 0..l.len().max(c.len()) {
        let a = l.get(i).copied().unwrap_or(0);
        let b = c.get(i).copied().unwrap_or(0);
        if a != b {
            return a > b;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Kōrero 1.55: silent auto-install when idle.
// ---------------------------------------------------------------------------

/// How often a running Kōrero looks for a new release after the first check.
const RECHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How often a downloaded update looks again for an idle moment.
const IDLE_POLL: Duration = Duration::from_secs(30);
/// Quiet time (no Kōrero work, no keyboard or mouse) before installing.
const DEFAULT_IDLE: Duration = Duration::from_secs(10 * 60);
/// First check: after the notify check, off the startup path.
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(60);
/// Written just before installing, read after the restart.
const MARKER_FILE: &str = "auto-update.json";

/// Long-running work that a restart would lose (meeting transcription,
/// notes, audio briefs). Held through `BusyGuard`.
static BUSY: AtomicUsize = AtomicUsize::new(0);

/// Hold one of these for the length of any job a restart would cut short.
/// The auto-updater never installs while one is alive.
pub struct BusyGuard(());

impl BusyGuard {
    pub fn new() -> Self {
        BUSY.fetch_add(1, Ordering::SeqCst);
        BusyGuard(())
    }
}

impl Default for BusyGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct UpdateMarker {
    from: String,
    to: String,
}

#[derive(Serialize, Clone)]
struct Updated {
    from: String,
    version: String,
}

/// Quiet time needed before installing. `KORERO_UPDATE_IDLE_SECS` shortens it
/// for testing an update end to end; it is never set in normal use.
fn idle_needed() -> Duration {
    std::env::var("KORERO_UPDATE_IDLE_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or(DEFAULT_IDLE)
}

/// True while Kōrero is doing something a restart would interrupt.
fn app_busy(app: &AppHandle) -> bool {
    BUSY.load(Ordering::SeqCst) > 0
        || crate::meeting::is_meeting_active()
        || crate::commands::audio::is_recording(app.clone())
        || crate::local_runtime::is_installing()
        || crate::commands::ollama::is_pull_active()
}

/// How long since the last keyboard or mouse input anywhere on the computer.
/// `None` where the platform can't say; the app-quiet timer then decides alone.
#[cfg(windows)]
fn user_idle_for() -> Option<Duration> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` is a properly sized, initialised LASTINPUTINFO.
    let ok = unsafe { GetLastInputInfo(&mut info) };
    if ok == 0 {
        return None;
    }
    // SAFETY: no arguments; reads the system tick count.
    let now = unsafe { GetTickCount() };
    // Both wrap at ~49.7 days; wrapping_sub keeps the difference right.
    Some(Duration::from_millis(u64::from(
        now.wrapping_sub(info.dwTime),
    )))
}

#[cfg(not(windows))]
fn user_idle_for() -> Option<Duration> {
    None
}

/// The install decision, kept pure so it can be tested.
fn ready_to_install(
    busy: bool,
    app_quiet: Duration,
    user_idle: Option<Duration>,
    needed: Duration,
) -> bool {
    !busy && app_quiet >= needed && user_idle.is_none_or(|idle| idle >= needed)
}

fn marker_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    crate::portable::app_data_dir(app)
        .ok()
        .map(|d| d.join(MARKER_FILE))
}

/// After a restart: if the last run installed an update, say so once.
fn announce_completed_update(app: &AppHandle) {
    let Some(path) = marker_path(app) else { return };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let _ = std::fs::remove_file(&path);
    let Ok(marker) = serde_json::from_str::<UpdateMarker>(&text) else {
        return;
    };
    let current = env!("CARGO_PKG_VERSION");
    if marker.to == current {
        log::info!("Auto-update completed: v{} -> v{current}", marker.from);
        let _ = app.emit(
            "korero://updated",
            Updated {
                from: marker.from,
                version: current.to_string(),
            },
        );
    } else {
        log::warn!(
            "Auto-update to v{} did not take: still running v{current}",
            marker.to
        );
    }
}

fn updates_wanted(app: &AppHandle) -> bool {
    crate::settings::get_settings(app).update_checks_enabled
        && !crate::portable::is_portable()
        && !managed_by_organisation()
}

/// Kōrero 1.55: the machine-wide policy an organisation's IT sets to keep
/// Kōrero from installing updates by itself (they deploy versions centrally):
///
/// `HKLM\SOFTWARE\Policies\KYT\Korero`, DWORD `DisableAutoInstall` = 1
///
/// Only the silent install is turned off. The "update available" notice and
/// the Install button stay, so a person can still update by hand where IT
/// allows it. A missing key or any other value leaves auto-install on.
pub fn managed_by_organisation() -> bool {
    policy_disables_auto_install(read_policy_dword("DisableAutoInstall"))
}

/// Pure half of the policy check, for tests.
fn policy_disables_auto_install(value: Option<u32>) -> bool {
    value == Some(1)
}

#[cfg(windows)]
fn read_policy_dword(name: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let key = wide(r"SOFTWARE\Policies\KYT\Korero");
    let value = wide(name);
    let mut data: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: both strings are NUL-terminated UTF-16 that outlive the call;
    // `data` and `size` describe a writable 4-byte buffer.
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    (rc == 0).then_some(data)
}

#[cfg(not(windows))]
fn read_policy_dword(_name: &str) -> Option<u32> {
    None
}

/// Spawned from setup next to `spawn_update_check`. Never blocks startup and
/// never surfaces an error: a failed round simply waits for the next one.
pub fn spawn_auto_update(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(8)).await;
        announce_completed_update(&app);
        tokio::time::sleep(FIRST_CHECK_AFTER).await;
        loop {
            if updates_wanted(&app) {
                if let Err(e) = auto_update_round(&app).await {
                    log::warn!("Auto-update: {e}");
                }
            }
            tokio::time::sleep(RECHECK_EVERY).await;
        }
    });
}

/// One round: check, download and verify, wait for an idle moment, install.
/// On Windows `install` hands over to the installer and this process exits;
/// the installer starts the new version.
async fn auto_update_round(app: &AppHandle) -> Result<(), String> {
    use tauri_plugin_updater::UpdaterExt;

    let updater = app.updater().map_err(|e| format!("updater init: {e}"))?;
    let Some(update) = updater.check().await.map_err(|e| format!("check: {e}"))? else {
        log::debug!("Auto-update: up to date");
        return Ok(());
    };
    let from = env!("CARGO_PKG_VERSION").to_string();
    let to = update.version.clone();
    log::info!("Auto-update: v{to} found (running v{from}); downloading");

    // `download` verifies the minisign signature against the pubkey in
    // tauri.conf.json and fails on a mismatch, so nothing unsigned installs.
    let bytes = update
        .download(|_chunk, _total| {}, || {})
        .await
        .map_err(|e| format!("download: {e}"))?;
    log::info!("Auto-update: v{to} downloaded and verified; waiting until idle");

    let needed = idle_needed();
    let mut quiet_since = Instant::now();
    loop {
        if !updates_wanted(app) {
            log::info!("Auto-update: turned off while waiting; v{to} not installed");
            return Ok(());
        }
        let busy = app_busy(app);
        if busy {
            quiet_since = Instant::now();
        }
        if ready_to_install(busy, quiet_since.elapsed(), user_idle_for(), needed) {
            break;
        }
        tokio::time::sleep(IDLE_POLL).await;
    }

    if let Some(path) = marker_path(app) {
        let marker = UpdateMarker {
            from: from.clone(),
            to: to.clone(),
        };
        if let Ok(json) = serde_json::to_string(&marker) {
            let _ = std::fs::write(path, json);
        }
    }
    log::info!("Auto-update: idle; installing v{to} (from v{from})");
    update.install(bytes).map_err(|e| format!("install: {e}"))?;
    // Reached on platforms where install doesn't exit the process.
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEN_MIN: Duration = Duration::from_secs(600);

    /// Kōrero 1.60 (B-158-04): `latest.json` isn't signed, so it could call an old,
    /// properly signed installer a new version. The version inside the signature has to
    /// match. Releases from 1.58.0 carry one; anything older is refused.
    #[test]
    fn an_old_release_can_not_be_offered_as_a_new_one() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater: tauri_plugin_updater::Config =
            serde_json::from_value(conf["plugins"]["updater"].clone()).unwrap();
        assert!(updater.require_signed_version);
        assert!(!updater.allow_downgrades);
    }

    #[test]
    fn only_a_policy_value_of_one_turns_auto_install_off() {
        assert!(policy_disables_auto_install(Some(1)));
        assert!(!policy_disables_auto_install(Some(0)));
        assert!(!policy_disables_auto_install(Some(2)));
        assert!(!policy_disables_auto_install(None));
        // Off Windows there is no policy store, so nothing is managed.
        #[cfg(not(windows))]
        assert!(!managed_by_organisation());
    }

    #[test]
    fn installs_only_when_quiet_long_enough() {
        assert!(ready_to_install(false, TEN_MIN, Some(TEN_MIN), TEN_MIN));
        assert!(!ready_to_install(
            false,
            TEN_MIN - Duration::from_secs(1),
            Some(TEN_MIN),
            TEN_MIN
        ));
    }

    #[test]
    fn never_installs_while_busy() {
        assert!(!ready_to_install(
            true,
            TEN_MIN * 6,
            Some(TEN_MIN * 6),
            TEN_MIN
        ));
    }

    #[test]
    fn waits_for_the_person_to_step_away() {
        assert!(!ready_to_install(
            false,
            TEN_MIN,
            Some(Duration::from_secs(30)),
            TEN_MIN
        ));
    }

    #[test]
    fn unknown_user_idle_falls_back_to_app_quiet() {
        assert!(ready_to_install(false, TEN_MIN, None, TEN_MIN));
    }

    #[test]
    fn busy_guard_counts_and_releases() {
        let before = BUSY.load(Ordering::SeqCst);
        {
            let _a = BusyGuard::new();
            let _b = BusyGuard::new();
            assert_eq!(BUSY.load(Ordering::SeqCst), before + 2);
        }
        assert_eq!(BUSY.load(Ordering::SeqCst), before);

        // Kōrero 1.59: the rebuild after a meeting counts too. In this test, not its
        // own: the counter is shared and tests run side by side.
        let run = crate::diarise::RunGuard::claim().unwrap();
        assert_eq!(BUSY.load(Ordering::SeqCst), before + 1);
        assert!(crate::diarise::RunGuard::claim().is_err(), "one at a time");
        drop(run);
        assert_eq!(BUSY.load(Ordering::SeqCst), before);
        let again = crate::diarise::RunGuard::claim();
        assert!(again.is_ok());
        drop(again);

        // And all three commands go through it.
        let src = include_str!("diarise.rs").replace("\r\n", "\n");
        for f in ["meeting_separate_speakers", "meeting_room_transcript", "meeting_call_transcript"] {
            let body = &src[src.find(&format!("pub async fn {f}(")).unwrap()..];
            let body = &body[..body.find("\n}\n").unwrap()];
            assert!(body.contains("let _running = RunGuard::claim()?;"), "{f}");
        }
    }

    #[test]
    fn manual_install_refused_while_busy() {
        assert_eq!(install_allowed(true), Err(INSTALL_BUSY.to_string()));
        assert_eq!(INSTALL_BUSY, "Kōrero is still working");
        assert_eq!(install_allowed(false), Ok(()));
    }

    /// The Install button checks before the download and again before it
    /// installs: a meeting can start while the download runs.
    #[test]
    fn manual_install_checks_busy_before_and_after_download() {
        let src = include_str!("update_check.rs");
        let start = src.find("pub async fn install_update").unwrap();
        let end = start + src[start..].find("\n}").unwrap();
        let body = &src[start..end];
        let guard = "install_allowed(app_busy(&app))?;";
        let first = body.find(guard).expect("guard before the download");
        let download = body.find(".download(").expect("download step");
        let second = body.rfind(guard).unwrap();
        let install = body.find(".install(").expect("install step");
        assert!(first < download, "busy check must come before the download");
        assert!(
            download < second && second < install,
            "busy check must follow the download"
        );
        assert!(!body.contains("download_and_install"));
    }

    #[test]
    fn marker_round_trips() {
        let m = UpdateMarker {
            from: "1.54.0".into(),
            to: "1.55.0".into(),
        };
        let back: UpdateMarker = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(back, m);
    }
}
