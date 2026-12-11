//! Application orchestration: status item, hotkeys, capture → OCR → clipboard.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use gpui::{App, AppContext, AsyncApp, Global};
use objc2::MainThreadMarker;
use objc2_app_kit::NSOpenPanel;
use objc2_foundation::{NSArray, NSString, NSURL};

use crate::history::{CaptureKind, History};
use crate::platform::{
    self, CaptureMode, CaptureOutcome, HotkeyAction, MenuCommand, OverlaySession, SelectionRect,
};
use crate::settings::{AppSettings, Hotkey};
use crate::ui;

pub struct SharedState {
    pub settings: AppSettings,
    pub history: History,
    pub last_selection: Option<SelectionRect>,
    pub additive_buffer: String,
}

impl SharedState {
    fn new() -> Self {
        Self {
            settings: AppSettings::load(),
            history: History::load(),
            last_selection: None,
            additive_buffer: String::new(),
        }
    }
}

#[derive(Clone)]
pub struct AppHandle(pub Arc<Mutex<SharedState>>);

impl Global for AppHandle {}

pub fn start(cx: &mut App) {
    let handle = AppHandle(Arc::new(Mutex::new(SharedState::new())));
    cx.set_global(handle.clone());

    let (menu_rx, hotkey_rx) = {
        let st = handle.0.lock().unwrap();
        let menu_rx = platform::StatusItem::install(&st.settings, &st.history.entries);
        let hub = platform::HotkeyHub::install();
        rebind_hotkeys(&hub, &handle);
        (menu_rx, hub.rx)
    };

    let h1 = handle.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut menu_rx = menu_rx;
        while let Some(cmd) = menu_rx.next().await {
            let _ = cx.update(|cx| dispatch_menu(cmd, &h1, cx));
        }
    })
    .detach();

    let h2 = handle.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut hotkey_rx = hotkey_rx;
        while let Some(action) = hotkey_rx.next().await {
            let _ = cx.update(|cx| dispatch_hotkey(action, &h2, cx));
        }
    })
    .detach();

    let h3 = handle.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(200))
                .await;
            let _ = cx.update(|_cx| {
                platform::notification::tick_hud();
                maybe_clear_additive_on_paste(&h3);
            });
        }
    })
    .detach();
}

pub fn rebind_hotkeys_from_settings(cx: &App) {
    // Hotkeys are registered at startup; settings UI can call platform::hotkeys::register.
    let handle = cx.global::<AppHandle>().clone();
    let hub = platform::HotkeyHub {
        rx: {
            // Receiver already consumed — register via free function.
            let (_tx, rx) = async_channel::unbounded();
            rx
        },
    };
    let _ = hub;
    let st = handle.0.lock().unwrap();
    let bindings = collect_bindings(&st.settings);
    let failed = platform::hotkeys::register(&bindings);
    if !failed.is_empty() {
        tracing::warn!("failed to register hotkeys: {failed:?}");
    }
}

fn rebind_hotkeys(hub: &platform::HotkeyHub, handle: &AppHandle) {
    let st = handle.0.lock().unwrap();
    let bindings = collect_bindings(&st.settings);
    let failed = hub.register(&bindings);
    if !failed.is_empty() {
        tracing::warn!("failed to register hotkeys: {failed:?}");
    }
}

fn collect_bindings(settings: &AppSettings) -> Vec<(HotkeyAction, Hotkey)> {
    let mut bindings: Vec<(HotkeyAction, Hotkey)> = vec![(
        HotkeyAction::CaptureText,
        settings.hotkeys.capture_text.clone(),
    )];
    let h = &settings.hotkeys;
    if let Some(k) = &h.capture_with_line_breaks {
        bindings.push((HotkeyAction::CaptureWithLineBreaks, k.clone()));
    }
    if let Some(k) = &h.capture_without_line_breaks {
        bindings.push((HotkeyAction::CaptureWithoutLineBreaks, k.clone()));
    }
    if let Some(k) = &h.capture_previous {
        bindings.push((HotkeyAction::CapturePrevious, k.clone()));
    }
    if let Some(k) = &h.capture_qr {
        bindings.push((HotkeyAction::CaptureQr, k.clone()));
    }
    if let Some(k) = &h.capture_with_speech {
        bindings.push((HotkeyAction::CaptureWithSpeech, k.clone()));
    }
    if let Some(k) = &h.toggle_additive {
        bindings.push((HotkeyAction::ToggleAdditive, k.clone()));
    }
    if let Some(k) = &h.clear_additive {
        bindings.push((HotkeyAction::ClearAdditive, k.clone()));
    }
    if let Some(k) = &h.stop_speaking {
        bindings.push((HotkeyAction::StopSpeaking, k.clone()));
    }
    bindings
}

fn dispatch_menu(cmd: MenuCommand, handle: &AppHandle, cx: &mut App) {
    match cmd {
        MenuCommand::CaptureText => begin_capture(CaptureMode::Text, handle, cx),
        MenuCommand::CaptureQr => begin_capture(CaptureMode::Qr, handle, cx),
        MenuCommand::CapturePrevious => capture_previous(handle, cx),
        MenuCommand::OpenImage => open_image_file(handle),
        MenuCommand::ToggleKeepLineBreaks => {
            mutate_settings(handle, |s| s.keep_line_breaks = !s.keep_line_breaks);
            refresh_menu(handle);
        }
        MenuCommand::ToggleAdditive => {
            mutate_settings(handle, |s| s.additive_clipboard = !s.additive_clipboard);
            refresh_menu(handle);
        }
        MenuCommand::ToggleSpeech => {
            mutate_settings(handle, |s| s.text_to_speech = !s.text_to_speech);
            refresh_menu(handle);
        }
        MenuCommand::ToggleSound => {
            mutate_settings(handle, |s| s.play_sound = !s.play_sound);
            refresh_menu(handle);
        }
        MenuCommand::ClearAdditive => {
            let mut st = handle.0.lock().unwrap();
            st.additive_buffer.clear();
            platform::clear_clipboard();
        }
        MenuCommand::CopyRecent(id) => {
            let st = handle.0.lock().unwrap();
            if let Some(entry) = st.history.entries.iter().find(|e| e.id == id) {
                platform::write_clipboard(&entry.text);
                if st.settings.show_notification {
                    platform::show_hud("Copied to Clipboard");
                }
            }
        }
        MenuCommand::ClearHistory => {
            {
                let mut st = handle.0.lock().unwrap();
                st.history.clear();
            }
            refresh_menu(handle);
        }
        MenuCommand::OpenSettings => ui::open_settings(cx),
        MenuCommand::OpenScreenRecordingSettings => {
            platform::open_screen_recording_settings();
        }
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
            mutate_settings(handle, |s| s.additive_clipboard = !s.additive_clipboard);
            refresh_menu(handle);
        }
        HotkeyAction::ClearAdditive => {
            let mut st = handle.0.lock().unwrap();
            st.additive_buffer.clear();
            platform::clear_clipboard();
        }
        HotkeyAction::StopSpeaking => platform::stop_speaking(),
    }
}

fn begin_capture(mode: CaptureMode, handle: &AppHandle, _cx: &mut App) {
    if let Err(err) = platform::ensure_screen_recording() {
        platform::show_hud("Screen Recording permission required");
        tracing::error!("{err}");
        platform::open_screen_recording_settings();
        return;
    }

    let outcome = OverlaySession::run(mode);
    match outcome {
        CaptureOutcome::Cancelled => {}
        CaptureOutcome::Selected { rect, mode } => {
            {
                let mut st = handle.0.lock().unwrap();
                st.last_selection = Some(rect);
            }
            process_selection(rect, mode, handle);
        }
    }
}

fn capture_previous(handle: &AppHandle, _cx: &mut App) {
    let rect = handle.0.lock().unwrap().last_selection;
    if let Some(rect) = rect {
        process_selection(rect, CaptureMode::Text, handle);
    } else {
        platform::show_hud("No previous selection");
    }
}

fn process_selection(rect: SelectionRect, mode: CaptureMode, handle: &AppHandle) {
    let image = match platform::capture_region(rect) {
        Ok(img) => img,
        Err(err) => {
            tracing::error!("capture failed: {err:#}");
            platform::show_hud("Capture failed");
            return;
        }
    };

    let settings = handle.0.lock().unwrap().settings.clone();
    let (text, kind) = match mode {
        CaptureMode::Qr => match platform::recognize_barcodes(&image) {
            Ok(codes) if !codes.is_empty() => (codes.join("\n"), CaptureKind::Barcode),
            Ok(_) => {
                platform::show_hud("No barcode found");
                return;
            }
            Err(err) => {
                tracing::error!("barcode failed: {err:#}");
                platform::show_hud("Barcode recognition failed");
                return;
            }
        },
        _ => match platform::recognize_text(&image, &settings) {
            Ok(lines) if !lines.is_empty() => {
                let mut s = settings.clone();
                match mode {
                    CaptureMode::TextKeepBreaks => s.keep_line_breaks = true,
                    CaptureMode::TextJoinLines => s.keep_line_breaks = false,
                    _ => {}
                }
                (s.format_text(&lines), CaptureKind::Text)
            }
            Ok(_) => {
                platform::show_hud("No text found");
                return;
            }
            Err(err) => {
                tracing::error!("OCR failed: {err:#}");
                platform::show_hud("Text recognition failed");
                return;
            }
        },
    };

    finish_with_text(&text, kind, mode, handle);
}

fn finish_with_text(text: &str, kind: CaptureKind, mode: CaptureMode, handle: &AppHandle) {
    let mut st = handle.0.lock().unwrap();
    if st.settings.additive_clipboard {
        if st.additive_buffer.is_empty() {
            st.additive_buffer = text.to_string();
        } else {
            st.additive_buffer.push('\n');
            st.additive_buffer.push_str(text);
        }
        platform::write_clipboard(&st.additive_buffer);
    } else {
        platform::write_clipboard(text);
    }

    st.history
        .push(text.to_string(), kind, st.settings.recent_limit);

    let speak = st.settings.text_to_speech || matches!(mode, CaptureMode::TextWithSpeech);
    let rate = st.settings.speech_rate;
    let sound = st.settings.play_sound;
    let notify = st.settings.show_notification;
    let auto_open = st.settings.auto_open_links;
    drop(st);

    if sound {
        platform::play_success_sound();
    }
    if notify {
        platform::show_hud("Copied to Clipboard");
    }
    if speak {
        platform::speak(text, rate);
    }
    if auto_open {
        open_links_in_text(text);
    }
    refresh_menu(handle);
}

fn open_links_in_text(text: &str) {
    for token in text.split_whitespace() {
        let t = token.trim_matches(|c: char| "()[]{},.;".contains(c));
        if t.starts_with("http://") || t.starts_with("https://") {
            if let Some(url) = NSURL::URLWithString(&NSString::from_str(t)) {
                let _ = objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(&url);
            }
        }
    }
}

fn open_image_file(handle: &AppHandle) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let panel = unsafe { NSOpenPanel::new(mtm) };
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    let _ = NSArray::<NSURL>::from_slice(&[]);
    panel.setMessage(Some(&NSString::from_str("Choose an image to recognize")));
    if panel.runModal() != objc2_app_kit::NSModalResponseOK {
        return;
    }
    let Some(url) = panel.URLs().firstObject() else {
        return;
    };
    let Some(path) = url.path() else {
        return;
    };
    let path = PathBuf::from(path.to_string());
    recognize_image_file(&path, handle);
}

fn recognize_image_file(path: &PathBuf, handle: &AppHandle) {
    let dyn_img = match image::open(path) {
        Ok(i) => i,
        Err(err) => {
            platform::show_hud("Could not open image");
            tracing::error!("{err}");
            return;
        }
    };
    let rgba = dyn_img.to_rgba8();
    let captured = platform::CapturedImage {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    };
    let settings = handle.0.lock().unwrap().settings.clone();
    match platform::recognize_text(&captured, &settings) {
        Ok(lines) if !lines.is_empty() => {
            let text = settings.format_text(&lines);
            finish_with_text(&text, CaptureKind::Text, CaptureMode::Text, handle);
        }
        Ok(_) => platform::show_hud("No text found"),
        Err(err) => {
            tracing::error!("{err:#}");
            platform::show_hud("Text recognition failed");
        }
    }
}

pub fn mutate_settings(handle: &AppHandle, f: impl FnOnce(&mut AppSettings)) {
    let mut st = handle.0.lock().unwrap();
    f(&mut st.settings);
    if let Err(err) = st.settings.save() {
        tracing::error!("save settings: {err:#}");
    }
    let launch = st.settings.launch_at_login;
    drop(st);
    platform::set_launch_at_login(launch);
}

fn refresh_menu(handle: &AppHandle) {
    let st = handle.0.lock().unwrap();
    platform::StatusItem::refresh(&st.settings, &st.history.entries);
}

fn maybe_clear_additive_on_paste(handle: &AppHandle) {
    let mut st = handle.0.lock().unwrap();
    if !st.settings.clear_additive_on_paste || !st.settings.additive_clipboard {
        return;
    }
    if st.additive_buffer.is_empty() {
        return;
    }
    if let Some(current) = platform::read_clipboard() {
        if current != st.additive_buffer {
            st.additive_buffer.clear();
        }
    }
}
