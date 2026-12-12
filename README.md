# GPUI TextSniper

A **macOS-only** menu-bar OCR app inspired by [TextSniper](https://textsniper.app), built in Rust with [GPUI](https://gpui.rs) and Apple’s on-device Vision / ScreenCaptureKit frameworks.

中文说明见 [README.zh-CN.md](README.zh-CN.md).

## Features

- **Menu-bar only** (`LSUIElement`) — no Dock icon
- **Global hotkey** (default `⌘⇧2`) via Carbon `RegisterEventHotKey` (no Accessibility permission)
- **Multi-display capture overlay** with crosshair; drag to select; `Esc` cancels
- **ScreenCaptureKit** region capture at Retina backing-pixel resolution
- **Vision OCR** (`VNRecognizeTextRequest`, accurate + language correction)
- Selectable recognition languages (Auto / English / Simplified & Traditional Chinese / and other Vision languages)
- **Copy to clipboard** with optional HUD + sound
- **Keep line breaks** or join into a paragraph
- **Additive clipboard** (append captures) + clear
- **QR / barcode** reading (`VNDetectBarcodesRequest`)
- **Text-to-speech** (`AVSpeechSynthesizer`)
- Capture previous selection, open image files for OCR
- Launch at login, auto-open links, recent history
- **Settings window** built with GPUI

## Requirements

- macOS 13 Ventura or newer (ScreenCaptureKit screenshot APIs)
- Xcode Command Line Tools (or full Xcode) for Metal / linking system frameworks
- Rust stable (`rustup update stable`)

## Permissions

| Permission | Why | How |
|---|---|---|
| **Screen Recording** | Capture pixels from the selected region | System Settings → Privacy & Security → Screen Recording → enable *GPUI TextSniper*. The app requests access on first launch and can open the settings pane. |
| **Accessibility** | **Not required** for the default Carbon global hotkeys | Only needed if you later replace hotkeys with an event tap. |

After granting Screen Recording, **quit and relaunch** the app so the new TCC decision applies.

If capture fails after an update even though access is enabled, restart the app first. If capture still fails, follow these steps.

1. Launch the updated `.app` and choose **Settings → General → Screen Recording → Request Again…** from the menu bar.
2. Choose **Reset and Restart**. This clears only GPUI TextSniper’s Screen Recording decision. The app restarts and requests access again.
3. Allow access in System Settings, then click **Restart App** in the app’s settings. If the reset fails, use **−** in System Settings to remove the old entry and **+** to add the updated `.app`.

## Build

```bash
git clone https://github.com/Ricinix/gpui-textsniper.git
cd gpui-textsniper
cargo build --release
```

### App bundle & DMG

```bash
bash packaging/bundle.sh
open "target/GPUI TextSniper.app"

# Or build a drag-to-Applications .dmg installer
bash packaging/dmg.sh
```

The default ad hoc signature depends on the code hash, so rebuilding can invalidate prior grants. If you have a stable signing identity, use the same certificate for each build by setting `SIGN_IDENTITY="Your Certificate Name"` when running `bundle.sh` or `dmg.sh`.

The bundle’s `Info.plist` sets `LSUIElement=true` and includes a Screen Recording usage description.

## Usage

1. Launch the app — a viewfinder icon appears in the menu bar.
2. Press `⌘⇧2` or choose **Capture Text**.
3. Drag a rectangle around on-screen text; release to OCR.
4. Paste with `⌘V`.

Menu toggles: Keep Line Breaks, Additive Clipboard, Text to Speech, Play Sound. Open **Settings…** for languages, speech rate, launch at login, and shortcuts overview.

Configuration is stored at:

`~/Library/Application Support/app.GPUI.TextSniper/settings.toml`  
(also under the directories crate path `~/Library/Application Support/GPUI/TextSniper/` depending on OS helpers — see Settings → Shortcuts for the resolved path).

## Development notes

- Platform code lives under `src/platform/` and is compiled only on `cfg(target_os = "macos")`.
- Reference implementations consulted (not copied wholesale): [rsnap](https://github.com/hack-ink/rsnap), [snapit](https://github.com/gjfei/snapit), [OShot](https://github.com/selzer25/OShot).
- CI builds on `macos-latest` (see `.github/workflows/ci.yml`).

## License

MIT — see [LICENSE](LICENSE).

TextSniper is a trademark of its respective owners; this project is an independent open-source reimplementation for learning and personal use.
