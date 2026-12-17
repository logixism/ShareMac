# ShareMac

A native macOS take on [ShareX](https://getsharex.com): capture the screen, annotate the frozen screenshot in place, and share it. Built with AppKit + SwiftUI and the macOS 26 Liquid Glass APIs.

## Features

- **Region capture with in-place annotation.** The screen freezes the moment you press the shortcut. Drag a region (or click a window to snap to it, click the desktop or press Space for the whole display). Then annotate right there, on the frozen screen, with a Liquid Glass toolbar next to the selection.
  - Tools: select/move, rectangle, ellipse, line, arrow, pen, highlighter, text, step counter, spotlight, pixelate, blur, smart eraser (paints over a region with the color under the first click, like ShareX), mouse pointer
  - 9-color palette, size slider with a live preview of the size in the middle of the region, undo/redo, delete, resize handles for the selection
  - Double-click the rectangle, ellipse, arrow or text tool (or press F) to fill it: solid shapes, solid or open arrowheads, text background. The icon shows the current state, and each tool remembers its own.
  - Text options (shown while the Text tool is active or text is selected): font (standard, rounded, serif, monospaced), outline, shadow
  - Mouse pointer: with "Include mouse pointer" on, the pointer is an annotation you can drag, nudge or delete; the Mouse Pointer tool (M) places one anywhere, also in the editor
  - Magnifier loupe with pixel coordinates and color, crosshair, live size label
  - Actions: Done (runs the after-capture tasks), Copy, Save As, Pin to screen, Recognize text
- **Window capture.** Hover to highlight a window, then click it. The window is captured on its own, even the parts covered by other windows, with its shadow if you want it.
- **Full-screen capture** of the display under the pointer.
- **Screen recording.** Record a region or a whole display to MP4 (with system audio and microphone if you turn them on) or to GIF. A glass HUD shows the timer with Stop and Discard buttons.
- **OCR and QR codes.** Select a region and the text is recognized on your Mac with Vision and copied to the clipboard. QR codes and barcodes are decoded too.
- **Screen color picker.** Uses the frozen screen and the magnifier. A click copies the hex value.
- **Pin to screen.** Floating, always-on-top images. Scroll or pinch to zoom, ⌥-scroll to change opacity, drag to move, double-click or Esc to close, right-click for more.
- **After-capture tasks** (ShareX style): copy to clipboard, save to a folder (PNG/JPEG/HEIC), play a sound, and show a floating Quick Access preview. You can drag the preview into another app, or use it to annotate, pin, OCR, or show the file in Finder.
- **File names and subfolders from patterns**, with the same codes as ShareX: `%y-%mo` as the subfolder and `%pn %t %h.%mi.%s` as the name gives `2026-12/Safari Apple 14.03.22.png`. There are codes for the date and time, the app name (`%pn`), the window title (`%t`), a counter (`%i`), random characters (`%ra{8}`) and the image size. Settings › General lists them all.
- **History** window with thumbnails, filters and quick actions. Each capture remembers the app and window it shows, and search finds a capture by its file name, that app or window, or any text in the image (recognized on your Mac in the background, QR codes included). **Editor** for annotating any image file.
- **Capture the active window or the last region again** with one shortcut, no picking: the frontmost window, or the same area as your previous region capture (handy for taking the same shot after every change).
- **Screenshot delay** (3/5/10 s) for every screenshot mode, from the menu or a shortcut. By default it turns itself off after one capture.
- Global shortcuts you can change, launch at login, and automatic updates from GitHub releases.

## Default shortcuts

| Action | Shortcut |
|---|---|
| Capture region | ⌥⇧4 |
| Capture window | ⌥⇧5 |
| Capture full screen | ⌥⇧3 |
| Capture active window | ⌥⇧7 |
| Capture last region | ⌥⇧1 |
| Record screen (press again to stop) | ⌥⇧6 |
| Capture text (OCR) | ⌥⇧2 |
| Color picker | ⌥⇧C |

While annotating: `V R E L A P H T N S X B D M` switch tools, F toggles fill (for the active tool or the selected shape), ↩ or double-click = Done, ⌘C copy, ⌘S save as, ⌘Z / ⇧⌘Z undo/redo, ⌫ delete selected, arrow keys nudge, right-click = pick a new region, Esc = cancel. Shift snaps lines to 45° and makes rectangles, ellipses and erasers square. With the Select tool, double-click a text annotation to edit it.

## Download

Every GitHub release has a `ShareMac-<tag>.dmg` and a `ShareMac-<tag>.zip`, built by `.github/workflows/release.yml` (Apple silicon, macOS 15+). The build is signed with a self-signed certificate and not notarized, so macOS blocks the first launch: open the disk image (or unzip) and drag `ShareMac.app` to `/Applications`, then run `xattr -dr com.apple.quarantine /Applications/ShareMac.app`, or allow it under System Settings › Privacy & Security › Open Anyway.

After that, ShareMac updates itself with [Sparkle](https://sparkle-project.org): it checks the latest release's `appcast.xml` once a day, and **Check for Updates…** in Settings › General checks right away. Every release is signed with the same certificate, so the Screen Recording permission stays after an update.

## Build

Requires macOS 15+ and Swift 6 (the Command Line Tools are enough, Xcode isn't needed).

```sh
./scripts/build-app.sh             # → build/ShareMac.app
open build/ShareMac.app
./scripts/make-dmg.sh              # optional: → build/ShareMac.dmg
```

ShareMac runs in the menu bar. The first capture asks for **Screen & System Audio Recording** permission (System Settings › Privacy & Security).

On first run, the build script creates a self-signed certificate called "ShareMac Local Signing" in your login keychain and signs every build with it. Because the app's identity stays the same, macOS keeps the permission and the login item across rebuilds. The certificate only works on your Mac. To share ShareMac with other people, build with an Apple Developer ID certificate: `SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" ./scripts/build-app.sh`, then notarize the app.

The app icon's source is `Resources/AppIcon.icon`, an Icon Composer document with SVG layers. After you edit it, run `swift scripts/make-icon.swift` to render `Resources/AppIcon.icns` (this needs Icon Composer for `ictool`), and commit both.
