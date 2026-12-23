use crate::input;
use crate::settings;
use crate::settings::OverlayPosition;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize};

#[cfg(not(target_os = "macos"))]
use log::debug;

#[cfg(not(target_os = "macos"))]
use tauri::WebviewWindowBuilder;

#[cfg(target_os = "macos")]
use tauri::WebviewUrl;

#[cfg(target_os = "macos")]
use tauri_nspanel::{tauri_panel, CollectionBehavior, PanelBuilder, PanelLevel};

#[cfg(target_os = "linux")]
use gtk_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

#[cfg(target_os = "linux")]
use std::env;

#[cfg(target_os = "macos")]
tauri_panel! {
    panel!(RecordingOverlayPanel {
        config: {
            can_become_key_window: false,
            is_floating_panel: true
        }
    })
}

// Korero (2026-08-26): 336x96, DERIVED from the CSS rather than asserted.
//
// The previous 320x64 came from a comment claiming a "32px shadow halo" that
// had never been measured. Rendered at the real window size with the real
// markup, the transcribing pill paints 222x84 - so 6px of halo was sliced off
// the top and 14px off the bottom, cutting a hard horizontal line through a
// glow meant to be a rounded halo, while 49px of unused width sat idle each
// side. The contract now has one source:
//
//     width  = pill max-width 280 + 2 * halo 28 = 336
//     height = pill height     40 + 2 * halo 28 =  96
//
// --pill-h and --halo in src/overlay/RecordingOverlay.css are the other end of
// it, and the `overlay-window-fits-the-halo` check pins both so they cannot
// drift apart again. Evidence, regenerable: docs\design-2026\overlay\ renders
// each state at the real window size and reports the painted alpha bounding box.
// CSS body{display:flex} centres the pill in the window.
const OVERLAY_WIDTH: f64 = 336.0;
const OVERLAY_HEIGHT: f64 = 96.0;

// Korero (2026-08-26): these are WINDOW offsets, and the window just grew 32px
// taller - which moves the pill 16px inside it. The bottom values are reduced
// by exactly that, so the pill lands where it does today rather than jumping.
// The top value goes to 0 rather than -12: matching today exactly would need a
// negative window Y, and 12px more clearance from the screen edge is the better
// trade. macOS keeps the pill clear of the menu bar at its current position.
#[cfg(target_os = "macos")]
const OVERLAY_TOP_OFFSET: f64 = 30.0;
#[cfg(any(target_os = "windows", target_os = "linux"))]
const OVERLAY_TOP_OFFSET: f64 = 0.0;

#[cfg(target_os = "macos")]
const OVERLAY_BOTTOM_OFFSET: f64 = 0.0;

#[cfg(any(target_os = "windows", target_os = "linux"))]
const OVERLAY_BOTTOM_OFFSET: f64 = 24.0;

#[cfg(target_os = "linux")]
fn update_gtk_layer_shell_anchors(overlay_window: &tauri::webview::WebviewWindow) {
    let window_clone = overlay_window.clone();
    let _ = overlay_window.run_on_main_thread(move || {
        // Try to get the GTK window from the Tauri webview
        if let Ok(gtk_window) = window_clone.gtk_window() {
            let settings = settings::get_settings(window_clone.app_handle());
            match settings.overlay_position {
                OverlayPosition::Top => {
                    gtk_window.set_anchor(Edge::Top, true);
                    gtk_window.set_anchor(Edge::Bottom, false);
                }
                OverlayPosition::Bottom | OverlayPosition::None => {
                    gtk_window.set_anchor(Edge::Bottom, true);
                    gtk_window.set_anchor(Edge::Top, false);
                }
            }
        }
    });
}

/// Returns true when the environment variable is set to a truthy value
/// (e.g. "1", "true", "yes", "on").
/// "0", "false", "no", "off" and empty string are treated as falsy (case-insensitive).
/// Returns false when the variable is not set.
#[cfg(target_os = "linux")]
fn env_flag_enabled(name: &str) -> bool {
    match env::var(name) {
        Ok(v) => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "no" | "off"
        ),
        Err(_) => false,
    }
}

/// Initializes GTK layer shell for Linux overlay window
/// Returns true if layer shell was successfully initialized, false otherwise
#[cfg(target_os = "linux")]
fn init_gtk_layer_shell(overlay_window: &tauri::webview::WebviewWindow) -> bool {
    if env_flag_enabled("HANDY_NO_GTK_LAYER_SHELL") {
        debug!("Skipping GTK layer shell init (HANDY_NO_GTK_LAYER_SHELL is enabled)");
        return false;
    }

    if !gtk_layer_shell::is_supported() {
        return false;
    }

    // Try to get the GTK window from the Tauri webview
    if let Ok(gtk_window) = overlay_window.gtk_window() {
        // Initialize layer shell
        gtk_window.init_layer_shell();
        gtk_window.set_layer(Layer::Overlay);
        gtk_window.set_keyboard_mode(KeyboardMode::None);
        gtk_window.set_exclusive_zone(0);

        update_gtk_layer_shell_anchors(overlay_window);

        return true;
    }
    false
}

/// Forces a window to be topmost using Win32 API (Windows only)
/// This is more reliable than Tauri's set_always_on_top which can be overridden
#[cfg(target_os = "windows")]
fn force_overlay_topmost(overlay_window: &tauri::webview::WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    };

    // Clone because run_on_main_thread takes 'static
    let overlay_clone = overlay_window.clone();

    // Make sure the Win32 call happens on the UI thread
    let _ = overlay_clone.clone().run_on_main_thread(move || {
        if let Ok(hwnd) = overlay_clone.hwnd() {
            unsafe {
                // Force Z-order: make this window topmost without changing size/pos or stealing focus
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    });
}

fn get_monitor_with_cursor(app_handle: &AppHandle) -> Option<tauri::Monitor> {
    if let Some(mouse_location) = input::get_cursor_position(app_handle) {
        if let Ok(monitors) = app_handle.available_monitors() {
            for monitor in monitors {
                // Tauri's monitor position/size are physical pixels, but enigo
                // may return logical coordinates (confirmed on macOS via
                // NSEvent::mouseLocation; on Windows, GetCursorPos behavior
                // depends on the process DPI-awareness context). Dividing by
                // scale_factor normalizes to logical, which is safe regardless:
                // if enigo returns logical it matches directly, and if it returns
                // physical on a scale=1 monitor the division is a no-op.
                let scale = monitor.scale_factor();
                let pos = PhysicalPosition::new(
                    (monitor.position().x as f64 / scale) as i32,
                    (monitor.position().y as f64 / scale) as i32,
                );
                let size = PhysicalSize::new(
                    (monitor.size().width as f64 / scale) as u32,
                    (monitor.size().height as f64 / scale) as u32,
                );
                if is_mouse_within_monitor(mouse_location, &pos, &size) {
                    return Some(monitor);
                }
            }
        }
    }

    app_handle.primary_monitor().ok().flatten()
}

fn is_mouse_within_monitor(
    mouse_pos: (i32, i32),
    monitor_pos: &PhysicalPosition<i32>,
    monitor_size: &PhysicalSize<u32>,
) -> bool {
    let (mouse_x, mouse_y) = mouse_pos;
    let PhysicalPosition {
        x: monitor_x,
        y: monitor_y,
    } = *monitor_pos;
    let PhysicalSize {
        width: monitor_width,
        height: monitor_height,
    } = *monitor_size;

    mouse_x >= monitor_x
        && mouse_x < (monitor_x + monitor_width as i32)
        && mouse_y >= monitor_y
        && mouse_y < (monitor_y + monitor_height as i32)
}

/// Returns overlay position in logical coordinates (points on macOS).
///
/// Uses monitor position/size directly rather than work_area(), which can
/// return incorrect coordinates on macOS for monitors with negative positions.
/// The per-platform OVERLAY_TOP_OFFSET / OVERLAY_BOTTOM_OFFSET constants
/// already account for system chrome (menu bar, taskbar).
///
/// We must use LogicalPosition (not PhysicalPosition) because Tauri/tao
/// converts PhysicalPosition using the scale factor of the monitor the window
/// is *currently* on, which is wrong when moving cross-monitor.
fn calculate_overlay_position(app_handle: &AppHandle) -> Option<(f64, f64)> {
    let monitor = get_monitor_with_cursor(app_handle)?;
    let scale = monitor.scale_factor();
    let monitor_x = monitor.position().x as f64 / scale;
    let monitor_y = monitor.position().y as f64 / scale;
    let monitor_width = monitor.size().width as f64 / scale;
    let monitor_height = monitor.size().height as f64 / scale;

    let settings = settings::get_settings(app_handle);

    let x = monitor_x + (monitor_width - OVERLAY_WIDTH) / 2.0;
    #[cfg_attr(target_os = "macos", allow(unused_mut))]
    let mut y = match settings.overlay_position {
        OverlayPosition::Top => monitor_y + OVERLAY_TOP_OFFSET,
        OverlayPosition::Bottom | OverlayPosition::None => {
            monitor_y + monitor_height - OVERLAY_HEIGHT - OVERLAY_BOTTOM_OFFSET
        }
    };

    // korero-overlay-work-area-clamp (2026-08-26): keep the whole window inside
    // the work area. The maths above measures from the FULL monitor, so on
    // Windows the bottom of the window sits underneath the taskbar - which is
    // opaque and always-on-top, so it ate the bottom of the pill's halo on top
    // of the clipping the window was already doing.
    //
    // Deliberately a CLAMP rather than a rewrite: it can only pull the window
    // back into view, never move it somewhere new, and it is a no-op when there
    // is no taskbar on that edge (auto-hidden, or docked left/right). Taskbar
    // height is not guessed anywhere - the OS reports where the chrome is.
    //
    // macOS keeps monitor-based maths: work_area() there returns wrong
    // coordinates for monitors at negative positions, which is the documented
    // reason this function avoids it in the first place.
    #[cfg(not(target_os = "macos"))]
    {
        let area = monitor.work_area();
        let work_top = area.position.y as f64 / scale;
        let work_bottom = work_top + (area.size.height as f64 / scale);
        if y + OVERLAY_HEIGHT > work_bottom {
            y = work_bottom - OVERLAY_HEIGHT;
        }
        if y < work_top {
            y = work_top;
        }
    }

    Some((x, y))
}

/// Creates the recording overlay window and keeps it hidden by default
#[cfg(not(target_os = "macos"))]
pub fn create_recording_overlay(app_handle: &AppHandle) {
    // On Linux (Wayland), monitor detection often fails, but we don't need exact coordinates
    // for Layer Shell as we use anchors. On other platforms, we require a monitor.
    #[cfg(not(target_os = "linux"))]
    {
        let position = calculate_overlay_position(app_handle);
        if position.is_none() {
            debug!("Failed to determine overlay position, not creating overlay window");
            return;
        }
    }

    // Position starts unset â€” update_overlay_position() sets the correct
    // LogicalPosition before the overlay is shown.
    let mut builder = WebviewWindowBuilder::new(
        app_handle,
        "recording_overlay",
        tauri::WebviewUrl::App("src/overlay/index.html".into()),
    )
    .title("Recording")
    .resizable(false)
    .inner_size(OVERLAY_WIDTH, OVERLAY_HEIGHT)
    .shadow(false)
    .maximizable(false)
    .minimizable(false)
    .closable(false)
    .accept_first_mouse(true)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .transparent(true)
    // Korero (v1.2.0): WebView2 on Windows renders a dark background rectangle
    // behind the pill even with transparent(true) set on the Tauri window.
    // CSS backdrop-filter removal (v1.1.0) fixed the blur artefact but WebView2
    // still paints its own default background. Explicit Color(0,0,0,0) tells
    // WebView2 to use a fully transparent background, eliminating the square
    // artifact visible on the left side of the overlay pill.
    .background_color(tauri::utils::config::Color(0, 0, 0, 0))
    .focused(false)
    // Kōrero 1.60 (B-159-05): never the active window, not even when a button on it is
    // clicked. Clicking Stop used to move the keyboard to the pill, so the words were
    // pasted into the pill or only copied. WS_EX_NOACTIVATE on Windows.
    .focusable(false)
    .visible(false);

    if let Some(data_dir) = crate::portable::data_dir() {
        builder = builder.data_directory(data_dir.join("webview"));
    }

    #[allow(unused_variables)]
    match builder.build() {
        Ok(window) => {
            #[cfg(target_os = "linux")]
            {
                // Try to initialize GTK layer shell, ignore errors if compositor doesn't support it
                if init_gtk_layer_shell(&window) {
                    debug!("GTK layer shell initialized for overlay window");
                } else {
                    debug!("GTK layer shell not available, falling back to regular window");
                }
            }

            debug!("Recording overlay window created successfully (hidden)");
        }
        Err(e) => {
            debug!("Failed to create recording overlay window: {}", e);
        }
    }
}

/// Creates the recording overlay panel and keeps it hidden by default (macOS)
#[cfg(target_os = "macos")]
pub fn create_recording_overlay(app_handle: &AppHandle) {
    if let Some((x, y)) = calculate_overlay_position(app_handle) {
        // PanelBuilder creates a Tauri window then converts it to NSPanel.
        // The window remains registered, so get_webview_window() still works.
        match PanelBuilder::<_, RecordingOverlayPanel>::new(app_handle, "recording_overlay")
            .url(WebviewUrl::App("src/overlay/index.html".into()))
            .title("Recording")
            .position(tauri::Position::Logical(tauri::LogicalPosition { x, y }))
            .level(PanelLevel::Status)
            .size(tauri::Size::Logical(tauri::LogicalSize {
                width: OVERLAY_WIDTH,
                height: OVERLAY_HEIGHT,
            }))
            .has_shadow(false)
            .transparent(true)
            .no_activate(true)
            .corner_radius(0.0)
            .with_window(|w| w.decorations(false).transparent(true))
            .collection_behavior(
                CollectionBehavior::new()
                    .can_join_all_spaces()
                    .full_screen_auxiliary(),
            )
            .build()
        {
            Ok(panel) => {
                let _ = panel.hide();
            }
            Err(e) => {
                log::error!("Failed to create recording overlay panel: {}", e);
            }
        }
    }
}

/// Kōrero 1.42: bumped on every show and hide, so a notice that hides itself
/// later can tell whether anything else has used the pill in the meantime.
static OVERLAY_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn bump_overlay_generation() -> u64 {
    OVERLAY_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
}

fn show_overlay_state(app_handle: &AppHandle, state: &str) {
    bump_overlay_generation();
    // Check if overlay should be shown based on position setting
    let settings = settings::get_settings(app_handle);
    if settings.overlay_position == OverlayPosition::None {
        return;
    }

    update_overlay_position(app_handle);

    if let Some(overlay_window) = app_handle.get_webview_window("recording_overlay") {
        let _ = overlay_window.show();

        // On Windows, aggressively re-assert "topmost" in the native Z-order after showing
        #[cfg(target_os = "windows")]
        force_overlay_topmost(&overlay_window);

        let _ = overlay_window.emit("show-overlay", state);
    }
}

/// Shows the recording overlay window with fade-in animation
pub fn show_recording_overlay(app_handle: &AppHandle) {
    show_overlay_state(app_handle, "recording");
}

/// Shows the transcribing overlay window
///
/// Kōrero 1.61: says whether the speech model is still loading first, so the
/// pill can say "Getting ready…" for that wait (up to 15 s on Legion) rather
/// than "Transcribing…". The pill changes over when the model has loaded.
pub fn show_transcribing_overlay(app_handle: &AppHandle) {
    let loading = app_handle
        .try_state::<std::sync::Arc<crate::managers::transcription::TranscriptionManager>>()
        .is_some_and(|tm| !tm.is_model_loaded());
    let _ = app_handle.emit_to("recording_overlay", "overlay-model-loading", loading);
    show_overlay_state(app_handle, "transcribing");
}

/// Kōrero 1.61: how long the pill shows the tick after the words are in.
pub const DONE_MS: u64 = 900;

/// Kōrero 1.61: the words are in. A tick and the word count for under a second,
/// then the pill hides itself. The pill never takes the focus, so this cannot
/// take it from the window the words went into.
pub fn show_overlay_done(app_handle: &AppHandle, words: usize) {
    let _ = app_handle.emit_to("recording_overlay", "overlay-words", words);
    show_overlay_notice(app_handle, "done", DONE_MS);
}

/// Shows the processing overlay window.
///
/// Kōrero 1.42: with the name of the prompt being used, so the pill can say
/// "Cleaning up · Client email". Sent before the state so it is in place
/// when the pill appears; `None` shows the plain "Processing…" label.
pub fn show_processing_overlay(app_handle: &AppHandle, prompt_name: Option<String>) {
    if let Some(overlay_window) = app_handle.get_webview_window("recording_overlay") {
        let _ = overlay_window.emit("overlay-prompt", prompt_name);
    }
    show_overlay_state(app_handle, "processing");
}

/// Kōrero 1.60: name the microphone on the recording pill for a few seconds.
pub fn show_microphone_on_pill(app_handle: &AppHandle, name: &str) {
    if let Some(overlay_window) = app_handle.get_webview_window("recording_overlay") {
        let _ = overlay_window.emit("overlay-microphone", name);
    }
}

/// Kōrero 1.42: a short notice on the pill, which then hides itself.
///
/// The pill is the one part of Kōrero you can see while dictating; the main
/// window is usually hidden in the tray. So a dictation that could not be
/// pasted, or could not start, says so here as well as in the main window.
/// `kind` is the overlay state ("notice-paste-copied", "notice-no-mic",
/// "notice-mic-denied", "notice-cleanup-late"). If anything else shows or hides the pill before
/// `hide_after_ms` is up, the notice leaves it alone.
pub fn show_overlay_notice(app_handle: &AppHandle, kind: &str, hide_after_ms: u64) {
    show_overlay_state(app_handle, kind);
    let generation = OVERLAY_GENERATION.load(std::sync::atomic::Ordering::SeqCst);
    let app = app_handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(hide_after_ms));
        if OVERLAY_GENERATION.load(std::sync::atomic::Ordering::SeqCst) == generation {
            hide_recording_overlay(&app);
        }
    });
}

/// Updates the overlay window position based on current settings
pub fn update_overlay_position(app_handle: &AppHandle) {
    if let Some(overlay_window) = app_handle.get_webview_window("recording_overlay") {
        #[cfg(target_os = "linux")]
        {
            update_gtk_layer_shell_anchors(&overlay_window);
        }

        if let Some((x, y)) = calculate_overlay_position(app_handle) {
            let _ = overlay_window
                .set_position(tauri::Position::Logical(tauri::LogicalPosition { x, y }));
        }
    }
}

/// Hides the recording overlay window with fade-out animation
pub fn hide_recording_overlay(app_handle: &AppHandle) {
    let generation = bump_overlay_generation();
    // Always hide the overlay regardless of settings - if setting was changed while recording,
    // we still want to hide it properly
    if let Some(overlay_window) = app_handle.get_webview_window("recording_overlay") {
        // Emit event to trigger fade-out animation
        let _ = overlay_window.emit("hide-overlay", ());
        // Hide the window after a short delay to allow animation to complete
        let window_clone = overlay_window.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            // Kōrero 1.42: unless the pill was shown again inside those 300 ms
            // (a new dictation, or a notice replacing the pill), which would
            // otherwise be hidden out from under it.
            if OVERLAY_GENERATION.load(std::sync::atomic::Ordering::SeqCst) == generation {
                let _ = window_clone.hide();
            }
        });
    }
}

pub fn emit_levels(app_handle: &AppHandle, levels: &Vec<f32>) {
    // Kōrero 1.61: only the pill shows the sound meter, so send it there alone.
    // Before 1.61 this sent every level twice to every window (`emit` on a
    // window still goes to all of them), about 90 levels a second at 48 kHz.
    let _ = app_handle.emit_to("recording_overlay", "mic-level", levels);
}
