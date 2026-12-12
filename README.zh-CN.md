# GPUI TextSniper

面向 **仅 macOS** 的菜单栏 OCR 工具，功能对齐 [TextSniper](https://textsniper.app)，使用 Rust、[GPUI](https://gpui.rs) 以及 Apple 本地 Vision / ScreenCaptureKit 实现。

English docs: [README.md](README.md).

## 功能

- **仅菜单栏**（`LSUIElement`），不占用 Dock
- **全局快捷键**（默认 `⌘⇧2`），基于 Carbon `RegisterEventHotKey`（无需辅助功能权限）
- **多显示器全屏透明选区**，十字准星拖拽选择，`Esc` 取消
- **ScreenCaptureKit** 按 Retina 物理像素截取选区
- **Vision OCR**（`VNRecognizeTextRequest`，准确模式 + 语言校正）
- 可选识别语言：自动、简体中文、繁体中文、英语及 Vision 支持的其他语言
- 识别结果**立即写入剪贴板**，可选 HUD 提示与提示音
- **保留换行** / 合并为段落
- **叠加剪贴板**（Additive Clipboard）及清空
- **二维码 / 条码**识别
- **朗读**（`AVSpeechSynthesizer`）
- 重复上次选区、从图片文件 OCR、登录时启动、自动打开链接、最近历史
- 使用 **GPUI** 构建的设置窗口

## 环境要求

- macOS 13 Ventura 及以上
- Xcode Command Line Tools（或完整 Xcode）
- Rust stable（`rustup update stable`）

## 权限说明

| 权限 | 用途 | 设置方式 |
|---|---|---|
| **屏幕录制** | 截取选区像素供 OCR | 系统设置 → 隐私与安全性 → 屏幕录制 → 勾选 GPUI TextSniper。首次启动会申请权限，也可从菜单打开设置页。 |
| **辅助功能** | 默认快捷键**不需要** | 仅在改用事件监听（event tap）时才需要。 |

授予屏幕录制权限后请**完全退出并重新打开**应用，否则 TCC 可能仍拒绝截屏。

如果更新后系统仍显示已授权，但无法截屏，请先重启应用。若问题依旧：

1. 从新版 `.app` 的菜单栏进入「设置 → 通用 → 屏幕录制权限」，点击「重新授权…」。
2. 确认「重置并重启」。应用只会清除 GPUI TextSniper 的屏幕录制记录，然后自动重启并再次申请权限。
3. 在系统设置中允许访问，再点击应用设置中的「重启应用」。如果自动重置失败，可在系统设置中用「−」移除旧条目，再用「+」添加新版 `.app`。

## 构建

```bash
git clone https://github.com/Ricinix/gpui-textsniper.git
cd gpui-textsniper
cargo build --release
```

### 打包为 .app / .dmg

```bash
bash packaging/bundle.sh
open "target/GPUI TextSniper.app"

# 或直接打包为可拖拽安装的 .dmg 镜像
bash packaging/dmg.sh
```

默认使用临时签名（ad hoc），重编后代码哈希变化可能导致旧授权失效。如有稳定的签名身份，可在每次打包时使用同一证书，例如 `SIGN_IDENTITY="你的证书名" bash packaging/dmg.sh`。

## 使用

1. 启动后菜单栏出现取景图标。
2. 按 `⌘⇧2` 或选择「Capture Text」。
3. 拖拽框选屏幕上的文字，松开后自动识别。
4. 用 `⌘V` 粘贴。

菜单可开关：保留换行、叠加剪贴板、朗读、提示音。设置窗口可配置语言、语速、登录启动等。

## 许可

MIT，见 [LICENSE](LICENSE)。

TextSniper 为其权利人商标；本项目为独立开源实现，仅供学习与个人使用。
