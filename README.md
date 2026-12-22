# ShareMac

A native macOS take on [ShareX](https://getsharex.com): capture the screen, annotate the frozen screenshot in place, and share it. Built in Rust on AppKit and the macOS 26 Liquid Glass APIs.

## Features

- **Region capture with in-place annotation.** The screen freezes the moment you press the shortcut. Drag a region (or click a window to snap to it, click the desktop or press Space for the whole display). Then annotate right there, on the frozen screen, with a Liquid Glass toolbar next to the selection.
  - Tools: select/move/resize, rectangle, ellipse, line, arrow, pen, highlighter, text, step counter, spotlight, pixelate, blur, smart eraser (paints over a region with the color under the first click, like ShareX), mouse pointer
  - Resize what you drew: pick it with the select tool (V) and drag its handles. Rectangles, ellipses, spotlights, pixelate, blur and eraser areas and pen and highlighter strokes have eight; lines and arrows have one at each end. Shift keeps the proportions, or the line on 45° steps.
  - Bend lines and arrows: a selected line or arrow has a third, filled handle in its middle. Drag it and the line curves through that point; drag it back onto the straight line and it is straight again. The curve turns and scales with the line when you move an end.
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
- **After-capture tasks** (ShareX style) decide what happens to a capture: what goes on the clipboard (the image, the file or its path), saving to a folder (PNG/JPEG/HEIC), uploading, opening it in the editor, pinning it, recognizing its text, showing it in Finder, running a script on the file, deleting the file again, a sound, and a floating Quick Access preview. You can drag the preview into another app, or use it to annotate, pin, OCR, upload, or show the file in Finder.
- **Workflows.** Add shortcuts of your own next to the standard ones, each with its own set of tasks: one key captures a region and copies it, another captures a region, shrinks it with a script and uploads it. See [Workflows](#workflows).
- **Upload and share.** Send captures, recordings, files and whatever is on the clipboard to a destination of your own, and get the link back on the clipboard. Destinations are ShareX custom uploaders (import the `.sxcu` files you already use) and any S3-compatible bucket. See [Uploading](#uploading).
- **File names and subfolders from a pattern**, with the same codes as ShareX: `%y-%mo/%pn %t %h.%mi.%s` gives `2026-12/Safari Apple 14.03.22.png` (a slash starts a subfolder). There are codes for the date and time, the app name (`%pn`), the window title (`%t`), a counter (`%i`), random characters (`%ra{8}`) and the image size. Settings › After Capture lists them all.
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
| Upload file, upload from clipboard | not set |

While Settings, History, or an editor is open, use ⌘Tab to switch to ShareMac and `` ⌘` `` to cycle through its windows. Closing the last window leaves ShareMac in the menu bar only.

While annotating: `V R E L A P H T N S X B D M` switch tools, F toggles fill (for the active tool or the selected shape), ↩ or double-click = Done, ⌘C copy, ⌘S save as, ⌘Z / ⇧⌘Z undo/redo, ⌫ delete selected, arrow keys nudge, right-click = pick a new region, Esc = cancel. Shift snaps lines to 45° and makes rectangles, ellipses and erasers square. With the Select tool, double-click a text annotation to edit it.

## Workflows

Settings › After Capture holds the default tasks: the everyday ones up front, the rest under *More tasks*. The standard shortcuts all run them. Under Settings › Shortcuts › Workflows, **Add Workflow** makes one more shortcut for an action, with a name and tasks of its own. Workflows also appear in the menu.

- **Run a script** runs a shell command in zsh once the file is saved and before it is uploaded; `"$1"` is the file. Example: `pngquant --force --ext .png "$1"`. A script gets one minute. If it fails, ShareMac says so and carries on with the other tasks.
- **Open in editor** is for captures that skip the annotation overlay (window, full screen, active window, last region). The other tasks run when you press Done; closing the editor drops the capture.
- **Delete the file afterwards** removes the local file once it is uploaded (it stays if the upload fails), or right after the other tasks when nothing is uploaded.
- The tasks that work on the file need *Save to capture folder*. Recordings are always saved; the clipboard, upload, script, Finder, delete and preview tasks apply to them.

## Uploading

Set it up in Settings › Upload. Nothing is uploaded until you add a destination.

- **Custom uploaders.** Import ShareX `.sxcu` files (or drop them on the Upload tab). Image, text and file uploaders and URL shorteners work, with the request bodies ShareX has (multipart, binary, JSON, XML, form) and its response syntax: `{json:…}`, `{regex:…}`, `{xml:…}`, `{header:…}`, `{response}`, `{responseurl}`, `{random:…}`, `{base64:…}`. Files from older ShareX versions (`$json:…$`, `RegexList`) are converted on import. Functions that open a dialog in ShareX (`{select}`, `{inputbox}`, `{prompt}`, `{outputbox}`) are not supported.
- **S3-compatible storage.** Amazon S3, Cloudflare R2, Backblaze B2, MinIO and the like: endpoint, region, bucket and keys, an optional folder (name codes work, e.g. `shots/%y/%mo`) and an optional public address for the links.
- **Destinations per kind.** With one destination, everything it accepts goes there. Once there is a choice, you pick which one takes images, text, other files and recordings, and which shortens links. Images and text use the file destination when they have none of their own.
- **What you can upload.** Every capture and recording (turn on Upload under Settings › After Capture), a capture from its floating preview or from History, files (Upload File…), and the clipboard (Upload Clipboard): copied files, an image, or text. A web address on the clipboard is shortened instead when a URL shortener is set up.
- **After the upload** ShareMac can copy the link, open it, shorten it and show a QR code. *Name on the server* gives uploads their own name pattern, for example `%ra{10}` for links nobody can guess.
- **History** marks uploaded items, has an Uploads filter, and keeps the link and the deletion link (when the host returns one), also for uploads that have no local copy.

The S3 secret key is stored in your login keychain. Custom uploaders are stored with their tokens, like the `.sxcu` files themselves, in `~/Library/Application Support/ShareMac/uploads.json`. Upload hosts need `https`; plain `http` only works for servers on your Mac or your local network.

## Download

Every GitHub release has a `ShareMac-<tag>.dmg` and a `ShareMac-<tag>.zip`, built by `.github/workflows/release.yml` (Apple silicon, macOS 15+). The build is signed with a self-signed certificate and not notarized, so macOS blocks the first launch: open the disk image (or unzip) and drag `ShareMac.app` to `/Applications`, then run `xattr -dr com.apple.quarantine /Applications/ShareMac.app`, or allow it under System Settings › Privacy & Security › Open Anyway.

After that, ShareMac updates itself with [Sparkle](https://sparkle-project.org): it checks the latest release's `appcast.xml` once a day, and **Check for Updates…** in Settings › General checks right away. Every release is signed with the same certificate, so the Screen Recording permission stays after an update.

## Build

Requires macOS 15+, Rust 1.89 or newer, and the Command Line Tools (Xcode isn't needed).

```sh
./scripts/build-app.sh             # → build/ShareMac.app
open build/ShareMac.app
./scripts/make-dmg.sh              # optional: → build/ShareMac.dmg
```

ShareMac runs in the menu bar. The first capture asks for **Screen & System Audio Recording** permission (System Settings › Privacy & Security).

On first run, the build script creates a self-signed certificate called "ShareMac Local Signing" in your login keychain and signs every build with it. Because the app's identity stays the same, macOS keeps the permission and the login item across rebuilds. The certificate only works on your Mac. To share ShareMac with other people, build with an Apple Developer ID certificate: `SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" ./scripts/build-app.sh`, then notarize the app.

The app icon's source is `Resources/AppIcon.icon`, an Icon Composer document with SVG layers. After you edit it, run `cargo run --example make_icon` to render `Resources/AppIcon.icns` (this needs Icon Composer for `ictool`), and commit both.
