//! Application orchestration: status item, hotkeys, capture → OCR → clipboard.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{App, AsyncApp, Global};
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSModalResponseOK, NSOpenPanel, NSWorkspace,
};
use objc2_foundation::{NSString, NSURL};

use crate::history::{CaptureKind, History};
use crate::i18n;
use crate::platform::{
    self, CaptureMode, CaptureOutcome, CapturedImage, HotkeyAction, HudKind, MenuCommand,
    OverlaySession, SelectionRect,
};
use crate::settings::{AppSettings, Hotkey};
use crate::ui;

/// Delay after startup before silently warming up Apple Vision on a background thread.
const VISION_WARMUP_DELAY: Duration = Duration::from_millis(1500);

/// Prevents duplicate concurrent pre-overlay screen captures when a hotkey is
/// pressed rapidly while Freeze-Screen snapshot capture is already in flight.
static FREEZE_CAPTURE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

pub struct SharedState {
    pub settings: AppSettings,
    pub history: History,
    pub last_selection: Option<SelectionRect>,
    pub additive_buffer: String,
}

#[derive(Clone)]
pub struct AppHandle {
    pub state: Arc<Mutex<SharedState>>,
    overlay_tx: async_channel::Sender<CaptureOutcome>,
}

impl Global for AppHandle {}

impl AppHandle {
    fn settings(&self) -> AppSettings {
        self.state.lock().unwrap().settings.clone()
    }

    fn locale(&self) -> i18n::Locale {
        i18n::resolve_locale(self.state.lock().unwrap().settings.ui_language)
    }
}

pub fn start(cx: &mut App) {
    let mtm = MainThreadMarker::new().expect("GPUI runs on the main thread");
    // Menu-bar only, also when launched as a bare binary without Info.plist.
    NSApplication::sharedApplication(mtm)
        .setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let (overlay_tx, overlay_rx) = async_channel::unbounded();
    let handle = AppHandle {
        state: Arc::new(Mutex::new(SharedState {
            settings: AppSettings::load(),
            history: History::load(),
            last_selection: None,
            additive_buffer: String::new(),
        })),
        overlay_tx,
    };
    cx.set_global(handle.clone());
    cx.on_app_quit(|_| {
        // Wait for enqueued atomic saves before AppKit exits.
        History::flush_pending_saves();
        std::future::ready(())
    })
    .detach();

    let (menu_rx, hotkey_rx) = {
        let state_for_menu = handle.state.clone();
        let menu_rx = platform::StatusItem::install(move || {
            let st = state_for_menu.lock().unwrap();
            (st.settings.clone(), st.history.entries.clone())
        });
        let st = handle.state.lock().unwrap();
        let hub = platform::HotkeyHub::install();
        register_hotkeys(&st.settings);
        (menu_rx, hub.rx)
    };

    if !platform::has_screen_recording() {
        // Triggers the one-time system prompt so the app appears in System Settings.
        platform::request_screen_recording();
    }

    let h = handle.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(cmd) = menu_rx.recv().await {
            cx.update(|cx| dispatch_menu(cmd, &h, cx));
        }
    })
    .detach();

    let h = handle.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(action) = hotkey_rx.recv().await {
            cx.update(|cx| dispatch_hotkey(action, &h, cx));
        }
    })
    .detach();

    let h = handle.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(outcome) = overlay_rx.recv().await {
            if let CaptureOutcome::Selected {
                rect,
                mode,
                frozen_image,
            } = outcome
            {
                h.state.lock().unwrap().last_selection = Some(rect);
                process_selection(rect, mode, frozen_image, &h, cx).await;
            }
        }
    })
    .detach();

    let h = handle.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(VISION_WARMUP_DELAY).await;
        let settings = h.settings();
        cx.background_executor()
            .spawn(async move {
                if let Err(err) = platform::warmup_vision(&settings) {
                    tracing::debug!("Vision warmup failed (ignored): {err:#}");
                }
                if platform::has_screen_recording() {
                    platform::prefetch_capture_filters();
                }
            })
            .await;
    })
    .detach();

    let h = handle.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            cx.update(|_| {
                platform::notification::tick_hud();
                maybe_clear_additive_on_paste(&h);
            });
        }
    })
    .detach();
}

pub fn register_hotkeys(settings: &AppSettings) {
    let failed = platform::hotkeys::register(&collect_bindings(settings));
    if !failed.is_empty() {
        tracing::warn!("failed to register hotkeys: {failed:?}");
    }
}

fn collect_bindings(settings: &AppSettings) -> Vec<(HotkeyAction, Hotkey)> {
    let h = &settings.hotkeys;
    let optional = [
        (
            HotkeyAction::CaptureWithLineBreaks,
            &h.capture_with_line_breaks,
        ),
        (
            HotkeyAction::CaptureWithoutLineBreaks,
            &h.capture_without_line_breaks,
        ),
        (HotkeyAction::CapturePrevious, &h.capture_previous),
        (HotkeyAction::CaptureQr, &h.capture_qr),
        (HotkeyAction::CaptureWithSpeech, &h.capture_with_speech),
        (HotkeyAction::ToggleAdditive, &h.toggle_additive),
        (HotkeyAction::ClearAdditive, &h.clear_additive),
        (HotkeyAction::StopSpeaking, &h.stop_speaking),
    ];
    std::iter::once((HotkeyAction::CaptureText, h.capture_text.clone()))
        .chain(
            optional
                .into_iter()
                .filter_map(|(action, key)| key.clone().map(|k| (action, k))),
        )
        .collect()
}

fn dispatch_menu(cmd: MenuCommand, handle: &AppHandle, cx: &mut App) {
    match cmd {
        MenuCommand::CaptureText => begin_capture(CaptureMode::Text, handle, cx),
        MenuCommand::CaptureQr => begin_capture(CaptureMode::Qr, handle, cx),
        MenuCommand::CapturePrevious => capture_previous(handle, cx),
        MenuCommand::OpenImage => open_image_file(handle, cx),
        MenuCommand::ToggleKeepLineBreaks => {
            mutate_settings(handle, |s| s.keep_line_breaks = !s.keep_line_breaks)
        }
        MenuCommand::ToggleLanguageCorrection => mutate_settings(handle, |s| {
            s.uses_language_correction = !s.uses_language_correction
        }),
        MenuCommand::ToggleAdditive => {
            mutate_settings(handle, |s| s.additive_clipboard = !s.additive_clipboard)
        }
        MenuCommand::ToggleSpeech => {
            mutate_settings(handle, |s| s.text_to_speech = !s.text_to_speech)
        }
        MenuCommand::ToggleSound => mutate_settings(handle, |s| s.play_sound = !s.play_sound),
        MenuCommand::ClearAdditive => clear_additive(handle),
        MenuCommand::CopyRecent(id) => {
            let st = handle.state.lock().unwrap();
            if let Some(entry) = st.history.entries.iter().find(|e| e.id == id) {
                platform::write_clipboard(&entry.text);
                if st.settings.show_notification {
                    let t = i18n::resolve_locale(st.settings.ui_language);
                    platform::show_hud(HudKind::Success, t.hud_copied());
                }
            }
        }
        MenuCommand::ClearHistory => {
            handle.state.lock().unwrap().history.clear();
            mark_menu_dirty();
        }
        MenuCommand::OpenSettings => ui::open_settings(cx),
        MenuCommand::OpenScreenRecordingSettings => platform::open_screen_recording_settings(),
        MenuCommand::Quit => cx.quit(),
    }
}

fn dispatch_hotkey(action: HotkeyAction, handle: &AppHandle, cx: &mut App) {
    match action {
        HotkeyAction::CaptureText => begin_capture(CaptureMode::Text, handle, cx),
        HotkeyAction::CaptureWithLineBreaks => {
            begin_capture(CaptureMode::TextKeepBreaks, handle, cx)
        }
        HotkeyAction::CaptureWithoutLineBreaks => {
            begin_capture(CaptureMode::TextJoinLines, handle, cx)
        }
        HotkeyAction::CapturePrevious => capture_previous(handle, cx),
        HotkeyAction::CaptureQr => begin_capture(CaptureMode::Qr, handle, cx),
        HotkeyAction::CaptureWithSpeech => begin_capture(CaptureMode::TextWithSpeech, handle, cx),
        HotkeyAction::ToggleAdditive => {
            mutate_settings(handle, |s| s.additive_clipboard = !s.additive_clipboard)
        }
        HotkeyAction::ClearAdditive => clear_additive(handle),
        HotkeyAction::StopSpeaking => platform::stop_speaking(),
    }
}

fn clear_additive(handle: &AppHandle) {
    handle.state.lock().unwrap().additive_buffer.clear();
    platform::clear_clipboard();
}

fn check_capture_permission(handle: &AppHandle, cx: &mut App) -> bool {
    if let Err(err) = platform::ensure_screen_recording() {
        tracing::error!("{err}");
        platform::show_hud(HudKind::Warning, handle.locale().hud_permission_required());
        if platform::supports_screen_recording_reset() {
            // Offer both the normal grant flow and recovery for a stale entry.
            ui::open_permission_settings(cx);
        } else {
            platform::open_screen_recording_settings();
        }
        return false;
    }
    true
}

fn begin_capture(mode: CaptureMode, handle: &AppHandle, cx: &mut App) {
    if !check_capture_permission(handle, cx) || OverlaySession::is_active() {
        return;
    }

    if handle.settings().freeze_screen_on_capture {
        if FREEZE_CAPTURE_IN_FLIGHT.swap(true, Ordering::AcqRel) {
            return;
        }
        let tx = handle.overlay_tx.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let snapshots = cx
                .background_executor()
                .spawn(async move { platform::capture_all_displays() })
                .await;
            FREEZE_CAPTURE_IN_FLIGHT.store(false, Ordering::Release);
            cx.update(|_| match snapshots {
                Ok(frozen) => OverlaySession::begin_with_frozen(mode, tx, frozen),
                Err(err) => {
                    tracing::warn!(
                        "freeze-screen capture failed ({err:#}); falling back to live overlay"
                    );
                    OverlaySession::begin(mode, tx);
                    platform::prefetch_capture_filters();
                }
            });
        })
        .detach();
    } else {
        OverlaySession::begin(mode, handle.overlay_tx.clone());
        // Pre-fetch SCContentFilter asynchronously while the user drags so
        // post-release capture has 0ms enumeration overhead.
        platform::prefetch_capture_filters();
    }
}

fn capture_previous(handle: &AppHandle, cx: &mut App) {
    let Some(rect) = handle.state.lock().unwrap().last_selection else {
        platform::show_hud(HudKind::Info, handle.locale().hud_no_previous_selection());
        return;
    };
    if !check_capture_permission(handle, cx) {
        return;
    }
    let h = handle.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        process_selection(rect, CaptureMode::Text, None, &h, cx).await;
    })
    .detach();
}

enum Recognized {
    Text(Vec<String>),
    Barcodes(Vec<String>),
}

async fn process_selection(
    rect: SelectionRect,
    mode: CaptureMode,
    frozen_image: Option<CapturedImage>,
    handle: &AppHandle,
    cx: &mut AsyncApp,
) {
    let settings = handle.settings();
    let result = cx
        .background_executor()
        .spawn(async move {
            let image = match frozen_image {
                Some(img) => img,
                None => platform::capture_region(rect)?,
            };
            recognize(&image, mode, &settings)
        })
        .await;
    cx.update(|_| deliver(result, mode, handle));
}

fn recognize(
    image: &CapturedImage,
    mode: CaptureMode,
    settings: &AppSettings,
) -> anyhow::Result<Recognized> {
    Ok(match mode {
        CaptureMode::Qr => Recognized::Barcodes(platform::recognize_barcodes(image)?),
        CaptureMode::TextRaw => {
            let mut raw_settings = settings.clone();
            raw_settings.uses_language_correction = false;
            Recognized::Text(platform::recognize_text(image, &raw_settings)?)
        }
        _ => Recognized::Text(platform::recognize_text(image, settings)?),
    })
}

fn deliver(result: anyhow::Result<Recognized>, mode: CaptureMode, handle: &AppHandle) {
    let mut settings = handle.settings();
    let t = i18n::resolve_locale(settings.ui_language);
    match mode {
        CaptureMode::TextKeepBreaks => settings.keep_line_breaks = true,
        CaptureMode::TextJoinLines => settings.keep_line_breaks = false,
        _ => {}
    }
    match result {
        Ok(Recognized::Text(lines)) if !lines.is_empty() => finish_with_text(
            &settings.format_text(&lines),
            CaptureKind::Text,
            mode,
            handle,
        ),
        Ok(Recognized::Text(_)) => platform::show_hud(HudKind::Info, t.hud_no_text_found()),
        Ok(Recognized::Barcodes(codes)) if !codes.is_empty() => {
            finish_with_text(&codes.join("\n"), CaptureKind::Barcode, mode, handle)
        }
        Ok(Recognized::Barcodes(_)) => platform::show_hud(HudKind::Info, t.hud_no_barcode_found()),
        Err(err) => {
            tracing::error!("capture/recognition failed: {err:#}");
            platform::show_hud(HudKind::Error, t.hud_recognition_failed());
        }
    }
}

fn finish_with_text(text: &str, kind: CaptureKind, mode: CaptureMode, handle: &AppHandle) {
    // 1. Write clipboard immediately before any secondary work.
    let (settings, clipboard_text) = {
        let mut st = handle.state.lock().unwrap();
        let out = if st.settings.additive_clipboard {
            if !st.additive_buffer.is_empty() {
                st.additive_buffer.push('\n');
            }
            st.additive_buffer.push_str(text);
            st.additive_buffer.clone()
        } else {
            text.to_string()
        };
        (st.settings.clone(), out)
    };
    platform::write_clipboard(&clipboard_text);

    // 2. Show reusable HUD immediately for crisp user feedback.
    if settings.show_notification {
        let t = i18n::resolve_locale(settings.ui_language);
        platform::show_hud(HudKind::Success, t.hud_copied());
    }

    // 3. Secondary feedback (sound / speech / URLs).
    if settings.play_sound {
        platform::play_success_sound();
    }
    if settings.text_to_speech || mode == CaptureMode::TextWithSpeech {
        platform::speak(text, settings.speech_rate);
    }
    if settings.auto_open_links {
        open_links_in_text(text);
    }

    // 4. Update in-memory history and schedule async atomic background disk write.
    {
        let mut st = handle.state.lock().unwrap();
        let limit = st.settings.recent_limit;
        st.history.push(text.to_string(), kind, limit);
    }

    // 5. Mark menu dirty (O(1)); actual NSMenu update happens lazily on click.
    mark_menu_dirty();
}

fn open_links_in_text(text: &str) {
    for token in text.split_whitespace() {
        let t = token.trim_matches(|c: char| "()[]{}<>,.;\"'".contains(c));
        if (t.starts_with("http://") || t.starts_with("https://"))
            && let Some(url) = NSURL::URLWithString(&NSString::from_str(t))
        {
            NSWorkspace::sharedWorkspace().openURL(&url);
        }
    }
}

fn open_image_file(handle: &AppHandle, cx: &mut App) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    panel.setMessage(Some(&NSString::from_str(
        handle.locale().open_image_prompt(),
    )));
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(path) = panel
        .URLs()
        .firstObject()
        .and_then(|url| url.path())
        .map(|p| PathBuf::from(p.to_string()))
    else {
        return;
    };
    recognize_image_file(path, handle, cx);
}

pub fn recognize_image_file(path: PathBuf, handle: &AppHandle, cx: &mut App) {
    let h = handle.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let settings = h.settings();
        let result = cx
            .background_executor()
            .spawn(async move {
                let image = platform::load_image_from_path(&path)?;
                recognize(&image, CaptureMode::Text, &settings)
            })
            .await;
        cx.update(|_| deliver(result, CaptureMode::Text, &h));
    })
    .detach();
}

pub fn mutate_settings(handle: &AppHandle, f: impl FnOnce(&mut AppSettings)) {
    let (before, after) = {
        let mut st = handle.state.lock().unwrap();
        let before = st.settings.clone();
        f(&mut st.settings);
        if let Err(err) = st.settings.save() {
            tracing::error!("save settings: {err:#}");
        }
        (before, st.settings.clone())
    };
    if before.launch_at_login != after.launch_at_login {
        platform::set_launch_at_login(after.launch_at_login);
    }
    mark_menu_dirty();
}

fn mark_menu_dirty() {
    platform::StatusItem::mark_dirty();
}

fn maybe_clear_additive_on_paste(handle: &AppHandle) {
    let mut st = handle.state.lock().unwrap();
    if !st.settings.clear_additive_on_paste
        || !st.settings.additive_clipboard
        || st.additive_buffer.is_empty()
    {
        return;
    }
    if platform::read_clipboard().is_some_and(|current| current != st.additive_buffer) {
        st.additive_buffer.clear();
    }
}
