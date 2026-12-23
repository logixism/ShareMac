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
  <a href="#download">Installation</a> ·
  <a href="#default-shortcuts">Shortcuts</a> ·
  <a href="#workflows">Workflows</a> ·
  <a href="#uploading">Uploading</a> ·
  <a href="https://github.com/logixism/ShareMac/issues">Report a bug</a>
</p>

Try it on a tooltip that disappears as soon as you move the mouse. Press <kbd>⌥</kbd> <kbd>⇧</kbd> <kbd>4</kbd> while it's visible. ShareMac freezes the screen, so you can take your time drawing a box around it. Press <kbd>A</kbd> to draw an arrow, then <kbd>Return</kbd> to finish.

You can paste the screenshot straight into a message. By default, ShareMac also saves a PNG in `~/Pictures/ShareMac`. If you'd rather paste a link, set up a [ShareX uploader or S3 bucket](#uploading).

## Download

You'll need an Apple silicon Mac running macOS 15 or later.

1. Download the [latest DMG or ZIP](https://github.com/logixism/ShareMac/releases/latest). Open the disk image or unzip the archive, then drag `ShareMac.app` to `/Applications`.
2. Open ShareMac. If macOS blocks it, go to **System Settings › Privacy & Security › Open Anyway**. The releases are self-signed and Apple hasn't notarized them.
3. Start a capture from the menu bar. When macOS asks, allow ShareMac under **Privacy & Security › Screen & System Audio Recording**.

<details>
<summary>First launch and automatic updates</summary>

If you've verified the download and prefer Terminal, the alternative to **Open Anyway** is `xattr -dr com.apple.quarantine /Applications/ShareMac.app`. This removes the quarantine flag from the app and its contents.

[Sparkle](https://sparkle-project.org) checks the latest release's `appcast.xml` daily. To check now, use **Settings › General › Check for Updates…**. Releases use the same signing certificate so macOS remembers your Screen Recording permission across updates.

</details>

## Features

### Default shortcuts

Change any shortcut in **Settings › Shortcuts**. <kbd>⌥</kbd> is Option and <kbd>⇧</kbd> is Shift.

| Shortcut | Action | How it works |
| :--- | :--- | :--- |
| <kbd>⌥⇧4</kbd> | Region | Drag to select, click a window to snap to it, or press Space for the whole display. Annotate right on the frozen screen. |
| <kbd>⌥⇧5</kbd> | Window | Click a window to capture it on its own, even the parts behind other windows. The shadow is optional. |
| <kbd>⌥⇧7</kbd> | Active window | Capture the frontmost window without picking it first. |
| <kbd>⌥⇧3</kbd> | Full screen | Capture the display under the pointer. |
| <kbd>⌥⇧1</kbd> | Last region | Capture the same area again. Handy for before and after shots. |
| <kbd>⌥⇧6</kbd> | Record screen | Record a region or display as MP4 or GIF. MP4 can include system audio and your mic. Press again to stop, or discard the recording from the timer. |
| <kbd>⌥⇧2</kbd> | Text (OCR) | Select text to copy it. ShareMac uses Vision on your Mac and can also read QR codes and barcodes. |
| <kbd>⌥⇧C</kbd> | Color picker | Use the magnifier to find a pixel, then click to copy its hex color. |

To give yourself time to open a menu, set the screenshot delay to 3, 5, or 10 seconds. It turns off after one shot by default.

**Upload File** and **Upload from Clipboard** have no shortcuts until you assign them.

### Annotating a screenshot

Drag the handles around the selection to adjust the crop, or right-click to start over. The crosshair and magnifier help you line up the edges down to the pixel. The toolbar sits alongside the selection and has the same tools you'll find when you open an image in the editor.

<details>
<summary>All 14 tools and their keys</summary>

| Key | Tool | Key | Tool |
| :---: | :--- | :---: | :--- |
| <kbd>V</kbd> | Select & Move | <kbd>T</kbd> | Text |
| <kbd>R</kbd> | Rectangle | <kbd>N</kbd> | Step Counter |
| <kbd>E</kbd> | Ellipse | <kbd>S</kbd> | Spotlight |
| <kbd>L</kbd> | Line | <kbd>X</kbd> | Pixelate |
| <kbd>A</kbd> | Arrow | <kbd>B</kbd> | Blur |
| <kbd>P</kbd> | Pen | <kbd>D</kbd> | Smart Eraser |
| <kbd>H</kbd> | Highlighter | <kbd>M</kbd> | Mouse Pointer |

Press <kbd>V</kbd> to select an annotation. Drag the handles to resize it, use the arrow keys to nudge it, or press <kbd>Delete</kbd> to remove it. Hold <kbd>Shift</kbd> to keep proportions or snap lines to 45° increments.

- To bend a line or arrow, drag its middle handle. Drag it back onto the line to straighten it.
- Double-click text to edit it. Choose a standard, rounded, serif, or monospaced font and add an outline or shadow.
- Press <kbd>F</kbd> or double-click a tool to toggle a shape's fill, an arrowhead, or a text background. Each tool remembers its setting.
- Smart Eraser paints with the color under your first click. Start on a blank patch next to what you want to cover.
- With **Include mouse pointer** on, you can move or delete the captured pointer like any other annotation. Press <kbd>M</kbd> to place one yourself.

The toolbar has nine colors and a size slider with a live preview. Use <kbd>⌘Z</kbd> to undo and <kbd>⇧⌘Z</kbd> to redo.

</details>

Press <kbd>Return</kbd> for **Done** to run your [after-capture tasks](#workflows). You can also copy (<kbd>⌘C</kbd>), save as (<kbd>⌘S</kbd>), pin the image, or recognize text. <kbd>Esc</kbd> clears the selected annotation first, then cancels the capture.

### Keeping a screenshot handy

Drag the floating preview into another app, or use it to annotate, upload, copy text, or show the file in Finder. **Pin to Screen** keeps a screenshot above your other windows. Drag to move it, scroll or pinch to zoom, and hold <kbd>⌥</kbd> while scrolling to change opacity. Double-click or press <kbd>Esc</kbd> to close it.

If you remember an error message but not the file name, type the message into **History**. ShareMac indexes text and QR codes on your Mac in the background. You can also search by app, window title, or file name.

While Settings, History, or an editor is open, <kbd>⌘Tab</kbd> switches to ShareMac and <kbd>⌘`</kbd> cycles through its windows. Close the last window and ShareMac stays in the menu bar. You can set it to launch at login.

## Workflows

For bug reports, you might want a link instead of an image. Leave **Upload** off in **Settings › After Capture** and give bug reports their own shortcut:

1. [Add an upload destination](#uploading) and leave **Copy the link** on.
2. Choose **Settings › Shortcuts › Add Workflow › Capture Region**.
3. Name it `Bug report`, turn on **Upload**, then assign a shortcut in the Workflows list.

When the upload finishes, paste the link into the report. Your usual region shortcut still copies the image. Both shortcuts also appear in the menu bar.

<details>
<summary>File names, scripts, and other after-capture tasks</summary>

The built-in shortcuts use **Settings › After Capture**. Choose what to copy (image, file, path, or nothing), whether to save a PNG, JPEG, or HEIC, and whether to play a sound or show the preview.

File names use ShareX patterns. For example, `%y-%mo/%pn %t %h.%mi.%s` gives `2026-12/Safari Apple 14.03.22.png`. The slash starts a subfolder. `%pn` is the app, `%t` is the window title, `%i` is a counter, and `%ra{8}` gives eight random characters. Settings lists all the codes, including image dimensions.

Under **More tasks** you can pin a capture, recognize text, show the file in Finder, or run a script.

- **Open in editor** lets you annotate a window, full screen, or repeat capture before the other tasks run. Press **Done** to continue. Closing the editor drops the capture.
- **Run a script** runs a zsh command after saving and before uploading. `"$1"` is the file. For example, with `pngquant` installed, `pngquant --force --ext .png "$1"` compresses a PNG in place. The script has one minute. If it fails, ShareMac reports the error and continues with the remaining tasks.
- **Delete the file afterwards** removes the local copy after a successful upload. If the upload fails, the file stays. With uploads off, deletion happens after the other tasks.

Tasks that need a file require **Save to capture folder**. ShareMac always saves recordings. Clipboard, upload, script, Finder, deletion, and preview tasks also work on recordings.

</details>

## Uploading

Nothing uploads by default. In **Settings › Upload**, choose where to send your files:

- **Import ShareX Uploader…** opens a `.sxcu` file. You can also drop one onto the Upload tab.
- **Add S3 Bucket…** works with Amazon S3, Cloudflare R2, Backblaze B2, MinIO, and other S3-compatible services. Enter the endpoint, region, bucket, and keys. You can set a folder such as `shots/%y/%mo` and a public address for links.

To share one screenshot, upload it from the preview or History. For automatic uploads, turn on **Upload** in **Settings › After Capture**.

You can also copy a file, image, or text and choose **Upload Clipboard** from the menu bar. If you've set up a URL shortener, try it with a web address to get a short link.

ShareMac can copy, open, or shorten the link, or show it as a QR code. **History › Uploads** keeps the link and any deletion link the host returns, even if you remove the local copy.

<details>
<summary>Destination rules and ShareX compatibility</summary>

If you have several destinations, you can pick a different one for each kind of upload: images, text, other files, recordings, and URL shortening. Images and text use the file destination if they don't have one of their own. **Name on the server** sets a separate naming pattern for uploads, such as `%ra{10}` for a random name.

Custom uploaders support multipart, binary, JSON, XML, and form bodies. Response syntax includes `{json:…}`, `{regex:…}`, `{xml:…}`, `{header:…}`, `{response}`, `{responseurl}`, `{random:…}`, and `{base64:…}`. ShareMac converts older `$json:…$` and `RegexList` syntax on import. Functions that open a dialog in ShareX (`{select}`, `{inputbox}`, `{prompt}`, `{outputbox}`) don't work here.

</details>

> [!NOTE]
> ShareMac stores your S3 secret key in the login keychain. It saves custom uploaders, including their tokens, in `~/Library/Application Support/ShareMac/uploads.json`. Keep that file as private as your original `.sxcu` files. Uploads require HTTPS unless the server is on your Mac or local network.

## Build

ShareMac uses Rust and AppKit, with Liquid Glass on macOS 26. To build from source, you'll need macOS 15 or later, Rust 1.89 or newer, and the Command Line Tools. You don't need the full Xcode app.

```sh
./scripts/build-app.sh
open build/ShareMac.app
```

To package the app as `build/ShareMac.dmg`, run `./scripts/make-dmg.sh` after the build.

The first build creates a self-signed certificate called "ShareMac Local Signing" in your login keychain. Reusing it lets macOS remember the Screen Recording permission and login item across rebuilds. If signing falls back to ad hoc, you'll need to grant permission again after each rebuild.

<details>
<summary>Distribution and app icon</summary>

The local certificate only works on your Mac. To distribute your own build, run `SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" ./scripts/build-app.sh` and notarize the app. The project's [release workflow](.github/workflows/release.yml) builds `ShareMac-<tag>.dmg` and `ShareMac-<tag>.zip` for Apple silicon.

Edit `Resources/AppIcon.icon` in Icon Composer, then run `cargo run --example make_icon` to render `Resources/AppIcon.icns`. The command needs Icon Composer's `ictool`. Commit both files.

</details>
