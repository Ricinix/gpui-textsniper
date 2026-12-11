//! Application orchestration: status item, hotkeys, capture → OCR → clipboard.

use std::path::{Path, PathBuf};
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
    self, CaptureMode, CaptureOutcome, CapturedImage, HotkeyAction, MenuCommand, OverlaySession,
    SelectionRect,
};
use crate::settings::{AppSettings, Hotkey};
use crate::ui;

/// Delay after startup before silently warming up Apple Vision on a background thread.
const VISION_WARMUP_DELAY: Duration = Duration::from_millis(1500);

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

    let (menu_rx, hotkey_rx) = {
        let st = handle.state.lock().unwrap();
        let menu_rx = platform::StatusItem::install(&st.settings, &st.history.entries);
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
            if let CaptureOutcome::Selected { rect, mode } = outcome {
                h.state.lock().unwrap().last_selection = Some(rect);
                process_selection(rect, mode, &h, cx).await;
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
        MenuCommand::CaptureText => begin_capture(CaptureMode::Text, handle),
        MenuCommand::CaptureQr => begin_capture(CaptureMode::Qr, handle),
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
                    platform::show_hud(t.hud_copied());
                }
            }
        }
        MenuCommand::ClearHistory => {
            handle.state.lock().unwrap().history.clear();
            refresh_menu(handle);
        }
        MenuCommand::OpenSettings => ui::open_settings(cx),
        MenuCommand::OpenScreenRecordingSettings => platform::open_screen_recording_settings(),
        MenuCommand::Quit => cx.quit(),
    }
}

fn dispatch_hotkey(action: HotkeyAction, handle: &AppHandle, cx: &mut App) {
    match action {
        HotkeyAction::CaptureText => begin_capture(CaptureMode::Text, handle),
        HotkeyAction::CaptureWithLineBreaks => begin_capture(CaptureMode::TextKeepBreaks, handle),
        HotkeyAction::CaptureWithoutLineBreaks => begin_capture(CaptureMode::TextJoinLines, handle),
        HotkeyAction::CapturePrevious => capture_previous(handle, cx),
        HotkeyAction::CaptureQr => begin_capture(CaptureMode::Qr, handle),
        HotkeyAction::CaptureWithSpeech => begin_capture(CaptureMode::TextWithSpeech, handle),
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

fn begin_capture(mode: CaptureMode, handle: &AppHandle) {
    if let Err(err) = platform::ensure_screen_recording() {
        tracing::error!("{err}");
        platform::show_hud(handle.locale().hud_permission_required());
        platform::open_screen_recording_settings();
        return;
    }
    OverlaySession::begin(mode, handle.overlay_tx.clone());
}

fn capture_previous(handle: &AppHandle, cx: &mut App) {
    let Some(rect) = handle.state.lock().unwrap().last_selection else {
        platform::show_hud(handle.locale().hud_no_previous_selection());
        return;
    };
    let h = handle.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        process_selection(rect, CaptureMode::Text, &h, cx).await;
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
    handle: &AppHandle,
    cx: &mut AsyncApp,
) {
    let settings = handle.settings();
    let result = cx
        .background_executor()
        .spawn(async move {
            let image = platform::capture_region(rect)?;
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
        Ok(Recognized::Text(_)) => platform::show_hud(t.hud_no_text_found()),
        Ok(Recognized::Barcodes(codes)) if !codes.is_empty() => {
            finish_with_text(&codes.join("\n"), CaptureKind::Barcode, mode, handle)
        }
        Ok(Recognized::Barcodes(_)) => platform::show_hud(t.hud_no_barcode_found()),
        Err(err) => {
            tracing::error!("capture/recognition failed: {err:#}");
            platform::show_hud(t.hud_recognition_failed());
        }
    }
}

fn finish_with_text(text: &str, kind: CaptureKind, mode: CaptureMode, handle: &AppHandle) {
    let settings = {
        let mut st = handle.state.lock().unwrap();
        if st.settings.additive_clipboard {
            if !st.additive_buffer.is_empty() {
                st.additive_buffer.push('\n');
            }
            st.additive_buffer.push_str(text);
            platform::write_clipboard(&st.additive_buffer);
        } else {
            platform::write_clipboard(text);
        }
        let limit = st.settings.recent_limit;
        st.history.push(text.to_string(), kind, limit);
        st.settings.clone()
    };

    if settings.play_sound {
        platform::play_success_sound();
    }
    if settings.show_notification {
        let t = i18n::resolve_locale(settings.ui_language);
        platform::show_hud(t.hud_copied());
    }
    if settings.text_to_speech || mode == CaptureMode::TextWithSpeech {
        platform::speak(text, settings.speech_rate);
    }
    if settings.auto_open_links {
        open_links_in_text(text);
    }
    refresh_menu(handle);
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
                let image = load_image(&path)?;
                recognize(&image, CaptureMode::Text, &settings)
            })
            .await;
        cx.update(|_| deliver(result, CaptureMode::Text, &h));
    })
    .detach();
}

fn load_image(path: &Path) -> anyhow::Result<CapturedImage> {
    let rgba = image::open(path)?.to_rgba8();
    CapturedImage::from_rgba(rgba.width(), rgba.height(), rgba.as_raw())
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
    refresh_menu(handle);
}

fn refresh_menu(handle: &AppHandle) {
    let st = handle.state.lock().unwrap();
    platform::StatusItem::refresh(&st.settings, &st.history.entries);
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
