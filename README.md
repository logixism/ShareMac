# ![ShareMac](.github/sharemac.svg)

<p align="center">
  Screenshots and screen recordings from your Mac's menu bar, inspired by <a href="https://getsharex.com">ShareX</a>.
</p>

<p align="center">
  <a href="https://github.com/logixism/ShareMac/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/logixism/ShareMac?style=flat-square&amp;logo=github&amp;label=release&amp;color=ff524a"></a>
  <a href="https://github.com/logixism/ShareMac/releases"><img alt="Total downloads" src="https://img.shields.io/github/downloads/logixism/ShareMac/total?style=flat-square&amp;label=downloads&amp;color=4789ef"></a>
  <a href="#download"><img alt="macOS 15 or later" src="https://img.shields.io/badge/macOS-15%2B-4169E1?style=flat-square&amp;logo=apple&amp;logoColor=white"></a>
  <a href="#build"><img alt="Rust 1.89 or later" src="https://img.shields.io/badge/Rust-1.89%2B-D96035?style=flat-square&amp;logo=rust&amp;logoColor=white"></a>
  <a href="https://github.com/logixism/ShareMac/actions/workflows/release.yml"><img alt="Release build status" src="https://img.shields.io/github/actions/workflow/status/logixism/ShareMac/release.yml?style=flat-square&amp;logo=githubactions&amp;logoColor=white&amp;label=build"></a>
</p>

<p align="center">
  <strong><a href="https://github.com/logixism/ShareMac/releases/latest">Download for Mac</a></strong> ·
  <a href="#default-shortcuts">Shortcuts</a> ·
  <a href="https://github.com/logixism/ShareMac/issues">Report a bug</a>
</p>

Press <kbd>⌥⇧4</kbd> to freeze the screen. Select a region, draw arrows or blur details, then press <kbd>Return</kbd> to copy the shot and save it to `~/Pictures/ShareMac`.

- Record MP4 with system audio and mic, or make a GIF.
- Pin a screenshot above other windows or search **History** for text inside it.
- Prefer a link? Add a ShareX `.sxcu` uploader or S3 bucket in **Settings › Upload**. Uploads are off by default.

## Download

1. Open the [latest DMG](https://github.com/logixism/ShareMac/releases/latest) and drag ShareMac to Applications. Requires Apple silicon and macOS 15+.
2. Launch ShareMac. Builds are self-signed and not notarized. If blocked, use **System Settings › Privacy & Security › Open Anyway**.
3. Allow **Screen & System Audio Recording** when prompted.

## Default shortcuts

| Shortcut | Action |
| :--- | :--- |
| <kbd>⌥⇧4</kbd> | Capture and annotate a region |
| <kbd>⌥⇧1</kbd> | Capture the same region again |
| <kbd>⌥⇧5</kbd> | Pick a window |
| <kbd>⌥⇧7</kbd> | Capture the active window |
| <kbd>⌥⇧3</kbd> | Capture the full screen |
| <kbd>⌥⇧6</kbd> | Start or stop recording |
| <kbd>⌥⇧2</kbd> | Copy text or read a QR code |
| <kbd>⌥⇧C</kbd> | Copy a hex color |

Use **Settings › Shortcuts › Add Workflow** to give an action its own shortcut, like capturing a region and copying the upload link.

## Build

Requires Rust 1.89+ and the Xcode Command Line Tools.

```sh
./scripts/build-app.sh
open build/ShareMac.app
```
